//! How much each process sends and receives, from the network events Windows
//! can trace. Needs admin rights. TCP and UDP are both counted.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

/// Bytes by process id since they were last taken.
type Counts = Arc<Mutex<HashMap<u32, u64>>>;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid(u32, u16, u16, [u8; 8]);

/// Microsoft-Windows-Kernel-Network.
const PROVIDER: Guid = Guid(
    0x7DD4_2A49,
    0x5329,
    0x4832,
    [0x8D, 0xFD, 0x43, 0xD9, 0x79, 0x15, 0x3A, 0x88],
);
/// Send and receive, for TCP and UDP over IPv4 and IPv6.
const TRANSFERS: [u16; 8] = [10, 11, 26, 27, 42, 43, 58, 59];
const SESSION: &str = "system-check-network";

/// EVENT_TRACE_PROPERTIES, followed by room for the session's name.
#[repr(C)]
struct Properties {
    size: u32,
    provider_id: u32,
    context: u64,
    time_stamp: u64,
    guid: [u64; 2],
    client_context: u32,
    flags: u32,
    buffer_size: u32,
    minimum_buffers: u32,
    maximum_buffers: u32,
    maximum_file_size: u32,
    log_file_mode: u32,
    other: [u32; 9],
    logger_thread: u64,
    log_file_name_offset: u32,
    logger_name_offset: u32,
    name: [u16; 64],
}

/// EVENT_TRACE_LOGFILEW; only the fields that are set are named.
#[repr(C)]
struct LogFile {
    log_file_name: *const u16,
    logger_name: *const u16,
    current_time: i64,
    buffers_read: u32,
    mode: u32,
    current_event: [u64; 11],
    header: [u64; 35],
    buffer_callback: usize,
    sizes: [u32; 4],
    event_callback: unsafe extern "system" fn(*const Record),
    is_kernel_trace: u64,
    context: *const c_void,
}

/// EVENT_RECORD
#[repr(C)]
struct Record {
    size: u16,
    header_type: u16,
    flags: u16,
    property: u16,
    thread: u32,
    process: u32,
    time_stamp: i64,
    provider: [u64; 2],
    id: u16,
    descriptor: [u8; 14],
    processor_time: u64,
    activity: [u64; 2],
    buffer_context: u32,
    extended_count: u16,
    data_len: u16,
    extended: *const c_void,
    data: *const u8,
    context: *const c_void,
}

const _: () = assert!(size_of::<Properties>() == 248);
const _: () = assert!(size_of::<LogFile>() == 448);
const _: () = assert!(size_of::<Record>() == 112);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartTraceW(handle: *mut u64, name: *const u16, properties: *mut Properties) -> u32;
    fn ControlTraceW(handle: u64, name: *const u16, p: *mut Properties, code: u32) -> u32;
    fn EnableTraceEx2(
        handle: u64,
        provider: *const Guid,
        control: u32,
        level: u8,
        any: u64,
        all: u64,
        timeout: u32,
        parameters: *const c_void,
    ) -> u32;
    fn OpenTraceW(log_file: *mut LogFile) -> u64;
    fn ProcessTrace(handles: *const u64, count: u32, start: *const u64, end: *const u64) -> u32;
    fn CloseTrace(handle: u64) -> u32;
}

const TRACED_GUID: u32 = 0x0002_0000;
const REAL_TIME: u32 = 0x100;
const EVENT_RECORDS: u32 = 0x1000_0000;
const STOP: u32 = 1;
const ENABLE: u32 = 1;
const INFORMATION: u8 = 4;

fn properties() -> Properties {
    // SAFETY: all zero is valid for this struct of numbers.
    let mut p: Properties = unsafe { std::mem::zeroed() };
    p.size = size_of::<Properties>() as u32;
    p.flags = TRACED_GUID;
    p.log_file_mode = REAL_TIME;
    p.logger_name_offset = std::mem::offset_of!(Properties, name) as u32;
    p
}

fn name() -> Vec<u16> {
    SESSION.encode_utf16().chain([0]).collect()
}

fn stop() {
    let mut p = properties();
    // SAFETY: a NUL-terminated name and full-size properties.
    unsafe { ControlTraceW(0, name().as_ptr(), &mut p, STOP) };
}

/// The process and byte count at the start of each transfer event.
fn transfer(id: u16, data: &[u8]) -> Option<(u32, u32)> {
    if !TRANSFERS.contains(&id) {
        return None;
    }
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    Some((number(0)?, number(4)?))
}

unsafe extern "system" fn on_event(record: *const Record) {
    // SAFETY: Windows passes a valid record whose context is the one given to
    // OpenTraceW, which stays alive while the trace is processed.
    unsafe {
        let record = &*record;
        if record.data.is_null() {
            return;
        }
        let data = std::slice::from_raw_parts(record.data, usize::from(record.data_len));
        if let Some((process, bytes)) = transfer(record.id, data) {
            let counts = &*record.context.cast::<Mutex<HashMap<u32, u64>>>();
            if let Ok(mut counts) = counts.lock() {
                *counts.entry(process).or_default() += u64::from(bytes);
            }
        }
    }
}

/// Traces until dropped.
pub struct Capture {
    counts: Counts,
}

impl Capture {
    /// `None` without admin rights.
    pub fn start() -> Option<Self> {
        // A run that was closed abruptly leaves its session behind.
        stop();
        let (mut session, mut p, name) = (0, properties(), name());
        // SAFETY: full-size properties with room for the name.
        if unsafe { StartTraceW(&mut session, name.as_ptr(), &mut p) } != 0 {
            return None;
        }
        let counts = Counts::default();
        let capture = Capture {
            counts: counts.clone(),
        };
        // SAFETY: an open session and a valid provider id.
        let enabled = unsafe {
            EnableTraceEx2(session, &PROVIDER, ENABLE, INFORMATION, 0, 0, 0, std::ptr::null())
        };
        if enabled != 0 {
            return None;
        }
        std::thread::spawn(move || {
            // SAFETY: all zero is valid apart from the callback, set below.
            let mut log = LogFile {
                log_file_name: std::ptr::null(),
                logger_name: name.as_ptr(),
                current_time: 0,
                buffers_read: 0,
                mode: REAL_TIME | EVENT_RECORDS,
                current_event: [0; 11],
                header: [0; 35],
                buffer_callback: 0,
                sizes: [0; 4],
                event_callback: on_event,
                is_kernel_trace: 0,
                context: Arc::as_ptr(&counts).cast(),
            };
            // SAFETY: the name and the counts live as long as this thread.
            let trace = unsafe { OpenTraceW(&mut log) };
            if trace != u64::MAX {
                // SAFETY: one open trace; returns when the session is stopped.
                unsafe {
                    ProcessTrace(&trace, 1, std::ptr::null(), std::ptr::null());
                    CloseTrace(trace);
                }
            }
        });
        Some(capture)
    }

    pub fn take(&self) -> HashMap<u32, u64> {
        self.counts
            .lock()
            .map(|mut counts| std::mem::take(&mut *counts))
            .unwrap_or_default()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_transfer_events_only() {
        let data = [42, 0, 0, 0, 0xDC, 5, 0, 0, 9, 9];
        assert_eq!(transfer(11, &data), Some((42, 1500)));
        assert_eq!(transfer(12, &data), None);
        assert_eq!(transfer(11, &data[..6]), None);
    }
}
