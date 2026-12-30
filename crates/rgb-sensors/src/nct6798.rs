//! Motherboard sensors on a Nuvoton NCT6798D monitoring chip, as on the ASUS
//! PRIME Z690-A. Register facts come from LibreHardwareMonitor's source.
//!
//! Only registers that select what to read are written, with one exception: if
//! the firmware has locked the monitoring ports, that lock bit is cleared until
//! the next restart. Fan control and other settings are never touched.

use std::io::Result;

use crate::board::{BusLock, Io};
use crate::pawnio::Module;
use crate::{Fan, Reading, Source};

const MODULE: &[u8] = include_bytes!("../pawnio/LpcIO.bin");

const CHIP_ID: u16 = 0xD42B;
const REG_DEVICE: u8 = 0x07;
const REG_ID: u8 = 0x20;
const REG_OPTIONS: u8 = 0x28;
const IO_LOCK: u8 = 0x10;
const REG_ADDRESS: u8 = 0x60;
const MONITOR_DEVICE: u8 = 0x0B;

/// Offsets of the index and data ports.
const INDEX: u16 = 5;
const DATA: u16 = 6;
const BANK_SELECT: u8 = 0x4E;

/// Temperature, half degree and its bit, and which input is being shown.
const SLOTS: [(u16, u16, u8, u16); 7] = [
    (0x073, 0x074, 7, 0x100),
    (0x075, 0x076, 7, 0x200),
    (0x077, 0x078, 7, 0x300),
    (0x079, 0x07A, 7, 0x800),
    (0x07B, 0x07C, 7, 0x900),
    (0x07D, 0x07E, 7, 0xA00),
    (0x4A0, 0x49E, 6, 0xB00),
];

/// Registers that always show one input, in whole degrees. The firmware may set
/// every slot above to the same input, so the others are read from these.
const FIXED: [(u8, u16); 7] = [
    (1, 0x490),
    (2, 0x491),
    (3, 0x492),
    (4, 0x493),
    (5, 0x494),
    (6, 0x495),
    (10, 0x496),
];

/// High byte of each fan's tachometer count; the low byte follows it.
const FAN_COUNTS: [u16; 7] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA, 0x4CC];

/// `None` for a count no working fan gives. A stopped or absent fan reads as
/// the highest count.
fn rpm(high: u8, low: u8) -> Option<u32> {
    let count = u32::from(high) << 5 | u32::from(low & 0x1F);
    match count {
        0x1FFF.. => Some(0),
        0x15.. => Some(1_350_000 / count),
        _ => None,
    }
}

fn input_name(input: u8) -> Option<&'static str> {
    Some(match input {
        1 => "Board system",
        2 => "Board CPU",
        3 => "Board aux 1",
        4 => "Board aux 2",
        5 => "Board aux 3",
        6 => "Board aux 4",
        7 => "Board aux 5",
        10 => "Board T_Sensor",
        16 => "Board CPU (PECI)",
        28 => "Board CPU (calibrated)",
        _ => return None,
    })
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
        let [bank, low] = register.to_be_bytes();
        self.io.write(self.base + INDEX, BANK_SELECT)?;
        self.io.write(self.base + DATA, bank)?;
        self.io.write(self.base + INDEX, low)?;
        self.io.read(self.base + DATA)
    }

    /// Fan input number, from 1, and speed.
    fn fans(&self) -> Result<Vec<(usize, u32)>> {
        let mut found = Vec::new();
        for (n, register) in (1..).zip(FAN_COUNTS) {
            let count = rpm(self.register(register)?, self.register(register + 1)?);
            found.extend(count.map(|speed| (n, speed)));
        }
        Ok(found)
    }

    /// Input number and temperature. An input shown twice is listed once.
    fn temperatures(&self) -> Result<Vec<(u8, f32)>> {
        let mut found: Vec<(u8, f32)> = Vec::new();
        for (value, half, bit, input) in SLOTS {
            let input = self.register(input)? & 0x1F;
            if input_name(input).is_none() || found.iter().any(|(i, _)| *i == input) {
                continue;
            }
            let whole = self.register(value)? as i8;
            let half = (self.register(half)? >> bit) & 1;
            let celsius = f32::from(whole) + f32::from(half) * 0.5;
            if (-55.0..=125.0).contains(&celsius) {
                found.push((input, celsius));
            }
        }
        for (input, register) in FIXED {
            if found.iter().any(|(i, _)| *i == input) {
                continue;
            }
            let celsius = f32::from(self.register(register)? as i8);
            // Zero and below means nothing is connected.
            if celsius > 0.0 && celsius <= 125.0 {
                found.push((input, celsius));
            }
        }
        Ok(found)
    }
}

/// The id of the chip answering at this port. Nothing is changed.
fn chip_id(io: &impl Io, port: u16) -> Result<u16> {
    let byte = |register: u8| {
        io.write(port, register)?;
        io.read(port + 1)
    };
    io.write(port, 0x87)?;
    io.write(port, 0x87)?;
    let id = byte(REG_ID).and_then(|high| Ok(u16::from_be_bytes([high, byte(REG_ID + 1)?])));
    io.write(port, 0xAA)?;
    id
}

/// Ids of the Nuvoton and Winbond monitoring chips on the board. `None` without
/// admin rights or PawnIO.
pub fn chip_ids() -> Option<Vec<u16>> {
    let module = Module::load(MODULE).ok()?;
    let lock = BusLock::open()?;
    lock.hold(|| {
        [(0, 0x2E), (1, 0x4E)]
            .into_iter()
            .filter_map(|(slot, port)| {
                module.select_slot(slot).ok()?;
                chip_id(&module, port).ok()
            })
            // What an empty port reads as.
            .filter(|id| *id != 0 && *id != 0xFFFF)
            .collect()
    })
}

