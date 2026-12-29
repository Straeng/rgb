//! ASUS motherboards with an "Aura" USB lighting controller.
//!
//! The controller cannot report what it is showing, so zones have no current
//! settings and there is nothing to back up.
#![cfg(windows)]

mod guard;
mod protocol;

use std::time::Duration;

use guard::Guarded;
use protocol::{Channel, LEN, Report};
use rgb_core::{Backend, Device, Effect, Error, Host, Lighting, Result, Zone};
use rgb_hid::HidDevice;

const ASUS_VID: u16 = 0x0B05;
const PID: u16 = 0x19AF;
/// Only boards listed here are ever opened, since other boards with the same
/// controller may be wired differently.
const BOARDS: &[&str] = &["PRIME Z690-A"];
const TIMEOUT: Duration = Duration::from_millis(500);
/// How long the input must stay quiet to count as emptied.
const QUIET: Duration = Duration::from_millis(10);

pub struct AsusBackend;

impl Backend for AsusBackend {
    fn name(&self) -> &'static str {
        "asus"
    }

    fn discover(&self, host: &Host) -> Result<Vec<Box<dyn Device>>> {
        let mut devices: Vec<Box<dyn Device>> = Vec::new();
        let paths = rgb_hid::find(ASUS_VID, PID)?;
        if !paths.is_empty() {
            check(host)?;
        }
        for path in paths {
            let port = HidDevice::open_reports(&path)?;
            devices.push(Box::new(Motherboard::open(port, &host.board)?));
        }
        Ok(devices)
    }
}

fn check(host: &Host) -> Result<()> {
    let asus = host.board_vendor.starts_with("ASUS");
    if asus && BOARDS.contains(&host.board.as_str()) {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "this board ({}) has not been verified, so its controller is left alone",
        host.board
    )))
}

/// Talks to the controller; replaced by a fake in tests.
trait Port {
    fn send(&self, report: &Report) -> Result<()>;
    /// Drops input reports that are already waiting.
    fn drain(&self) -> Result<()>;
    fn receive(&self) -> Result<Option<Report>>;
}

impl Port for HidDevice {
    fn send(&self, report: &Report) -> Result<()> {
        Ok(self.write_report(report, TIMEOUT)?)
    }

    fn drain(&self) -> Result<()> {
        let mut buf = [0; LEN];
        for _ in 0..64 {
            if self.read_report(&mut buf, QUIET)?.is_none() {
                break;
            }
        }
        Ok(())
    }

    fn receive(&self) -> Result<Option<Report>> {
        let mut buf = [0; LEN];
        Ok(self.read_report(&mut buf, TIMEOUT)?.map(|_| buf))
    }
}

/// Sends a request and returns the answer with this ID.
fn request<P: Port>(port: &Guarded<P>, command: u8, reply: u8) -> Result<Report> {
    port.drain()?;
    port.ask(&protocol::message(command, &[]))?;
    port.receive()?
        .filter(|r| r[1] == reply)
        .ok_or_else(|| Error::Protocol(format!("no answer to request {command:#04x}")))
}

struct Motherboard<P> {
    port: Guarded<P>,
    name: String,
    channels: Vec<Channel>,
}

impl<P: Port> Motherboard<P> {
    /// Only asks questions; nothing about the lighting changes.
    fn open(port: P, board: &str) -> Result<Self> {
        let port = Guarded::new(port);
        let firmware = request(&port, protocol::FIRMWARE, protocol::FIRMWARE_REPLY)?;
        let firmware = String::from_utf8_lossy(&firmware[2..18])
            .trim_end_matches('\0')
            .to_string();
        let config = request(&port, protocol::CONFIG, protocol::CONFIG_REPLY)?;
        let info = protocol::channel_info(|select, describe| {
            port.drain()?;
            port.ask(select)?;
            port.ask(describe)?;
            port.receive()
        })?;
        let channels = protocol::channels(&firmware, &config, &info)?;
        Ok(Motherboard {
            port,
            name: format!("ASUS {board} ({firmware})"),
            channels,
        })
    }
}

impl<P: Port> Device for Motherboard<P> {
    fn id(&self) -> &str {
        "motherboard"
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn effects(&self) -> &'static [Effect] {
        protocol::EFFECTS
    }

    fn zones(&self) -> Result<Vec<Zone>> {
        Ok(self
            .channels
            .iter()
            .map(|c| Zone {
                id: c.id,
                state: "current colour unknown".into(),
                lighting: None,
                effects: protocol::EFFECTS,
            })
            .collect())
    }

    fn apply(&self, changes: &[(&str, Lighting)], save: bool) -> Result<()> {
        // Build every message first, so a bad request changes nothing.
        let mut reports = vec![protocol::gen1()];
        for (id, lighting) in changes {
            let channel = self
                .channels
                .iter()
                .find(|c| c.id == *id)
                .ok_or_else(|| Error::Invalid(format!("unknown zone '{id}'")))?;
            reports.extend(protocol::set(channel, lighting)?);
        }
        if save {
            reports.push(protocol::commit());
        }
        self.port.change(&reports, &self.channels, save)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        Err(no_backup())
    }

    fn restore(&self, _: &[u8]) -> Result<()> {
        Err(no_backup())
    }
}

fn no_backup() -> Error {
    Error::Unsupported("this controller cannot report its lighting, so there is no backup".into())
}

#[cfg(test)]
mod tests;
