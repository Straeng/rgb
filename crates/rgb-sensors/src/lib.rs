//! Reads the temperature sensors of this PC, and how busy it is. CPU and motherboard sensors need
//! admin rights and the PawnIO driver; all others work without.
//!
//! Each kind of sensor is a [`Source`]; add new ones to [`sources`].
#![cfg(windows)]

mod acpi;
mod adl;
mod board;
mod cpu;
mod d3dkmt;
mod disk;
mod ioctl;
mod library;
mod nct6798;
mod pawnio;
mod pdh;
mod usage;

pub use cpu::Throttle;
pub use nct6798::chip_ids;
pub use disk::{DriveHealth, drive_health};
pub use pawnio::{Access, access};
pub use usage::{Memory, Usage};

use rgb_core::log::line;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// Stays the same between runs, so settings can refer to it.
    pub id: String,
    pub name: String,
    pub celsius: f32,
}

/// A fan input of the motherboard chip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fan {
    pub number: usize,
    /// 0 when nothing is turning.
    pub rpm: u32,
}

/// Reads fan speeds at this interval. Always empty without admin rights, PawnIO
/// or a chip whose fans can be read.
pub fn watch_fans(interval: Duration) -> Receiver<Vec<Fan>> {
    poll(interval, nct6798::Nct6798::open, |chip| {
        chip.as_mut().map(nct6798::Nct6798::fans).unwrap_or_default()
    })
}

/// `None` without admin rights, PawnIO or an Intel CPU.
pub fn watch_throttle(interval: Duration) -> Receiver<Option<Throttle>> {
    poll(interval, cpu::Cpu::open, |cpu| {
        cpu.as_ref().and_then(cpu::Cpu::throttle)
    })
}

trait Source {
    /// Adds the sensors that can be read right now.
    fn read(&mut self, out: &mut Vec<Reading>);
}

/// Sources whose hardware or driver is missing are left out.
fn sources() -> Vec<Box<dyn Source>> {
    line(format_args!("sensors: driver access {:?}", access()));
    let mut all: Vec<Box<dyn Source>> = Vec::new();
    add(&mut all, "Intel CPU", cpu::Cpu::open());
    add(&mut all, "NCT6687D board chip", board::Board::open());
    add(&mut all, "NCT6798D board chip", nct6798::Nct6798::open());
    let adl = adl::Adl::open();
    let skip_amd = adl.is_some();
    add(&mut all, "AMD library", adl);
    all.push(Box::new(d3dkmt::Gpus { skip_amd }));
    all.push(Box::new(disk::Disks));
    add(&mut all, "ACPI zones", acpi::ThermalZones::open());
    all
}

fn add<S: Source + 'static>(all: &mut Vec<Box<dyn Source>>, name: &str, source: Option<S>) {
    let state = if source.is_some() { "found" } else { "not available" };
    line(format_args!("sensors: {name} {state}"));
    if let Some(source) = source {
        all.push(Box::new(source));
    }
}

/// Reads all temperatures at this interval.
pub fn watch(interval: Duration) -> Receiver<Vec<Reading>> {
    let open = || (sources(), false);
    poll(interval, open, |(sources, logged)| {
        let mut readings = Vec::new();
        for source in sources {
            source.read(&mut readings);
        }
        // The first round only, so the log does not grow while running.
        if !*logged {
            for r in &readings {
                // The name, as some ids hold serial numbers.
                line(format_args!("sensors: {} = {:.1} C", r.name, r.celsius));
            }
            *logged = true;
        }
        readings.retain(|r| plausible(r.celsius));
        readings
    })
}

/// Measures processor, graphics card and memory usage at this interval.
pub fn watch_usage(interval: Duration) -> Receiver<Usage> {
    poll(interval, usage::Meter::open, usage::Meter::read)
}

/// Reads on a background thread, so a slow driver never blocks the caller. The
/// thread ends once the receiver is dropped.
fn poll<S: 'static, T: Send + 'static>(
    interval: Duration,
    open: fn() -> S,
    read: fn(&mut S) -> T,
) -> Receiver<T> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let mut source = open();
        while send.send(read(&mut source)).is_ok() {
            std::thread::sleep(interval);
        }
    });
    receive
}

/// Drivers report 0 or extreme values for sensors that are not fitted.
fn plausible(celsius: f32) -> bool {
    celsius != 0.0 && (-40.0..=200.0).contains(&celsius)
}

/// Text up to the first NUL.
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn wide_text(units: &[u16]) -> String {
    let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_string()
}
