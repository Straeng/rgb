//! Sends control requests to a driver.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Error, Result};
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        device: *mut c_void,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

/// Returns how many bytes of `output` were filled.
pub fn ioctl(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> Result<usize> {
    let mut returned = 0;
    // SAFETY: both buffers outlive this synchronous call and the lengths match.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle().cast(),
            code,
            input.as_ptr().cast(),
            input.len() as u32,
            output.as_mut_ptr().cast(),
            output.len() as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(returned as usize)
    }
}
