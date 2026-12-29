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
mod pawnio;
mod pdh;
mod usage;

pub use pawnio::{Access, access};
pub use usage::{Memory, Usage};

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// Stays the same between runs, so settings can refer to it.
    pub id: String,
    pub name: String,
    pub celsius: f32,
}

trait Source {
    /// Adds the sensors that can be read right now.
    fn read(&mut self, out: &mut Vec<Reading>);
}

/// Sources whose hardware or driver is missing are left out.
fn sources() -> Vec<Box<dyn Source>> {
    let mut all: Vec<Box<dyn Source>> = Vec::new();
    if let Some(cpu) = cpu::Cpu::open() {
        all.push(Box::new(cpu));
    }
    if let Some(board) = board::Board::open() {
        all.push(Box::new(board));
    }
    let adl = adl::Adl::open();
    let skip_amd = adl.is_some();
    if let Some(adl) = adl {
        all.push(Box::new(adl));
    }
    all.push(Box::new(d3dkmt::Gpus { skip_amd }));
    all.push(Box::new(disk::Disks));
    if let Some(acpi) = acpi::ThermalZones::open() {
        all.push(Box::new(acpi));
    }
    all
}

/// Reads all temperatures at this interval.
pub fn watch(interval: Duration) -> Receiver<Vec<Reading>> {
    poll(interval, sources, |sources| {
        let mut readings = Vec::new();
        for source in sources {
            source.read(&mut readings);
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
