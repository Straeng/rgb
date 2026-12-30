//! Intel CPU package and core temperatures.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use crate::pawnio::Module;
use crate::{Reading, Source};

const MODULE: &[u8] = include_bytes!("../pawnio/IntelMSR.bin");

const CORE_STATUS: u64 = 0x19C;
const TEMPERATURE_TARGET: u64 = 0x1A2;
const PACKAGE_STATUS: u64 = 0x1B1;

const RELATION_PROCESSOR_CORE: u32 = 0;

/// GROUP_AFFINITY: a set of logical processors.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Affinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut c_void;
    fn SetThreadGroupAffinity(
        thread: *mut c_void,
        new: *const Affinity,
        previous: *mut Affinity,
    ) -> i32;
    fn GetLogicalProcessorInformationEx(kind: u32, buffer: *mut c_void, len: *mut u32) -> i32;
}

/// Whether the processor is being slowed down, and whether it has been earlier
/// since it started.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Throttle {
    pub heat: bool,
    pub heat_earlier: bool,
    pub power: bool,
    pub power_earlier: bool,
}

/// Decodes IA32_PACKAGE_THERM_STATUS.
fn throttle(status: u64) -> Throttle {
    let bit = |n: u32| status & (1 << n) != 0;
    Throttle {
        // Its own thermal control, or another part of the board asking.
        heat: bit(0) || bit(2),
        heat_earlier: bit(1) || bit(3),
        power: bit(10),
        power_earlier: bit(11),
    }
}

struct Core {
    id: String,
    name: String,
    affinity: Affinity,
    /// The temperature at which the CPU slows itself down.
    limit: f32,
}

pub struct Cpu {
    module: Module,
    cores: Vec<Core>,
}

impl Cpu {
    /// `None` without admin rights, PawnIO or an Intel CPU.
    pub fn open() -> Option<Self> {
        let module = Module::load(MODULE).ok()?;
        let mut cores = name_cores(&processor_info());
        cores.retain_mut(|core| {
            let target = on(core.affinity, || read(&module, TEMPERATURE_TARGET)).flatten();
            core.limit = target.map_or(0.0, limit);
            core.limit > 0.0
        });
        (!cores.is_empty()).then_some(Cpu { module, cores })
    }

    pub fn throttle(&self) -> Option<Throttle> {
        let first = self.cores.first()?;
        on(first.affinity, || read(&self.module, PACKAGE_STATUS))
            .flatten()
            .map(throttle)
    }
}

impl Source for Cpu {
    fn read(&mut self, out: &mut Vec<Reading>) {
        // Any core can report the whole package.
        let first = &self.cores[0];
        let package = on(first.affinity, || read(&self.module, PACKAGE_STATUS)).flatten();
        if let Some(celsius) = package.and_then(|s| celsius(s, first.limit)) {
            out.push(Reading {
                id: "cpu/package".into(),
                name: "CPU package".into(),
                celsius,
            });
        }
        for core in &self.cores {
            let status = on(core.affinity, || read(&self.module, CORE_STATUS)).flatten();
            if let Some(celsius) = status.and_then(|s| celsius(s, core.limit)) {
                out.push(Reading {
                    id: core.id.clone(),
                    name: core.name.clone(),
                    celsius,
                });
            }
        }
    }
}

fn read(module: &Module, register: u64) -> Option<u64> {
    module.get("ioctl_read_msr", &[register]).ok()
}

fn limit(target: u64) -> f32 {
    ((target >> 16) & 0xFF) as f32
}

/// The CPU reports how far it is below the limit.
fn celsius(status: u64, limit: f32) -> Option<f32> {
    let valid = status & (1 << 31) != 0;
    valid.then_some(limit - ((status >> 16) & 0x7F) as f32)
}

