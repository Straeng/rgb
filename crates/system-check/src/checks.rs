//! What can be said about the settings. Each check is a function from what was
//! read to findings, so new ones can be added without touching the others.

use rgb_sensors::DriveHealth;

use crate::smbios::{Firmware, Module};

#[derive(Debug, PartialEq)]
pub enum Level {
    Ok,
    Look,
}

#[derive(Debug)]
pub struct Finding {
    pub level: Level,
    pub text: String,
}

pub fn finding(level: Level, text: String) -> Finding {
    Finding { level, text }
}

pub fn memory(firmware: &Firmware) -> Vec<Finding> {
    [memory_speed, memory_channels]
        .iter()
        .flat_map(|check| check(&firmware.modules))
        .collect()
}

pub fn wear(drives: &[DriveHealth]) -> Vec<Finding> {
    drives
        .iter()
        .map(|d| {
            let worn = d.warning != 0
                || d.media_errors > 0
                || d.used >= 80
                || d.spare <= d.spare_limit;
            finding(
                if worn { Level::Look } else { Level::Ok },
                format!(
                    "{}: {}% of rated life used, {}% spare, {:.1} TB written, {} hours on, \
                     {} media errors, {} unsafe shutdowns{}",
                    d.name,
                    d.used,
                    d.spare,
                    d.written_bytes as f64 / 1e12,
                    d.power_on_hours,
                    d.media_errors,
                    d.unsafe_shutdowns,
                    if d.warning != 0 {
                        ". The drive reports a warning: back up now."
                    } else {
                        "."
                    }
                ),
            )
        })
        .collect()
}

/// The first `n` characters, if they are all digits.
fn digits(from: &str, n: usize) -> Option<&str> {
    let d = from.get(..n)?;
    d.bytes().all(|b| b.is_ascii_digit()).then_some(d)
}

/// The speed a part number promises. The firmware only reports the speed in use,
/// so this is read from the naming schemes of common makers.
fn rated_speed(part: &str) -> Option<u16> {
    let part = part.to_ascii_uppercase();
    // Corsair: CMH32GX5M2E6000Z36
    if part.starts_with("CM") {
        let (_, kit) = part.split_once("GX")?;
        // Skip the generation, module count and revision letter.
        return digits(kit.get(4..)?, 4)?.parse().ok();
    }
    // G.Skill: F5-6000J3636F16GX2
    if part.starts_with("F4-") || part.starts_with("F5-") {
        return digits(&part[3..], 4)?.parse().ok();
    }
    // Kingston: KF560C36, in hundreds.
    if let Some(rest) = part.strip_prefix("KF") {
        return digits(rest.get(1..)?, 2)?.parse::<u16>().ok().map(|n| n * 100);
    }
    None
}

fn memory_speed(modules: &[Module]) -> Vec<Finding> {
    modules
        .iter()
        .map(|m| {
            let what = format!("{} ({}, {} GB)", m.slot, m.part, m.megabytes / 1024);
            match rated_speed(&m.part) {
                Some(rated) if m.speed > 0 && m.speed < rated => finding(
                    Level::Look,
                    format!(
                        "{what} runs at {} MT/s; its part number says {rated}. \
                         Check the memory profile in the BIOS. A profile is overclocking \
                         and may not be stable.",
                        m.speed
                    ),
                ),
                Some(rated) if m.speed > 0 => finding(
                    Level::Ok,
                    format!("{what} runs at {} MT/s, rated {rated}.", m.speed),
                ),
                _ => finding(
                    Level::Ok,
                    format!("{what}: {} MT/s, rating unknown.", m.speed),
                ),
            }
        })
        .collect()
}

/// Two or more modules should not all sit on one memory controller. Only slot
/// names that say which controller they are on can be judged.
fn memory_channels(modules: &[Module]) -> Vec<Finding> {
    let controllers: Option<Vec<&str>> = modules
        .iter()
        .map(|m| {
            let (controller, _) = m.slot.split_once('-')?;
            controller.starts_with("Controller").then_some(controller)
        })
        .collect();
    let Some(controllers) = controllers.filter(|c| c.len() > 1) else {
        return Vec::new();
    };
    if controllers.iter().all(|c| *c == controllers[0]) {
        vec![finding(
            Level::Look,
            "All memory modules are on one controller, so they share one channel, which \
             costs bandwidth and can limit speed. With two modules, the manual usually \
             says slots A2 and B2. Check it, and move them with the power off."
                .into(),
        )]
    } else {
        vec![finding(
            Level::Ok,
            "Memory is spread over both controllers.".into(),
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(slot: &str, speed: u16) -> Module {
        Module {
            slot: slot.into(),
            part: "CMH32GX5M2E6000Z36".into(),
            megabytes: 16384,
            speed,
        }
    }

    #[test]
    fn reads_ratings_from_part_numbers() {
        assert_eq!(rated_speed("CMH32GX5M2E6000Z36"), Some(6000));
        assert_eq!(rated_speed("CMK16GX4M2B3200C16"), Some(3200));
        assert_eq!(rated_speed("F5-6000J3636F16G"), Some(6000));
        assert_eq!(rated_speed("KF560C36BBE-16"), Some(6000));
        for unknown in ["", "CM", "CMHGX", "F5-", "KF", "M323R2GA3BB0-CQKOL"] {
            assert_eq!(rated_speed(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn flags_slow_memory_sharing_a_controller() {
        let firmware = Firmware {
            modules: vec![
                module("Controller0-DIMM0", 4000),
                module("Controller0-DIMM1", 4000),
            ],
            ..Default::default()
        };
        let found = memory(&firmware);
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|f| f.level == Level::Look));
    }

    #[test]
    fn flags_a_worn_drive() {
        let good = DriveHealth {
            name: "SSD".into(),
            warning: 0,
            spare: 100,
            spare_limit: 10,
            used: 3,
            written_bytes: 12_000_000_000_000,
            power_on_hours: 4000,
            unsafe_shutdowns: 9,
            media_errors: 0,
        };
        let bad = DriveHealth {
            media_errors: 2,
            ..good.clone()
        };
        let found = wear(&[good, bad]);
        assert_eq!((&found[0].level, &found[1].level), (&Level::Ok, &Level::Look));
        assert!(found[0].text.contains("12.0 TB written"));
    }

    #[test]
    fn accepts_a_good_setup() {
        let firmware = Firmware {
            modules: vec![
                module("Controller0-DIMM1", 6000),
                module("Controller1-DIMM1", 6000),
            ],
            ..Default::default()
        };
        assert!(memory(&firmware).iter().all(|f| f.level == Level::Ok));
        // Unfamiliar slot names are not judged.
        assert!(memory_channels(&[module("DIMM_A1", 1), module("DIMM_A2", 1)]).is_empty());
    }
}
