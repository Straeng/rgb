//! The only way to the controller. Every message is checked against a list of
//! what is known to be harmless; anything else is refused, so a mistake
//! elsewhere cannot reach the hardware.

use rgb_core::{Error, Result, log};

use crate::protocol::{self, Channel, Report};
use crate::Port;

pub struct Guarded<P> {
    port: P,
}

impl<P: Port> Guarded<P> {
    pub fn new(port: P) -> Self {
        Guarded { port }
    }

    /// Sends a question. These change nothing.
    pub fn ask(&self, report: &Report) -> Result<()> {
        if !protocol::is_question(report) {
            return Err(refused(report));
        }
        self.send(report)
    }

    /// Sends lighting changes, or none of them if any is not allowed. Writing to
    /// flash is only allowed with `save`.
    pub fn change(&self, reports: &[Report], channels: &[Channel], save: bool) -> Result<()> {
        if let Some(bad) = reports
            .iter()
            .find(|r| !protocol::is_safe_change(r, channels, save))
        {
            return Err(refused(bad));
        }
        for report in reports {
            self.send(report)?;
            if *report == protocol::gen1() {
                // The firmware needs a moment to switch.
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        Ok(())
    }

    fn send(&self, report: &Report) -> Result<()> {
        let result = self.port.send(report);
        let label = match &result {
            Ok(()) => "asus sent",
            Err(e) => &format!("asus failed ({e})"),
        };
        log::bytes(label, report);
        result
    }

    pub fn drain(&self) -> Result<()> {
        self.port.drain()
    }

    pub fn receive(&self) -> Result<Option<Report>> {
        let reply = self.port.receive()?;
        log::bytes("asus received", reply.as_ref().map_or(&[], |r| r.as_slice()));
        Ok(reply)
    }

    #[cfg(test)]
    pub fn port(&self) -> &P {
        &self.port
    }
}

fn refused(report: &Report) -> Error {
    log::bytes("asus refused", report);
    Error::Unsupported(format!(
        "refused to send an unrecognised command ({:#04x}) to the controller",
        report[1]
    ))
}
