//! The figures over the last minutes, and the CSV file.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Result, Write};
use std::path::Path;

use rgb_sensors::{Fan, Reading, Usage};

/// How far back the live history reaches, in seconds.
pub const SPAN: f64 = 300.0;
/// Live readings further apart than this are not joined.
const GAP: f64 = 10.0;
/// About how many points a recorded stretch is cut down to.
const POINTS: f64 = 240.0;

/// The plotted figures, in the order of the CSV columns.
pub const NAMES: [&str; 13] = [
    "CPU °C", "GPU °C", "Board CPU °C", "System °C", "CPU %", "GPU %", "Fan 1", "Fan 2", "Fan 3",
    "Fan 4", "Fan 5", "Fan 6", "Fan 7",
];
pub const TEMPERATURES: std::ops::Range<usize> = 0..4;
pub const LOADS: std::ops::Range<usize> = 4..6;
pub const FANS: std::ops::Range<usize> = 6..13;

pub type Values = [Option<f64>; NAMES.len()];

pub struct History {
    /// Seconds from any fixed start, and each figure if it was known then.
    samples: VecDeque<(f64, Values)>,
    /// How far back it reaches, and how far apart points may be joined.
    pub span: f64,
    pub gap: f64,
    /// The time at the right edge; the newest reading if `None`.
    end: Option<f64>,
}

impl Default for History {
    fn default() -> Self {
        History {
            samples: VecDeque::new(),
            span: SPAN,
            gap: GAP,
            end: None,
        }
    }
}

impl History {
    /// The `span` seconds before `now` from recorded rows, oldest first. Longer
    /// stretches keep the highest value of each part, so that peaks stay.
    pub fn recorded(rows: &[(f64, Values)], now: f64, span: f64) -> Self {
        // Rows are a minute apart.
        let part = (span / POINTS).max(60.0);
        let mut samples: VecDeque<(f64, Values)> = VecDeque::new();
        let mut current = None;
        for (at, values) in rows.iter().filter(|(at, _)| *at >= now - span) {
            let number = ((now - at) / part) as u64;
            match samples.back_mut() {
                Some((time, highest)) if current == Some(number) => {
                    *time = *at;
                    for (high, value) in highest.iter_mut().zip(values) {
                        *high = value.map_or(*high, |v| Some(high.map_or(v, |h| h.max(v))));
                    }
                }
                _ => samples.push_back((*at, *values)),
            }
            current = Some(number);
        }
        History {
            samples,
            span,
            gap: part * 2.5,
            end: Some(now),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn push(&mut self, at: f64, values: [Option<f64>; NAMES.len()]) {
        self.samples.push_back((at, values));
        while self.samples.front().is_some_and(|(t, _)| *t < at - self.span) {
            self.samples.pop_front();
        }
    }

    /// Points of one figure, with time counted back from the newest.
    pub fn points(&self, figure: usize) -> Vec<(f64, f64)> {
        let newest = self
            .end
            .or_else(|| self.samples.back().map(|(t, _)| *t))
            .unwrap_or(0.0);
        self.samples
            .iter()
            .filter_map(|(t, v)| Some((t - newest, v[figure]?)))
            .collect()
    }

    pub fn latest(&self, figure: usize) -> Option<f64> {
        self.samples.back().and_then(|(_, v)| v[figure])
    }
}

pub fn figures(temps: &[Reading], usage: &Usage, fans: &[Fan]) -> [Option<f64>; NAMES.len()] {
    let temp = |wanted: &str| {
        temps
            .iter()
            .find(|r| r.id.starts_with(wanted))
            .map(|r| f64::from(r.celsius))
    };
    let mut values = [None; NAMES.len()];
    values[..6].copy_from_slice(&[
        temp("cpu/package"),
        temp("gpu/").or_else(|| temp("amd/")),
        temp("nct6798/2"),
        temp("nct6798/1"),
        usage.cpu.map(f64::from),
        usage.gpu.map(f64::from),
    ]);
    for fan in fans {
        if let Some(slot) = values[FANS].get_mut(fan.number.wrapping_sub(1)) {
            *slot = Some(f64::from(fan.rpm));
        }
    }
    values
}

pub fn csv_row(at: f64, values: &[Option<f64>]) -> String {
    let cells: Vec<_> = values
        .iter()
        .map(|v| v.map_or(String::new(), |v| format!("{v:.1}")))
        .collect();
    format!("{at:.0},{}", cells.join(","))
}

/// Adds to the file; a new one gets a heading first.
pub fn open_csv(path: &Path) -> Result<File> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if file.metadata()?.len() == 0 {
        let names = NAMES.join(",").replace('°', "");
        writeln!(file, "seconds,{names}")?;
    }
    Ok(file)
}

#[cfg(test)]
pub fn sample() -> [Option<f64>; NAMES.len()] {
    let temps = [Reading {
        id: "cpu/package".into(),
        name: "CPU package".into(),
        celsius: 55.0,
    }];
    let fans = [Fan { number: 2, rpm: 900 }, Fan { number: 99, rpm: 1 }];
    figures(&temps, &Usage::default(), &fans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_a_recording_down_keeping_peaks() {
        let row = |at: f64, celsius: f64| {
            let mut values = [None; NAMES.len()];
            values[1] = Some(celsius);
            (at, values)
        };
        let rows: Vec<_> = (0..1440)
            .map(|n| row(f64::from(n) * 60.0, if n == 700 { 80.0 } else { 40.0 }))
            .collect();
        let day = History::recorded(&rows, 86_400.0, 86_400.0);
        let points = day.points(1);
        assert!((239..=241).contains(&points.len()), "{}", points.len());
        assert!(points.iter().any(|(_, v)| *v == 80.0));
        assert_eq!(points.last().unwrap().0, -60.0);
        let hour = History::recorded(&rows, 86_400.0, 3600.0);
        assert_eq!(hour.points(1).len(), 60);
        assert!(History::recorded(&rows, 1e9, 3600.0).is_empty());
    }

    #[test]
    fn keeps_five_minutes_and_writes_gaps_as_empty_cells() {
        let mut history = History::default();
        for at in [0.0, 200.0, 400.0] {
            history.push(at, sample());
        }
        assert_eq!(history.points(0), [(-200.0, 55.0), (0.0, 55.0)]);
        assert_eq!(csv_row(2.0, &sample()), "2,55.0,,,,,,,900.0,,,,,");
    }
}