/// Runs `f` on the given processors, since each core only sees itself.
fn on<T>(affinity: Affinity, f: impl FnOnce() -> T) -> Option<T> {
    let mut previous = Affinity::default();
    // SAFETY: valid pointers to initialised structs.
    if unsafe { SetThreadGroupAffinity(GetCurrentThread(), &affinity, &mut previous) } == 0 {
        return None;
    }
    let result = f();
    // SAFETY: as above.
    unsafe { SetThreadGroupAffinity(GetCurrentThread(), &previous, null_mut()) };
    Some(result)
}

fn processor_info() -> Vec<u8> {
    let mut len = 0;
    // SAFETY: an empty buffer asks for the size.
    unsafe {
        GetLogicalProcessorInformationEx(RELATION_PROCESSOR_CORE, null::<u8>() as _, &mut len)
    };
    let mut data = vec![0u8; len as usize];
    // SAFETY: the buffer is `len` bytes long.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RELATION_PROCESSOR_CORE,
            data.as_mut_ptr().cast(),
            &mut len,
        )
    };
    data.truncate(if ok == 0 { 0 } else { len as usize });
    data
}

/// Reads efficiency class and processors from each
/// SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX record.
fn parse_cores(mut data: &[u8]) -> Vec<(u8, Affinity)> {
    let mut cores = Vec::new();
    while data.len() >= 48 {
        let size = u32::from_ne_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let Some(rest) = data.get(size.max(1)..) else {
            break;
        };
        let mut mask = [0; size_of::<usize>()];
        mask.copy_from_slice(&data[32..32 + size_of::<usize>()]);
        let at = 32 + size_of::<usize>();
        let affinity = Affinity {
            mask: usize::from_ne_bytes(mask),
            group: u16::from_ne_bytes([data[at], data[at + 1]]),
            reserved: [0; 3],
        };
        cores.push((data[9], affinity));
        data = rest;
    }
    cores
}

fn name_cores(data: &[u8]) -> Vec<Core> {
    let cores = parse_cores(data);
    let fastest = cores.iter().map(|(class, _)| *class).max().unwrap_or(0);
    let hybrid = cores.iter().any(|(class, _)| *class != fastest);
    let (mut fast, mut slow) = (0, 0);
    cores
        .into_iter()
        .map(|(class, affinity)| {
            let (kind, n) = if class == fastest {
                fast += 1;
                (if hybrid { "P-core" } else { "core" }, fast)
            } else {
                slow += 1;
                ("E-core", slow)
            };
            Core {
                id: format!("cpu/{}{n}", kind.to_lowercase()),
                name: format!("CPU {kind} {n}"),
                affinity,
                limit: 0.0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_temperatures() {
        assert_eq!(limit(0x0064_0000), 100.0);
        // Valid, 58 below the limit.
        assert_eq!(celsius(0x883A_0000, 100.0), Some(42.0));
        assert_eq!(celsius(0x083A_0000, 100.0), None);
    }

    #[test]
    fn decodes_throttling() {
        assert_eq!(throttle(0x883A_0000), Throttle::default());
        let slowed = throttle(0b1100_0000_0010);
        assert!(slowed.heat_earlier && slowed.power && slowed.power_earlier);
        assert!(!slowed.heat);
    }

    fn record(class: u8, mask: u64) -> Vec<u8> {
        let mut r = vec![0u8; 48];
        r[4] = 48;
        r[9] = class;
        r[32..40].copy_from_slice(&mask.to_ne_bytes());
        r
    }

    #[test]
    fn names_performance_and_efficiency_cores() {
        let data = [record(1, 0b11), record(1, 0b1100), record(0, 0b1_0000)].concat();
        let cores = name_cores(&data);
        let names: Vec<_> = cores.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["CPU P-core 1", "CPU P-core 2", "CPU E-core 1"]);
        assert_eq!(cores[1].affinity.mask, 0b1100);
        assert_eq!(name_cores(&record(0, 1))[0].name, "CPU core 1");
        assert!(name_cores(&data[..20]).is_empty());
    }

    #[test]
    fn this_pc_has_cores_and_affinity_can_be_set() {
        let cores = name_cores(&processor_info());
        assert!(!cores.is_empty());
        assert!(cores.iter().all(|c| on(c.affinity, || ()).is_some()));
    }
}
