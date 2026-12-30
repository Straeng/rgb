//! Runs in the background: writes down figures and alerts, and says so with an
//! icon beside the clock.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rgb_core::log;

use crate::alerts::{self, Rules};
use crate::checks::Level;
use crate::events;
use crate::gpu::{self, Live};
use crate::history;
use crate::journal::{self, Alert, Journal};
use crate::tray::{Action, Tray};
use crate::windows;

const INTERVAL: Duration = Duration::from_secs(5);
/// How often a line of figures is written.
const RECORD: Duration = Duration::from_secs(60);
/// How often Windows errors are looked for.
const ERRORS: Duration = Duration::from_secs(10 * 60);
/// How often drives and devices are checked.
const LASTING: Duration = Duration::from_secs(6 * 60 * 60);
/// Temperatures, loads, clock, power and fans, as in the journal's header.
const COLUMNS: usize = 15;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
    fn FreeConsole() -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: *mut c_void,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        folder: *const u16,
        show: i32,
    ) -> isize;
}

/// True if no other watcher runs. The name is held until the program ends.
fn only_one() -> bool {
    let name: Vec<u16> = "Local\\system-check-watch\0".encode_utf16().collect();
    // SAFETY: a NUL-terminated name; the handle is deliberately never closed.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        const ALREADY_EXISTS: u32 = 183;
        !mutex.is_null() && GetLastError() != ALREADY_EXISTS
    }
}

fn open_console() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated path; the other strings may be null.
    unsafe { ShellExecuteW(null_mut(), null(), exe.as_ptr(), null(), null(), 1) };
}

struct Checked {
    errors: Vec<String>,
    /// Conditions that last, such as a full drive. `None` when not looked for.
    lasting: Option<Vec<String>>,
}

/// `None` if Windows could not be asked.
fn lasting() -> Option<Vec<String>> {
    let answer = windows::query()?;
    let wear = crate::checks::wear(&rgb_sensors::drive_health());
    Some(
        wear.into_iter()
            .chain(
                answer
                    .findings
                    .into_iter()
                    // Full drives and devices Windows cannot run.
                    .filter(|f| f.text.contains("GB free") || f.text.contains("problem")),
            )
            .filter(|f| f.level == Level::Look)
            .map(|f| f.text)
            .collect(),
    )
}

/// Windows errors and settings are slow to ask for, so they come on a thread.
fn slow_checks(since: String) -> Receiver<Checked> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let mut since = since;
        let mut lasting_due = Instant::now();
        loop {
            let mut errors = Vec::new();
            if let Some(trouble) = events::query() {
                errors = alerts::new_errors(&trouble.events, &since);
                if let Some(newest) = trouble.events.iter().map(|e| &e.last).max() {
                    since = since.max(newest.clone());
                }
            }
            let due = Instant::now() >= lasting_due;
            if due {
                lasting_due += LASTING;
            }
            let lasting = due.then(lasting).flatten();
            if send.send(Checked { errors, lasting }).is_err() {
                break;
            }
            std::thread::sleep(ERRORS);
        }
    });
    receive
}

