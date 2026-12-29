//! Motherboard sensors on a Nuvoton NCT6687D monitoring chip, used by many MSI
//! boards.
//!
//! Only registers that select what to read are written. Fan control and other
//! settings of the chip are never touched.

use std::ffi::c_void;
use std::io::Result;
use std::ptr::null;
use std::time::{Duration, Instant};

use crate::library::wide;
use crate::pawnio::Module;
use crate::{Reading, Source};

const MODULE: &[u8] = include_bytes!("../pawnio/LpcIO.bin");

/// Chip ID without the revision in the last digit.
const NCT6687: u16 = 0xD590;
const REG_DEVICE: u8 = 0x07;
const REG_ID: u8 = 0x20;
const REG_ADDRESS: u8 = 0x60;
const MONITOR_DEVICE: u8 = 0x0B;

/// Offset of the page, index and data ports.
const PORTS: u16 = 4;
const PAGE_FREE: u8 = 0xFF;
const PAGE_TIMEOUT: Duration = Duration::from_millis(100);

const VALUES: u16 = 0x100;
const CONFIG: u16 = 0x180;
const KINDS: u16 = 0x1A0;
/// Slots with a kind from here on measure voltages.
const FIRST_VOLTAGE: u8 = 0x60;

/// What MSI connects to each slot of the chip.
const NAMES: [&str; 11] = [
    "Board CPU",
    "Board system",
    "Board VRM",
    "Board chipset",
    "Board CPU socket",
    "Board PCIe 1",
    "Board M.2 1",
    "Board slot 8",
    "Board slot 9",
    "Board slot 10",
    "Board slot 11",
];

/// Raw access to the chip, replaced by a fake in tests.
pub(crate) trait Io {
    fn select_slot(&self, slot: u8) -> Result<()>;
    /// Lets the driver look up which ports the chip uses.
    fn find_ports(&self) -> Result<()>;
    fn read(&self, port: u16) -> Result<u8>;
    fn write(&self, port: u16, value: u8) -> Result<()>;
}

impl Io for Module {
    fn select_slot(&self, slot: u8) -> Result<()> {
        self.run("ioctl_select_slot", &[slot.into()])
    }
    fn find_ports(&self) -> Result<()> {
        self.run("ioctl_find_bars", &[])
    }
    fn read(&self, port: u16) -> Result<u8> {
        Ok(self.get("ioctl_pio_inb", &[port.into()])? as u8)
    }
    fn write(&self, port: u16, value: u8) -> Result<()> {
        self.run("ioctl_pio_outb", &[port.into(), value.into()])
    }
}

struct Chip<I> {
    io: I,
    base: u16,
}

impl<I: Io> Chip<I> {
    fn detect(io: I) -> Option<Self> {
        let mut base = None;
        for (slot, port) in [(0, 0x2E), (1, 0x4E)] {
            io.select_slot(slot).ok()?;
            base = find_monitor(&io, port).ok().flatten();
            if base.is_some() {
                break;
            }
        }
        Some(Chip { io, base: base? })
    }

