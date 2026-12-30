//! Everything about this PC and what has happened on it, as text: printed, or
//! saved to send to someone who is helping or adding support for the hardware.

use std::fmt::Write;
use std::path::PathBuf;
use std::time::Duration;

use rgb_sensors::Access;

use crate::checks::Level;
use crate::events;
use crate::gather;
use crate::journal::{self, Journal};
use crate::windows::powershell;

/// How long to wait for the first sensor readings.
const WAIT: Duration = Duration::from_secs(10);
/// Lines of the program's own log that are included.
const LOG_LINES: usize = 80;
const FILE: &str = "system-check-report.txt";

/// Graphics cards and USB devices, by maker and product number, which is what
/// lighting support goes by. Serial numbers are left out.
const DEVICES: &str = r"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
'desktop|' + [Environment]::GetFolderPath('Desktop')
Get-PnpDevice -PresentOnly | ForEach-Object {
  if ($_.InstanceId -match '^(USB|HID)\\(VID_\w{4}&PID_\w{4})') {
    'device|' + $Matches[1] + ' ' + $Matches[2] + ' ' + $_.FriendlyName
  } elseif ($_.Class -eq 'Display' -and $_.InstanceId -match '^PCI\\(VEN_\w{4}&DEV_\w{4}&SUBSYS_\w{8})') {
    'device|PCI ' + $Matches[1] + ' ' + $_.FriendlyName
  }
} | Sort-Object -Unique
";

/// The devices, and the desktop folder.
fn devices() -> (Vec<String>, Option<PathBuf>) {
    let output = powershell()
        .args(["-NoProfile", "-NonInteractive", "-Command", DEVICES])
        .output();
    let text = output.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).into_owned()
    });
    let mut devices = Vec::new();
    let mut desktop = None;
    for line in text.lines() {
        match line.trim().split_once('|') {
            Some(("device", device)) => devices.push(device.to_string()),
            Some(("desktop", path)) => desktop = Some(PathBuf::from(path)),
            _ => {}
        }
    }
    (devices, desktop)
}

/// Replaces `word` whatever its case. Short words are left, as they would match
/// inside others.
fn hide(text: &str, word: &str, with: &str) -> String {
    if word.len() < 3 {
        return text.into();
    }
    let (lower, word) = (text.to_ascii_lowercase(), word.to_ascii_lowercase());
    let mut out = String::new();
    let mut done = 0;
    for (at, _) in lower.match_indices(&word) {
        out.push_str(&text[done..at]);
        out.push_str(with);
        done = at + word.len();
    }
    out.push_str(&text[done..]);
    out
}

/// Takes out the names of the user and the PC.
fn private(text: String) -> String {
    let value = |name| std::env::var(name).unwrap_or_default();
    let text = hide(&text, &value("USERNAME"), "<user>");
    hide(&text, &value("COMPUTERNAME"), "<pc>")
}

/// The highest value recorded for each figure in the last day.
fn peaks(journal: &Journal) -> Vec<String> {
    let now = journal::seconds(&journal::now()).unwrap_or_default();
    let rows = journal.rows();
    let recent: Vec<_> = rows.iter().filter(|(at, _)| *at >= now - 86_400.0).collect();
    crate::history::NAMES
        .iter()
        .enumerate()
        .filter_map(|(n, name)| {
            let high = recent.iter().filter_map(|(_, v)| v[n]).reduce(f64::max)?;
            Some(format!("{name}: {high:.0}"))
        })
        .collect()
}

fn heading(out: &mut String, title: &str) {
    let _ = write!(out, "\n== {title}\n");
}

