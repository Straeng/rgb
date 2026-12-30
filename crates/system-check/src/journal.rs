//! What the background watcher writes down, and the console reads: alerts, and
//! one line of figures a minute.

use std::fs::{self, OpenOptions};
use std::io::{Result, Write};
use std::path::{Path, PathBuf};

use crate::history::{NAMES, Values};

/// Days of figures kept.
const KEPT: usize = 14;
const HEADER: &str = "time,CPU C,GPU C,Board CPU C,System C,CPU %,GPU %,CPU MHz,GPU W,Fan 1,Fan 2,Fan 3,Fan 4,Fan 5,Fan 6,Fan 7";

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(time: *mut SystemTime);
}

/// Local time as `2026-12-30 14:05:09`, which also sorts in order of time.
pub fn now() -> String {
    let mut t = SystemTime::default();
    // SAFETY: a writable struct of the right size.
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// Seconds since 1970 for a time written by [`now`], ignoring time zones.
pub fn seconds(time: &str) -> Option<f64> {
    let number = |from: usize, to: usize| time.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    // Counting years from March puts the leap day last.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + day_of_year - 719_468;
    let clock = number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?;
    Some((days * 86_400 + clock) as f64)
}

/// A row of figures. The clock speed and power are recorded but not plotted.
fn row(line: &str) -> Option<(f64, Values)> {
    let mut cells = line.split(',');
    let at = seconds(cells.next()?)?;
    let cells: Vec<_> = cells.map(|c| c.parse::<f64>().ok()).collect();
    let mut values = [None; NAMES.len()];
    let plotted = cells.iter().take(6).chain(cells.iter().skip(8));
    for (value, cell) in values.iter_mut().zip(plotted) {
        *value = *cell;
    }
    Some((at, values))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub time: String,
    pub text: String,
}

pub struct Journal {
    folder: PathBuf,
}

impl Journal {
    /// `%APPDATA%\rgb\system-check`.
    pub fn open() -> Option<Self> {
        let data = std::env::var_os("APPDATA")?;
        Some(Self::at(&PathBuf::from(data).join("rgb").join("system-check")))
    }

    pub fn at(folder: &Path) -> Self {
        Journal {
            folder: folder.to_path_buf(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn append(&self, file: &str, header: &str, line: &str) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let path = self.folder.join(file);
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        if !header.is_empty() && file.metadata()?.len() == 0 {
            writeln!(file, "{header}")?;
        }
        writeln!(file, "{line}")
    }

    pub fn alert(&self, alert: &Alert) -> Result<()> {
        let text = alert.text.replace(['\r', '\n'], " ");
        self.append("alerts.log", "", &format!("{}|{text}", alert.time))
    }

    /// The newest `limit` alerts, newest first.
    pub fn alerts(&self, limit: usize) -> Vec<Alert> {
        let text = fs::read_to_string(self.folder.join("alerts.log")).unwrap_or_default();
        text.lines()
            .rev()
            .filter_map(|line| line.split_once('|'))
            .take(limit)
            .map(|(time, text)| Alert {
                time: time.into(),
                text: text.into(),
            })
            .collect()
    }

    /// A remembered time, such as of the newest alert the user has been shown.
    pub fn mark(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.folder.join(name)).ok()?;
        Some(text.trim().to_string()).filter(|t| !t.is_empty())
    }

    pub fn set_mark(&self, name: &str, time: &str) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        fs::write(self.folder.join(name), time)
    }

    /// Adds a line of figures to the file for the day, and removes old days.
    pub fn figures(&self, time: &str, values: &[Option<f64>]) -> Result<()> {
        let day = time.get(..10).unwrap_or("unknown");
        let name = format!("figures-{day}.csv");
        let new = !self.folder.join(&name).exists();
        let cells: Vec<_> = values
            .iter()
            .map(|v| v.map_or(String::new(), |v| format!("{v:.0}")))
            .collect();
        self.append(&name, HEADER, &format!("{time},{}", cells.join(",")))?;
        if new {
            self.prune();
        }
        Ok(())
    }

    /// The files of figures, oldest first.
    fn days(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        let mut days: Vec<_> = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.starts_with("figures-") && name.ends_with(".csv")
            })
            .collect();
        days.sort();
        days
    }

    /// The rows of the last days, with their times in seconds, in the order of
    /// the plotted figures.
    pub fn rows(&self) -> Vec<(f64, Values)> {
        // Today and the day before cover the longest stretch shown.
        let days = self.days();
        let recent = &days[days.len().saturating_sub(2)..];
        recent
            .iter()
            .filter_map(|path| fs::read_to_string(path).ok())
            .flat_map(|text| text.lines().filter_map(row).collect::<Vec<_>>())
            .collect()
    }

    fn prune(&self) {
        for old in self.days().iter().rev().skip(KEPT) {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
pub fn scratch(name: &str) -> Journal {
    let folder = std::env::temp_dir().join(format!("system-check-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    Journal::at(&folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_alerts_newest_first_and_only_recent_figures() {
        let journal = scratch("journal");
        assert!(journal.alerts(5).is_empty() && journal.mark("seen").is_none());
        for n in 1..=3 {
            let alert = Alert {
                time: format!("2026-01-0{n}"),
                text: format!("thing {n}\nmore"),
            };
            journal.alert(&alert).unwrap();
        }
        let found = journal.alerts(2);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text, "thing 3 more");
        for day in 1..=20 {
            let time = format!("2026-02-{day:02} 10:00:00");
            journal.figures(&time, &[Some(50.4), None]).unwrap();
        }
        let old = journal.folder().join("figures-2026-02-06.csv");
        let kept = journal.folder().join("figures-2026-02-07.csv");
        assert!(!old.exists() && kept.exists());
        let text = fs::read_to_string(kept).unwrap();
        assert!(text.starts_with("time,") && text.contains("10:00:00,50,\n"));
        fs::remove_dir_all(journal.folder()).unwrap();
    }

    #[test]
    fn reads_rows_back() {
        assert_eq!(seconds("1970-01-02 00:00:05"), Some(86_405.0));
        assert_eq!(seconds("2026-12-30 00:00:00"), Some(1_798_588_800.0));
        assert_eq!(
            seconds("2028-03-01 00:00:00").unwrap() - seconds("2028-02-28 00:00:00").unwrap(),
            2.0 * 86_400.0
        );
        let (_, values) = row("2026-12-30 20:00:00,,42,,,4,2,2020,10,,900,,,,,").unwrap();
        assert_eq!((values[1], values[5]), (Some(42.0), Some(2.0)));
        assert_eq!((values[7], values[6]), (Some(900.0), None));
        assert!(row(HEADER).is_none());
    }

    #[test]
    fn tells_the_time() {
        let time = now();
        assert_eq!(time.len(), 19);
        assert!(time.starts_with("20"), "{time}");
    }
}
