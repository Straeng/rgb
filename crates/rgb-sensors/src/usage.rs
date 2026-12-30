//! How busy the processor, graphics card and memory are.

use std::collections::HashMap;

use crate::d3dkmt::{self, VideoCard};
use crate::pdh::Counter;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
}

/// Values are `None` while they cannot be read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// Percent.
    pub cpu: Option<f32>,
    /// Average over all cores, including any boost.
    pub cpu_mhz: Option<f32>,
    /// Bytes a second received and sent, all adapters together.
    pub received: Option<f64>,
    pub sent: Option<f64>,
    /// Percent, for the busiest part of the card, as in Task Manager.
    pub gpu: Option<f32>,
    pub ram: Option<Memory>,
    pub vram: Option<Memory>,
}

/// MEMORYSTATUSEX
#[repr(C)]
#[derive(Default)]
struct MemoryStatus {
    size: u32,
    load: u32,
    total: u64,
    available: u64,
    other: [u64; 5],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
}

#[derive(Clone, Copy)]
struct Times {
    idle: u64,
    /// Includes the idle time.
    total: u64,
}

pub struct Meter {
    last: Option<Times>,
    /// The card with the most memory of its own.
    card: Option<VideoCard>,
    engines: Option<Counter>,
    video_memory: Option<Counter>,
    frequency: Option<Counter>,
    performance: Option<Counter>,
    received: Option<Counter>,
    sent: Option<Counter>,
}

impl Meter {
    pub fn open() -> Self {
        Meter {
            last: None,
            card: None,
            engines: Counter::open(r"\GPU Engine(*)\Utilization Percentage"),
            video_memory: Counter::open(r"\GPU Adapter Memory(*)\Dedicated Usage"),
            // The nominal speed, and how much of it is reached.
            frequency: Counter::open(r"\Processor Information(_Total)\Processor Frequency"),
            performance: Counter::open(r"\Processor Information(_Total)\% Processor Performance"),
            received: Counter::open(r"\Network Interface(*)\Bytes Received/sec"),
            sent: Counter::open(r"\Network Interface(*)\Bytes Sent/sec"),
        }
    }

    /// CPU and GPU usage are averages since the previous call.
    pub fn read(&mut self) -> Usage {
        let now = times();
        let cpu = self
            .last
            .zip(now)
            .and_then(|(last, now)| busy_percent(last, now));
        self.last = now;

        let engines = self.engines.as_mut().map(Counter::read).unwrap_or_default();
        let memory = self
            .video_memory
            .as_mut()
            .map(Counter::read)
            .unwrap_or_default();
        let card = self
            .card
            .take()
            .or_else(|| counted_card(d3dkmt::cards(), &memory));
        let (mut gpu, mut vram) = (None, None);
        if let Some(card) = &card {
            gpu = busiest_engine(&engines, &card.instance);
            vram = memory
                .iter()
                .find(|(name, _)| name.contains(&card.instance))
                .map(|(_, used)| Memory {
                    used: *used as u64,
                    total: card.memory,
                });
        }
        // A driver restart gives the card a new name, so look it up again.
        self.card = card.filter(|_| vram.is_some());

        let first = |counter: &mut Option<Counter>| Some(counter.as_mut()?.read().first()?.1);
        let (frequency, performance) = (first(&mut self.frequency), first(&mut self.performance));
        let cpu_mhz = frequency
            .zip(performance)
            .map(|(mhz, percent)| (mhz * percent / 100.0) as f32)
            .filter(|mhz| *mhz > 0.0);

        // Tunnels carry what a real adapter carries too.
        let total = |counter: &mut Option<Counter>| {
            let values = counter.as_mut()?.read();
            let real = values.iter().filter(|(name, _)| !name.contains("Tunnel"));
            (!values.is_empty()).then(|| real.map(|(_, v)| v).sum())
        };
        let (received, sent) = (total(&mut self.received), total(&mut self.sent));

        Usage {
            received,
            sent,
            cpu,
            cpu_mhz,
            gpu,
            ram: ram(),
            vram,
        }
    }
}

fn times() -> Option<Times> {
    let (mut idle, mut kernel, mut user) = (0, 0, 0);
    // SAFETY: FILETIME is two u32 halves of a little-endian u64.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    (ok != 0).then_some(Times {
        idle,
        total: kernel + user,
    })
}

fn busy_percent(last: Times, now: Times) -> Option<f32> {
    let total = now.total.checked_sub(last.total).filter(|t| *t > 0)?;
    let idle = now.idle.saturating_sub(last.idle).min(total);
    Some((total - idle) as f32 / total as f32 * 100.0)
}

fn ram() -> Option<Memory> {
    let mut status = MemoryStatus {
        size: size_of::<MemoryStatus>() as u32,
        ..Default::default()
    };
    // SAFETY: a correctly sized struct.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(Memory {
        used: status.total.saturating_sub(status.available),
        total: status.total,
    })
}

/// The first card Windows keeps memory counters for, which leaves out virtual
/// adapters.
fn counted_card(cards: Vec<VideoCard>, memory: &[(String, f64)]) -> Option<VideoCard> {
    cards
        .into_iter()
        .find(|card| memory.iter().any(|(name, _)| name.contains(&card.instance)))
}

/// Each process has its own share of each engine (3D, video, copy...). Adds up
/// the shares and returns the engine with the highest sum.
fn busiest_engine(values: &[(String, f64)], card: &str) -> Option<f32> {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, percent) in values {
        // pid_1234_luid_0x00000000_0x0000ABCD_phys_0_eng_3_engtype_3D
        if let Some((_, engine)) = name.split_once(card) {
            *engines.entry(engine).or_default() += percent;
        }
    }
    engines
        .into_values()
        .reduce(f64::max)
        .map(|p| p.clamp(0.0, 100.0) as f32)
}

const _: () = assert!(size_of::<MemoryStatus>() == 64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_is_the_share_that_is_not_idle() {
        let at = |idle, total| Times { idle, total };
        assert_eq!(busy_percent(at(100, 200), at(175, 300)), Some(25.0));
        assert_eq!(busy_percent(at(100, 200), at(100, 200)), None);
    }

    #[test]
    fn gpu_usage_is_the_busiest_engine_of_the_right_card() {
        let values = [
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 15.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_1_engtype_Copy", 30.0),
            ("pid_2_luid_0x0_0xB_phys_0_eng_0_engtype_3D", 90.0),
        ]
        .map(|(n, v)| (n.to_string(), v));
        assert_eq!(busiest_engine(&values, "luid_0x0_0xA_"), Some(35.0));
        assert_eq!(busiest_engine(&values, "luid_0x0_0xC_"), None);
    }

    #[test]
    fn a_card_without_counters_is_passed_over() {
        let card = |instance: &str, memory| VideoCard {
            instance: instance.into(),
            memory,
        };
        let cards = vec![card("luid_0xA_", 12), card("luid_0xB_", 12)];
        let counters = [("luid_0xB_phys_0".to_string(), 2.0)];
        assert_eq!(counted_card(cards, &counters).unwrap().instance, "luid_0xB_");
    }

    #[test]
    fn this_pc_reports_its_memory() {
        let ram = ram().unwrap();
        assert!(0 < ram.used && ram.used < ram.total);
    }
}