    fn register(&self, register: u16) -> Result<u8> {
        let [page, index, data] = [0, 1, 2].map(|n| self.base + PORTS + n);
        let start = Instant::now();
        // Firmware may be using the ports; it frees them when it is done.
        while self.io.read(page)? != PAGE_FREE && start.elapsed() < PAGE_TIMEOUT {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.io.write(page, PAGE_FREE)?;
        let [high, low] = register.to_be_bytes();
        self.io.write(page, high)?;
        let value = self.io.write(index, low).and_then(|()| self.io.read(data));
        self.io.write(page, PAGE_FREE)?;
        value
    }

    fn temperatures(&self) -> Result<Vec<(usize, f32)>> {
        let mut found = Vec::new();
        // The top bit is set while the chip is measuring.
        if self.register(CONFIG)? & 0x80 == 0 {
            return Ok(found);
        }
        for slot in 0..NAMES.len() {
            let kind = self.register(KINDS + slot as u16)? & 0x7F;
            if kind != 0 && kind < FIRST_VOLTAGE {
                let at = VALUES + 2 * slot as u16;
                let whole = self.register(at)? as i8;
                let half = self.register(at + 1)? >> 7;
                found.push((slot, f32::from(whole) + f32::from(half) * 0.5));
            }
        }
        Ok(found)
    }
}

/// Address of the monitoring ports, if this is a chip we know.
fn find_monitor(io: &impl Io, port: u16) -> Result<Option<u16>> {
    let byte = |register: u8| {
        io.write(port, register)?;
        io.read(port + 1)
    };
    let word = |register: u8| {
        Ok::<_, std::io::Error>(u16::from_be_bytes([byte(register)?, byte(register + 1)?]))
    };

    // Writing this twice opens the chip's configuration.
    io.write(port, 0x87)?;
    io.write(port, 0x87)?;
    let found = (|| {
        if word(REG_ID)? & 0xFFF0 != NCT6687 {
            return Ok(None);
        }
        io.find_ports()?;
        io.write(port, REG_DEVICE)?;
        io.write(port + 1, MONITOR_DEVICE)?;
        let base = word(REG_ADDRESS)? & !7;
        Ok((base >= 0x100 && base != 0xFFF8).then_some(base))
    })();
    // Always close the configuration again.
    io.write(port, 0xAA)?;
    found
}

pub struct Board {
    chip: Chip<Module>,
    lock: BusLock,
}

impl Board {
    /// `None` without admin rights, PawnIO or a known chip.
    pub fn open() -> Option<Self> {
        let module = Module::load(MODULE).ok()?;
        let lock = BusLock::open()?;
        let chip = lock.hold(|| Chip::detect(module))??;
        Some(Board { chip, lock })
    }
}

impl Source for Board {
    fn read(&mut self, out: &mut Vec<Reading>) {
        let Some(Ok(found)) = self.lock.hold(|| self.chip.temperatures()) else {
            return;
        };
        out.extend(found.into_iter().map(|(slot, celsius)| Reading {
            id: format!("board/{slot}"),
            name: NAMES[slot].into(),
            celsius,
        }));
    }
}

const WAIT_OBJECT_0: u32 = 0;
/// The previous owner ended without releasing it; it is ours now.
const WAIT_ABANDONED: u32 = 0x80;
const LOCK_TIMEOUT_MS: u32 = 500;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> *mut c_void;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn ReleaseMutex(handle: *mut c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

/// The lock hardware monitors such as FanControl and HWiNFO share, so that two
/// programs do not use the chip at the same time.
pub(crate) struct BusLock(*mut c_void);

impl BusLock {
    pub(crate) fn open() -> Option<Self> {
        let name = wide(r"Global\Access_ISABUS.HTP.Method");
        // SAFETY: `name` is NUL-terminated.
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        (!handle.is_null()).then_some(BusLock(handle))
    }

    /// `None` if another program keeps the lock too long.
    pub(crate) fn hold<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        struct Held(*mut c_void);
        impl Drop for Held {
            fn drop(&mut self) {
                // SAFETY: only created while this thread owns the lock.
                unsafe { ReleaseMutex(self.0) };
            }
        }
        // SAFETY: the handle is open.
        match unsafe { WaitForSingleObject(self.0, LOCK_TIMEOUT_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                let _held = Held(self.0);
                Some(f())
            }
            _ => None,
        }
    }
}

impl Drop for BusLock {
    fn drop(&mut self) {
        // SAFETY: opened in `open` and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// A chip at port 0x4E with its monitor at 0xA20.
    #[derive(Default)]
    struct Fake {
        id: u16,
        registers: HashMap<u16, u8>,
        selected: Cell<u8>,
        page: Cell<u8>,
        index: Cell<u8>,
        writes: RefCell<Vec<(u16, u8)>>,
    }

    impl Io for Fake {
        fn select_slot(&self, _: u8) -> Result<()> {
            Ok(())
        }
        fn find_ports(&self) -> Result<()> {
            Ok(())
        }
        fn read(&self, port: u16) -> Result<u8> {
            Ok(match (port, self.selected.get()) {
                (0x4F, 0x20) => (self.id >> 8) as u8,
                (0x4F, 0x21) => self.id as u8,
                (0x4F, 0x60) => 0x0A,
                (0x4F, 0x61) => 0x20,
                (0xA24, _) => self.page.get(),
                (0xA26, _) => {
                    let at = u16::from_be_bytes([self.page.get(), self.index.get()]);
                    self.registers.get(&at).copied().unwrap_or(0)
                }
                _ => 0xFF,
            })
        }
        fn write(&self, port: u16, value: u8) -> Result<()> {
            self.writes.borrow_mut().push((port, value));
            match port {
                0x4E => self.selected.set(value),
                0xA24 => self.page.set(value),
                0xA25 => self.index.set(value),
                _ => {}
            }
            Ok(())
        }
    }

    fn fake(id: u16) -> Fake {
        Fake {
            id,
            page: Cell::new(PAGE_FREE),
            registers: HashMap::from([
                (0x180, 0x80),
                // CPU 45.5, system -3, a voltage in slot 2, the rest unused.
                (0x1A0, 0x20),
                (0x100, 45),
                (0x101, 0x80),
                (0x1A1, 0x01),
                (0x102, -3i8 as u8),
                (0x1A2, 0x61),
                (0x104, 99),
            ]),
            ..Default::default()
        }
    }

    #[test]
    fn reads_temperature_slots_only() {
        let chip = Chip::detect(fake(0xD592)).unwrap();
        assert_eq!(chip.base, 0xA20);
        assert_eq!(chip.temperatures().unwrap(), [(0, 45.5), (1, -3.0)]);
        assert_eq!(chip.io.page.get(), PAGE_FREE, "ports are freed again");
    }

    #[test]
    fn never_changes_chip_settings() {
        let chip = Chip::detect(fake(0xD592)).unwrap();
        chip.temperatures().unwrap();
        for (port, value) in chip.io.writes.borrow().iter() {
            // 0x4F and 0xA26 hold register contents.
            let selects_monitor = (*port, *value) == (0x4F, MONITOR_DEVICE);
            assert!(
                [0x2E, 0x4E, 0xA24, 0xA25].contains(port) || selects_monitor,
                "wrote {value:#x} to {port:#x}"
            );
        }
    }

    #[test]
    fn unknown_chips_are_closed_and_left_alone() {
        let io = fake(0xD428);
        assert_eq!(find_monitor(&io, 0x4E).unwrap(), None);
        assert_eq!(io.writes.borrow().last(), Some(&(0x4E, 0xAA)));
        assert!(io.writes.borrow().iter().all(|(port, _)| *port == 0x4E));
    }

    #[test]
    fn a_stopped_chip_is_not_started() {
        let mut io = fake(0xD592);
        io.registers.insert(0x180, 0);
        let chip = Chip::detect(io).unwrap();
        assert!(chip.temperatures().unwrap().is_empty());
    }
}
