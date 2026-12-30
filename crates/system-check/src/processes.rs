//! Which programs use the processor and memory, through the process list Windows
//! keeps. Programs that run several processes are added together.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;

use crate::net::Capture;

#[repr(C)]
struct Entry {
    size: u32,
    usage: u32,
    id: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    size: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    other: [usize; 6],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut c_void;
    fn Process32FirstW(snapshot: *mut c_void, entry: *mut Entry) -> i32;
    fn Process32NextW(snapshot: *mut c_void, entry: *mut Entry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
    fn GetProcessTimes(
        process: *mut c_void,
        created: *mut u64,
        exited: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn GetProcessIoCounters(process: *mut c_void, counters: *mut [u64; 6]) -> i32;
    fn K32GetProcessMemoryInfo(p: *mut c_void, counters: *mut MemoryCounters, size: u32) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

const SNAPSHOT_PROCESSES: u32 = 2;
/// Enough for times and memory, and granted for most processes.
const QUERY_LIMITED: u32 = 0x1000;

struct Process {
    id: u32,
    name: String,
    /// Time on the processor so far, in units of 100 ns.
    time: u64,
    memory: u64,
    /// Bytes read and written so far.
    io: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub name: String,
    pub processes: usize,
    /// Share of the whole processor since the previous look.
    pub cpu: f32,
    pub memory: u64,
    /// Bytes a second read and written, on disk and other devices.
    pub disk: f64,
    /// Bytes a second sent and received; `None` without admin rights.
    pub network: Option<f64>,
}

/// Processes that may not be opened, mostly system ones without admin rights,
/// are left out.
fn list() -> Vec<Process> {
    let mut found = Vec::new();
    // SAFETY: takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_PROCESSES, 0) };
    if snapshot as isize == -1 {
        return found;
    }
    // SAFETY: all zero is valid for this struct of numbers.
    let mut entry: Entry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<Entry>() as u32;
    // SAFETY: an open snapshot and a correctly sized entry.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        // SAFETY: takes no pointers.
        let process = unsafe { OpenProcess(QUERY_LIMITED, 0, entry.id) };
        if !process.is_null() {
            let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
            let mut memory = MemoryCounters::default();
            let size = size_of::<MemoryCounters>() as u32;
            // Read, write and other operations, then their bytes.
            let mut io = [0; 6];
            // SAFETY: an open handle and writable values of the right sizes.
            let ok = unsafe {
                GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0
                    && K32GetProcessMemoryInfo(process, &mut memory, size) != 0
                    && GetProcessIoCounters(process, &mut io) != 0
            };
            // SAFETY: opened above and closed once.
            unsafe { CloseHandle(process) };
            if ok {
                let end = entry.name.iter().position(|c| *c == 0).unwrap_or(260);
                found.push(Process {
                    id: entry.id,
                    name: String::from_utf16_lossy(&entry.name[..end]),
                    time: kernel + user,
                    memory: memory.working_set as u64,
                    io: io[3] + io[4],
                });
            }
        }
        // SAFETY: as for the first.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: opened above and closed once.
    unsafe { CloseHandle(snapshot) };
    found
}

/// `elapsed` is how long there was between the two times, in units of 100 ns and
/// for all processors together.
fn programs(
    now: &[Process],
    before: &HashMap<u32, (u64, u64)>,
    (elapsed, seconds): (f64, f64),
    network: Option<&HashMap<u32, u64>>,
) -> Vec<Program> {
    let mut by_name: HashMap<&str, Program> = HashMap::new();
    for process in now {
        let program = by_name.entry(&process.name).or_insert_with(|| Program {
            name: process.name.clone(),
            processes: 0,
            cpu: 0.0,
            memory: 0,
            disk: 0.0,
            network: network.map(|_| 0.0),
        });
        program.processes += 1;
        program.memory += process.memory;
        if let Some((time, io)) = before.get(&process.id)
            && elapsed > 0.0
        {
            program.cpu += (process.time.saturating_sub(*time) as f64 / elapsed * 100.0) as f32;
            program.disk += process.io.saturating_sub(*io) as f64 / seconds;
        }
        if let (Some(total), Some(bytes), true) = (
            &mut program.network,
            network.and_then(|n| n.get(&process.id)),
            seconds > 0.0,
        ) {
            *total += *bytes as f64 / seconds;
        }
    }
    let mut all: Vec<_> = by_name.into_values().collect();
    all.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory)));
    all
}

#[derive(Default)]
pub struct Watcher {
    before: HashMap<u32, (u64, u64)>,
    at: Option<Instant>,
    network: Option<Capture>,
}

impl Watcher {
    pub fn open() -> Self {
        Watcher {
            network: Capture::start(),
            ..Self::default()
        }
    }

    /// Busiest on the processor first.
    pub fn read(&mut self) -> Vec<Program> {
        let now = list();
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
        let seconds = self.at.map_or(0.0, |at| at.elapsed().as_secs_f64());
        let elapsed = seconds * 1e7 * processors as f64;
        let network = self.network.as_ref().map(Capture::take);
        let found = programs(&now, &self.before, (elapsed, seconds), network.as_ref());
        self.before = now.iter().map(|p| (p.id, (p.time, p.io))).collect();
        self.at = Some(Instant::now());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_the_processes_of_a_program() {
        let process = |id, name: &str, time| Process {
            id,
            name: name.into(),
            time,
            memory: 10,
            io: 2000,
        };
        let before = HashMap::from([(1, (0, 0)), (2, (100, 2000)), (3, (0, 1000))]);
        let now = [
            process(1, "a", 100),
            process(2, "a", 200),
            process(3, "b", 500),
            process(4, "new", 900),
        ];
        let network = HashMap::from([(1, 300), (2, 100)]);
        let found = programs(&now, &before, (1000.0, 2.0), Some(&network));
        let traffic: Vec<_> = found.iter().map(|p| (p.disk, p.network)).collect();
        assert_eq!(
            traffic,
            [(500.0, Some(0.0)), (1000.0, Some(200.0)), (0.0, Some(0.0))]
        );
        let rows: Vec<_> = found
            .iter()
            .map(|p| (p.name.as_str(), p.processes, p.cpu, p.memory))
            .collect();
        assert_eq!(
            rows,
            [("b", 1, 50.0, 10), ("a", 2, 20.0, 20), ("new", 1, 0.0, 10)]
        );
    }

    #[test]
    fn finds_this_program() {
        let id = std::process::id();
        assert!(list().iter().any(|p| p.id == id && p.memory > 0));
    }
}
