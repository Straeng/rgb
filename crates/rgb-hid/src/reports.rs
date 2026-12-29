//! Input and output reports, using overlapped I/O so a silent device cannot
//! block the program.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::time::Duration;

use crate::Handle;

pub const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ERROR_IO_PENDING: i32 = 997;
const ERROR_OPERATION_ABORTED: i32 = 995;
const WAIT_OBJECT_0: u32 = 0;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(security: *const c_void, manual: i32, set: i32, name: *const u16) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn ReadFile(f: Handle, buf: *mut u8, len: u32, n: *mut u32, o: *mut Overlapped) -> i32;
    fn WriteFile(f: Handle, buf: *const u8, len: u32, n: *mut u32, o: *mut Overlapped) -> i32;
    fn CancelIoEx(f: Handle, o: *mut Overlapped) -> i32;
    fn GetOverlappedResult(f: Handle, o: *mut Overlapped, n: *mut u32, wait: i32) -> i32;
}

pub fn read(file: &File, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>> {
    let handle: Handle = file.as_raw_handle().cast();
    let (ptr, len) = (buf.as_mut_ptr(), buf.len() as u32);
    // SAFETY: `buf` outlives `run`, which returns only once the read is over.
    run(handle, timeout, |o| unsafe {
        ReadFile(handle, ptr, len, null_mut(), o)
    })
}

pub fn write(file: &File, buf: &[u8], timeout: Duration) -> Result<()> {
    let handle: Handle = file.as_raw_handle().cast();
    let (ptr, len) = (buf.as_ptr(), buf.len() as u32);
    // SAFETY: as in `read`.
    let sent = run(handle, timeout, |o| unsafe {
        WriteFile(handle, ptr, len, null_mut(), o)
    })?;
    match sent {
        Some(_) => Ok(()),
        None => Err(Error::from(ErrorKind::TimedOut)),
    }
}

/// Starts one operation and waits for it, cancelling it after `timeout`.
fn run(
    handle: Handle,
    timeout: Duration,
    start: impl FnOnce(*mut Overlapped) -> i32,
) -> Result<Option<usize>> {
    // SAFETY: an unnamed event needs no pointers.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(Error::last_os_error());
    }
    let mut state = Overlapped {
        internal: 0,
        internal_high: 0,
        offset: 0,
        offset_high: 0,
        event,
    };
    let result = if start(&mut state) == 0
        && Error::last_os_error().raw_os_error() != Some(ERROR_IO_PENDING)
    {
        Err(Error::last_os_error())
    } else {
        let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        let mut count = 0;
        // SAFETY: `state` stays alive until GetOverlappedResult, which waits,
        // has reported the operation as finished or cancelled.
        let ok = unsafe {
            if WaitForSingleObject(event, ms) != WAIT_OBJECT_0 {
                CancelIoEx(handle, &mut state);
            }
            GetOverlappedResult(handle, &mut state, &mut count, 1)
        };
        if ok != 0 {
            Ok(Some(count as usize))
        } else {
            let error = Error::last_os_error();
            match error.raw_os_error() {
                Some(ERROR_OPERATION_ABORTED) => Ok(None),
                _ => Err(error),
            }
        }
    };
    // SAFETY: created above and no longer in use.
    unsafe { CloseHandle(event) };
    result
}
