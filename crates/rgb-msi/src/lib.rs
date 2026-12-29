//! MSI "Mystic Light" motherboards with the 185-byte USB HID protocol.

mod packet;

use packet::{LEN, Packet, REPORT_ID, ZONES_7D30, ZoneDef};
use rgb_core::{Backend, Device, Effect, Error, Host, Lighting, Result, Zone, log};
use rgb_hid::HidDevice;

const MSI_VID: u16 = 0x1462;
/// Longest feature report of the controller. Windows wants buffers this size.
const MAX_FEATURE_LEN: usize = 725;

struct Board {
    pid: u16,
    name: &'static str,
    zones: &'static [ZoneDef],
}

/// Only boards listed here are ever opened, since the layout differs per model.
const BOARDS: &[Board] = &[Board {
    pid: 0x7D30,
    name: "MSI MPG Z690 CARBON WIFI",
    zones: ZONES_7D30,
}];

pub struct MsiBackend;

impl Backend for MsiBackend {
    fn name(&self) -> &'static str {
        "msi"
    }

    // The product ID is specific to the board, so the host is not needed.
    fn discover(&self, _: &Host) -> Result<Vec<Box<dyn Device>>> {
        let mut devices: Vec<Box<dyn Device>> = Vec::new();
        for board in BOARDS {
            for path in rgb_hid::find(MSI_VID, board.pid)? {
                devices.push(Box::new(Motherboard {
                    board,
                    port: HidDevice::open(&path)?,
                }));
            }
        }
        Ok(devices)
    }
}

/// Exchanges configuration reports; replaced by a fake in tests.
trait Port {
    fn read(&self) -> Result<Packet>;
    fn write(&self, packet: &Packet) -> Result<()>;
}

impl Port for HidDevice {
    fn read(&self) -> Result<Packet> {
        let mut buf = [0u8; MAX_FEATURE_LEN];
        buf[0] = REPORT_ID;
        self.get_feature(&mut buf)?;
        Packet::parse(&buf[..LEN])
    }

    fn write(&self, packet: &Packet) -> Result<()> {
        let mut buf = [0u8; MAX_FEATURE_LEN];
        buf[..LEN].copy_from_slice(packet.bytes());
        log::bytes("msi sent", packet.bytes());
        Ok(self.set_feature(&buf)?)
    }
}

struct Motherboard<P> {
    board: &'static Board,
    port: P,
}

impl<P: Port> Motherboard<P> {
    fn send(&self, current: &Packet, new: &Packet) -> Result<()> {
        current.check_change(new, self.board.zones)?;
        // MSI's own software sends the old state before the new one.
        self.port.write(current)?;
        self.port.write(new)
    }
}

impl<P: Port> Device for Motherboard<P> {
    fn id(&self) -> &str {
        "motherboard"
    }

    fn name(&self) -> &str {
        self.board.name
    }

    fn effects(&self) -> &'static [Effect] {
        Effect::ALL
    }

    fn zones(&self) -> Result<Vec<Zone>> {
        let packet = self.port.read()?;
        Ok(self
            .board
            .zones
            .iter()
            .map(|z| Zone {
                id: z.id,
                state: packet.describe(z),
                lighting: packet.lighting(z),
                effects: z.effects(),
            })
            .collect())
    }

    fn apply(&self, changes: &[(&str, Lighting)], save: bool) -> Result<()> {
        let current = self.port.read()?;
        let mut new = current.clone();
        new.apply(self.board.zones, changes)?;
        new.set_save(save);
        self.send(&current, &new)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        Ok(self.port.read()?.bytes().to_vec())
    }

    fn restore(&self, snapshot: &[u8]) -> Result<()> {
        let new = Packet::parse(snapshot)
            .map_err(|e| Error::Invalid(format!("not a valid backup for this board: {e}")))?;
        self.send(&self.port.read()?, &new)
    }
}

#[cfg(test)]
mod tests;