/// Which condition a text is about, whatever its figures are today.
fn key(text: &str) -> String {
    text.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// The conditions not already among the keys, and the keys to remember, so that
/// each is said once until it has gone away.
fn newly(found: &[String], known: &str) -> (Vec<String>, String) {
    let new = found
        .iter()
        .filter(|text| !known.lines().any(|k| k == key(text)))
        .cloned()
        .collect();
    let keys: Vec<_> = found.iter().map(|text| key(text)).collect();
    (new, keys.join("\n"))
}

/// The highest value of each column since the last record, which shows peaks
/// that an average would hide.
fn keep_highest(highest: &mut [Option<f64>], values: &[Option<f64>]) {
    for (high, value) in highest.iter_mut().zip(values) {
        if let Some(v) = value {
            *high = Some(high.map_or(*v, |h| h.max(*v)));
        }
    }
}

pub fn run() -> Result<(), String> {
    if !only_one() {
        return Err("a watcher is already running".into());
    }
    let journal = Journal::open().ok_or("APPDATA is not set")?;
    let mut tray = Tray::new("system-check: starting").ok_or("could not make the icon")?;
    log::line(format_args!("watch: writing to {}", journal.folder().display()));
    // Nothing more is printed, so the window can go.
    // SAFETY: takes no arguments.
    unsafe { FreeConsole() };

    let temperatures = rgb_sensors::watch(INTERVAL);
    let fans = rgb_sensors::watch_fans(INTERVAL);
    let usage = rgb_sensors::watch_usage(INTERVAL);
    let throttle = rgb_sensors::watch_throttle(INTERVAL);
    let (card, _card_tool) = gpu::watch(INTERVAL);
    // Errors since the last run are still news, such as the crash that ended it.
    let since = journal
        .mark("errors")
        .unwrap_or_else(|| journal::now()[..16].to_string());
    let checks = slow_checks(since);

    let mut rules = Rules::default();
    let (mut temps, mut speeds) = (Vec::new(), Vec::new());
    let mut latest_usage = rgb_sensors::Usage::default();
    let mut live = Live::default();
    let mut slowed = None;
    let mut highest = [None; COLUMNS];
    let mut next = Instant::now() + INTERVAL;
    let mut record = Instant::now() + RECORD;

    let raise = |tray: &mut Tray, text: String| {
        let alert = Alert {
            time: journal::now(),
            text,
        };
        if let Err(e) = journal.alert(&alert) {
            log::line(format_args!("watch: cannot write alert: {e}"));
        }
        tray.notify("system-check", &alert.text);
    };

    loop {
        match tray.poll() {
            Some(Action::Exit) => return Ok(()),
            Some(Action::Open) => open_console(),
            None => {}
        }
        for checked in checks.try_iter() {
            for text in checked.errors {
                raise(&mut tray, text);
            }
            if let Some(found) = checked.lasting {
                let known = journal.mark("lasting").unwrap_or_default();
                let (new, keys) = newly(&found, &known);
                for text in new {
                    raise(&mut tray, text);
                }
                let _ = journal.set_mark("lasting", &keys);
            }
            let _ = journal.set_mark("errors", &journal::now()[..16]);
        }
        temps = temperatures.try_iter().last().unwrap_or(temps);
        speeds = fans.try_iter().last().unwrap_or(speeds);
        latest_usage = usage.try_iter().last().unwrap_or(latest_usage);
        live = card.try_iter().last().unwrap_or(live);
        slowed = throttle.try_iter().last().unwrap_or(slowed);

        if Instant::now() >= next {
            next = Instant::now() + INTERVAL;
            let figures = history::figures(&temps, &latest_usage, &speeds);
            let cpu_heat = slowed.is_some_and(|t| t.heat);
            let at = Instant::now();
            for text in rules.readings(at, &figures, &speeds, cpu_heat, live.heat()) {
                raise(&mut tray, text);
            }
            let mut values = figures[..6].to_vec();
            values.push(latest_usage.cpu_mhz.map(f64::from));
            values.push(live.watts.map(f64::from));
            values.extend_from_slice(&figures[6..]);
            keep_highest(&mut highest, &values);

            let degrees = |v: Option<f64>| v.map_or("--".into(), |v| format!("{v:.0} °C"));
            let warm = figures[0].is_some_and(|t| t >= 75.0)
                || figures[1].is_some_and(|t| t >= 70.0)
                || cpu_heat
                || live.heat();
            let text = format!(
                "system-check\nCPU {}  GPU {}",
                degrees(figures[0]),
                degrees(figures[1])
            );
            tray.status(&text, warm);
        }
        if Instant::now() >= record {
            record = Instant::now() + RECORD;
            if let Err(e) = journal.figures(&journal::now(), &highest) {
                log::line(format_args!("watch: cannot write figures: {e}"));
            }
            highest = [None; COLUMNS];
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_a_lasting_condition_once() {
        let full = |letter: &str, free: u32| format!("{letter}: has {free} GB free.");
        let (new, known) = newly(&[full("C", 20), full("D", 104)], "");
        assert_eq!(new.len(), 2);
        let (new, known) = newly(&[full("C", 19)], &known);
        assert!(new.is_empty());
        let (new, _) = newly(&[full("C", 19), full("D", 90)], &known);
        assert_eq!(new, [full("D", 90)]);
    }
}
