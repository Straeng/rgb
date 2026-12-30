//! Everything that is read once: settings and what is worth saying about them.

use crate::checks::{self, Finding};
use crate::gpu;
use crate::smbios::{self, Firmware};
use crate::windows::{self, Version, Volume};

#[derive(Default)]
pub struct Settings {
    pub firmware: Firmware,
    pub volumes: Vec<Volume>,
    pub versions: Vec<Version>,
    pub sections: Vec<(&'static str, Vec<Finding>)>,
}

/// Takes a few seconds, as Windows is slow to answer.
pub fn settings() -> Settings {
    let firmware = smbios::read().unwrap_or_default();
    let windows = windows::query().unwrap_or_default();
    let mut versions = vec![Version {
        kind: "BIOS".into(),
        name: firmware.board.clone(),
        version: firmware.bios_version.clone(),
        date: firmware.bios_date.clone(),
    }];
    versions.extend(windows.versions);
    let sections = vec![
        ("Memory", checks::memory(&firmware)),
        ("Graphics", gpu::check()),
        ("Links, drives, power and screen", windows.findings),
        ("Drive wear", checks::wear(&rgb_sensors::drive_health())),
        ("Windows settings", windows.settings),
    ];
    Settings {
        firmware,
        volumes: windows.volumes,
        versions,
        sections,
    }
}