/// Address of the monitoring ports, if this is the chip.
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
        if word(REG_ID)? != CHIP_ID {
            return Ok(None);
        }
        io.find_ports()?;
        let options = byte(REG_OPTIONS)?;
        if options & IO_LOCK != 0 {
            io.write(port, REG_OPTIONS)?;
            io.write(port + 1, options & !IO_LOCK)?;
        }
        io.write(port, REG_DEVICE)?;
        io.write(port + 1, MONITOR_DEVICE)?;
        let base = word(REG_ADDRESS)? & !7;
        Ok((base >= 0x100 && base != 0xFFF8).then_some(base))
    })();
    // Always close the configuration again.
    io.write(port, 0xAA)?;
    found
}

pub struct Nct6798 {
    chip: Chip<Module>,
    lock: BusLock,
}

impl Nct6798 {
    /// `None` without admin rights, PawnIO or this chip.
    pub fn open() -> Option<Self> {
        let module = Module::load(MODULE).ok()?;
        let lock = BusLock::open()?;
        let chip = lock.hold(|| Chip::detect(module))??;
        Some(Nct6798 { chip, lock })
    }
}

impl Nct6798 {
    pub fn fans(&mut self) -> Vec<Fan> {
        let Some(Ok(found)) = self.lock.hold(|| self.chip.fans()) else {
            return Vec::new();
        };
        found
            .into_iter()
            .map(|(number, rpm)| Fan { number, rpm })
            .collect()
    }
}

impl Source for Nct6798 {
    fn read(&mut self, out: &mut Vec<Reading>) {
        let Some(Ok(found)) = self.lock.hold(|| self.chip.temperatures()) else {
            return;
        };
        out.extend(found.into_iter().filter_map(|(input, celsius)| {
            Some(Reading {
                id: format!("nct6798/{input}"),
                name: input_name(input)?.into(),
                celsius,
            })
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// A chip at port 0x2E with its monitor at 0x290 and the lock bit set.
    struct Fake {
        registers: HashMap<u16, u8>,
        config: Cell<u8>,
        index: Cell<u8>,
        bank: Cell<u8>,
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
            Ok(match (port, self.config.get(), self.index.get()) {
                (0x2F, 0x20, _) => 0xD4,
                (0x2F, 0x21, _) => 0x2B,
                (0x2F, 0x28, _) => 0x13,
                (0x2F, 0x60, _) => 0x02,
                (0x2F, 0x61, _) => 0x90,
                (0x296, _, low) => {
                    let at = u16::from_be_bytes([self.bank.get(), low]);
                    self.registers.get(&at).copied().unwrap_or(0)
                }
                _ => 0xFF,
            })
        }
        fn write(&self, port: u16, value: u8) -> Result<()> {
            self.writes.borrow_mut().push((port, value));
            match port {
                0x2E => self.config.set(value),
                0x295 => self.index.set(value),
                0x296 if self.index.get() == BANK_SELECT => self.bank.set(value),
                _ => {}
            }
            Ok(())
        }
    }

    fn fake() -> Fake {
        Fake {
            // System 31.5 and CPU 44; the system input is shown twice.
            registers: HashMap::from([
                (0x100, 1),
                (0x073, 31),
                (0x074, 0x80),
                (0x200, 2),
                (0x075, 44),
                (0x300, 1),
                (0x077, 90),
            ]),
            config: Cell::new(0),
            index: Cell::new(0),
            bank: Cell::new(0),
            writes: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn reads_each_input_once() {
        let chip = Chip::detect(fake()).unwrap();
        assert_eq!(chip.base, 0x290);
        assert_eq!(chip.temperatures().unwrap(), [(1, 31.5), (2, 44.0)]);
    }

    #[test]
    fn reads_fixed_registers_when_all_slots_show_one_input() {
        let mut io = fake();
        io.registers = HashMap::from([(0x490, 33), (0x491, 41), (0x492, 0xF0)]);
        for (value, _, _, input) in SLOTS {
            io.registers.insert(input, 28);
            io.registers.insert(value, 52);
        }
        let chip = Chip::detect(io).unwrap();
        let found = chip.temperatures().unwrap();
        assert_eq!(found, [(28, 52.0), (1, 33.0), (2, 41.0)]);
    }

    #[test]
    fn works_out_fan_speeds() {
        let mut io = fake();
        // 1350 counts is 1000 RPM; the highest count means not turning.
        io.registers = HashMap::from([(0x4B0, 42), (0x4B1, 6), (0x4B2, 0xFF), (0x4B3, 0x1F)]);
        let chip = Chip::detect(io).unwrap();
        assert_eq!(chip.fans().unwrap(), [(1, 1000), (2, 0)]);
    }

    #[test]
    fn writes_only_selectors_and_the_lock_bit() {
        let chip = Chip::detect(fake()).unwrap();
        chip.temperatures().unwrap();
        let mut index = 0;
        let mut config = 0;
        for (port, value) in chip.io.writes.borrow().iter().copied() {
            match port {
                0x2E => config = value,
                // Only the lock bit is cleared; the other bits are kept.
                0x2F if config == REG_OPTIONS => assert_eq!(value, 0x03),
                0x2F => assert_eq!((config, value), (REG_DEVICE, MONITOR_DEVICE)),
                0x295 => index = value,
                0x296 => assert_eq!(index, BANK_SELECT, "wrote a monitor register"),
                _ => panic!("wrote {value:#x} to {port:#x}"),
            }
        }
    }
}
