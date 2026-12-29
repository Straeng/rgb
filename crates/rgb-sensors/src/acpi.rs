//! Thermal zones defined by the firmware, through Windows performance counters.

use crate::pdh::Counter;
use crate::{Reading, Source};

pub struct ThermalZones(Counter);

impl ThermalZones {
    pub fn open() -> Option<Self> {
        Counter::open(r"\Thermal Zone Information(*)\High Precision Temperature").map(Self)
    }
}

impl Source for ThermalZones {
    fn read(&mut self, out: &mut Vec<Reading>) {
        for (zone, value) in self.0.read() {
            out.push(Reading {
                name: format!("ACPI zone {}", zone.rsplit('.').next().unwrap_or(&zone)),
                id: format!("acpi/{zone}"),
                // Reported in tenths of a kelvin.
                celsius: (value / 10.0 - 273.15) as f32,
            });
        }
    }
}
