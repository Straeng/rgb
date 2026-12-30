//! What is worth interrupting the user about. Readings must stay bad for a while,
//! and the same thing is not said again for half an hour.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use rgb_sensors::Fan;

use crate::events::Event;

const QUIET: Duration = Duration::from_secs(30 * 60);
/// Readings in a row before a temperature or a stopped fan counts.
const TEMPERATURE_SAMPLES: u32 = 3;
const HEAT_SAMPLES: u32 = 2;

/// Name, figure index and the temperature that is too hot.
const LIMITS: [(&str, usize, f64); 3] = [("CPU", 0, 90.0), ("GPU", 1, 83.0), ("Board", 2, 70.0)];

#[derive(Default)]
pub struct Rules {
    /// Readings in a row for which each condition has held.
    held: HashMap<String, u32>,
    said: HashMap<String, Instant>,
    turning: HashSet<usize>,
}

impl Rules {
    /// The text, the first time `active` has held for `samples` readings.
    fn when(
        &mut self,
        key: &str,
        active: bool,
        samples: u32,
        at: Instant,
        text: impl FnOnce() -> String,
    ) -> Option<String> {
        let held = self.held.entry(key.into()).or_default();
        *held = if active { held.saturating_add(1) } else { 0 };
        if *held < samples {
            return None;
        }
        self.once(key, at).then(text)
    }

    /// True if this has not been said lately.
    pub fn once(&mut self, key: &str, at: Instant) -> bool {
        let quiet = self.said.get(key).is_some_and(|last| at - *last < QUIET);
        if !quiet {
            self.said.insert(key.into(), at);
        }
        !quiet
    }

    pub fn readings(
        &mut self,
        at: Instant,
        figures: &[Option<f64>],
        fans: &[Fan],
        cpu_heat: bool,
        gpu_heat: bool,
    ) -> Vec<String> {
        let mut found = Vec::new();
        for (name, figure, limit) in LIMITS {
            let value = figures.get(figure).copied().flatten().unwrap_or(0.0);
            found.extend(self.when(name, value >= limit, TEMPERATURE_SAMPLES, at, || {
                format!("{name} is hot: {value:.0} °C (limit {limit:.0}).")
            }));
        }
        for (name, hot) in [("CPU", cpu_heat), ("GPU", gpu_heat)] {
            let key = format!("{name} throttle");
            found.extend(self.when(&key, hot, HEAT_SAMPLES, at, || {
                format!("{name} is being slowed down by heat.")
            }));
        }
        for fan in fans {
            if fan.rpm > 0 {
                self.turning.insert(fan.number);
            }
            let stopped = fan.rpm == 0 && self.turning.contains(&fan.number);
            let key = format!("fan {}", fan.number);
            found.extend(self.when(&key, stopped, TEMPERATURE_SAMPLES, at, || {
                format!("Fan {} has stopped.", fan.number)
            }));
        }
        found
    }
}

/// Errors that point at the hardware or a driver.
fn serious(event: &Event) -> bool {
    let source = event.source.to_ascii_lowercase();
    matches!(
        (source.as_str(), event.id),
        ("microsoft-windows-whea-logger" | "nvlddmkm" | "amdkmdag", _)
            | ("disk" | "stornvme" | "ntfs" | "microsoft-windows-ntfs", _)
            | ("display", 4101)
            | ("microsoft-windows-kernel-power", 41)
            | ("microsoft-windows-wer-systemerrorreporting", 1001)
    )
}

/// Serious errors newer than `since`, given to the minute.
pub fn new_errors(events: &[Event], since: &str) -> Vec<String> {
    events
        .iter()
        .filter(|e| serious(e) && e.last.as_str() > since)
        .map(|e| {
            let what = crate::events::meaning(e).unwrap_or("A hardware or driver error.");
            format!("{what} ({} {}, {})", e.source, e.id, e.last)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_before_speaking_and_does_not_repeat() {
        let mut rules = Rules::default();
        let start = Instant::now();
        let hot = [Some(95.0), Some(40.0), None];
        let mut read = |seconds, figures: &[Option<f64>], rpm| {
            let fans = [Fan { number: 2, rpm }];
            let at = start + Duration::from_secs(seconds);
            rules.readings(at, figures, &fans, false, false)
        };
        assert!(read(0, &hot, 900).is_empty());
        assert!(read(5, &hot, 0).is_empty());
        assert_eq!(read(10, &hot, 0), ["CPU is hot: 95 °C (limit 90)."]);
        assert_eq!(read(15, &hot, 0), ["Fan 2 has stopped."]);
        assert!(read(20, &hot, 0).is_empty());
        assert_eq!(read(1900, &hot, 0).len(), 2);
    }

    #[test]
    fn a_fan_that_never_turned_is_not_stopped() {
        let mut rules = Rules::default();
        let fans = [Fan { number: 1, rpm: 0 }];
        for _ in 0..5 {
            assert!(rules.readings(Instant::now(), &[], &fans, false, false).is_empty());
        }
    }

    #[test]
    fn picks_new_hardware_errors_only() {
        let event = |source: &str, id, last: &str| Event {
            count: 1,
            source: source.into(),
            id,
            program: String::new(),
            last: last.into(),
            message: String::new(),
        };
        let events = [
            event("Microsoft-Windows-Kernel-Power", 41, "2026-12-30 09:00"),
            event("Microsoft-Windows-WHEA-Logger", 18, "2026-12-01 09:00"),
            event("Application Error", 1000, "2026-12-30 09:00"),
        ];
        let found = new_errors(&events, "2026-12-29 00:00");
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("restarted without shutting down"));
    }
}