/// The report and, if it can be found, the desktop folder. Takes some seconds.
pub fn build() -> (String, Option<PathBuf>) {
    // Writing to a String cannot fail.
    let mut out = String::new();
    let settings = gather::settings();
    let (devices, desktop) = devices();
    let _ = writeln!(
        out,
        "system-check {} report, {}",
        env!("CARGO_PKG_VERSION"),
        journal::now()
    );

    heading(&mut out, "Hardware");
    let firmware = &settings.firmware;
    let _ = writeln!(out, "Board {}", firmware.board);
    let _ = writeln!(out, "BIOS {} ({})", firmware.bios_version, firmware.bios_date);
    let _ = writeln!(out, "CPU {}", firmware.cpu);
    for m in &firmware.modules {
        let _ = writeln!(
            out,
            "Memory {}: {} {} MB {} MT/s",
            m.slot, m.part, m.megabytes, m.speed
        );
    }
    let chips = match rgb_sensors::chip_ids() {
        None => "unknown, needs admin and PawnIO".into(),
        Some(ids) if ids.is_empty() => "none of a known kind answered".into(),
        Some(ids) => ids
            .iter()
            .map(|id| format!("0x{id:04X}"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let _ = writeln!(out, "Monitoring chip id: {chips}");
    for device in devices {
        let _ = writeln!(out, "{device}");
    }

    for (title, findings) in &settings.sections {
        heading(&mut out, title);
        if findings.is_empty() {
            out.push_str("      nothing could be read\n");
        }
        for f in findings {
            let mark = match f.level {
                Level::Ok => "ok  ",
                Level::Look => "LOOK",
            };
            let _ = writeln!(out, "{mark}  {}", f.text);
        }
    }

    heading(&mut out, "Temperatures and fans now");
    let temperatures = rgb_sensors::watch(WAIT);
    let fans = rgb_sensors::watch_fans(WAIT);
    for r in temperatures.recv_timeout(WAIT).unwrap_or_default() {
        let _ = writeln!(out, "      {:<32} {:>5.1} °C", r.name, r.celsius);
    }
    for fan in fans.recv_timeout(WAIT).unwrap_or_default() {
        let _ = writeln!(out, "      Fan {:<28} {:>5} RPM", fan.number, fan.rpm);
    }
    out.push_str(match rgb_sensors::access() {
        Access::Full => "",
        Access::NeedsAdmin => "Not run as admin: no CPU and board temperatures or fans.\n",
        Access::NoDriver => "PawnIO is not installed: no CPU and board temperatures or fans.\n",
    });

    heading(&mut out, "What has happened: alerts, newest first");
    let journal = Journal::open();
    let alerts = journal.as_ref().map(|j| j.alerts(30)).unwrap_or_default();
    if alerts.is_empty() {
        out.push_str("      none recorded\n");
    }
    for a in &alerts {
        let _ = writeln!(out, "      {}  {}", a.time, a.text);
    }

    heading(&mut out, "Highest recorded in the last 24 hours");
    let peaks = journal.as_ref().map(peaks).unwrap_or_default();
    if peaks.is_empty() {
        out.push_str("      nothing recorded; the watcher writes this\n");
    }
    for peak in peaks {
        let _ = writeln!(out, "      {peak}");
    }

    heading(&mut out, "Windows errors, last 7 days");
    match events::query() {
        None => out.push_str("      could not be read\n"),
        Some(trouble) => {
            for e in trouble.events {
                let message: String = e.message.chars().take(200).collect();
                let _ = writeln!(
                    out,
                    "{:>5} x {} {} {}  last {}\n        {message}",
                    e.count, e.source, e.id, e.program, e.last
                );
            }
        }
    }

    heading(&mut out, "Versions");
    for v in &settings.versions {
        let _ = writeln!(
            out,
            "      {:<15} {:<48} {} {}",
            v.kind, v.name, v.version, v.date
        );
    }

    heading(&mut out, "Program log, latest lines");
    let log = journal
        .as_ref()
        .and_then(|j| j.folder().parent().map(|p| p.join("rgb.log")))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let lines: Vec<_> = log.lines().collect();
    for line in &lines[lines.len().saturating_sub(LOG_LINES)..] {
        let _ = writeln!(out, "{line}");
    }

    (private(out), desktop)
}

/// Writes the report to `path`, or else to the desktop, and says where.
pub fn save(path: Option<PathBuf>) -> Result<String, String> {
    let (text, desktop) = build();
    let path = path.unwrap_or_else(|| desktop.unwrap_or_default().join(FILE));
    write_file(&path, &text)?;
    let full = std::path::absolute(&path).unwrap_or(path);
    Ok(format!("Report saved: {}", full.display()))
}

fn write_file(path: &std::path::Path, text: &str) -> Result<(), String> {
    // The mark at the start makes older editors read it as UTF-8.
    std::fs::write(path, format!("\u{FEFF}{text}"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_names_in_any_case() {
        assert_eq!(hide(r"C:\Users\Anna\x ANNA", "anna", "<user>"), r"C:\Users\<user>\x <user>");
        assert_eq!(hide("a jo b", "jo", "<user>"), "a jo b");
        assert_eq!(hide("å Anna ö", "anna", "<user>"), "å <user> ö");
    }
}
