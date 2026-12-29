//! Minimal Windows HID access: find devices and exchange reports.
//!
//! Uses only `kernel32` and `setupapi`, whose import libraries ship with the
//! Rust GNU toolchain, so no separate C++ build tools are needed.
#![cfg(windows)]

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Error, Result};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::time::Duration;

mod reports;

type Handle = *mut c_void;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// GUID_DEVINTERFACE_HID
const HID_GUID: Guid = Guid(
    0x4D1E55B2,
    0xF16F,
    0x11CF,
    [0x88, 0xCB, 0x00, 0x11, 0x11, 0x00, 0x00, 0x30],
);

#[repr(C)]
struct InterfaceData {
    size: u32,
    class: Guid,
    flags: u32,
    reserved: usize,
}

const DIGCF_PRESENT: u32 = 0x02;
const DIGCF_DEVICEINTERFACE: u32 = 0x10;
const ERROR_NO_MORE_ITEMS: i32 = 259;
const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;
const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
const FILE_SHARE_READ_WRITE: u32 = 0x3;
/// Offset of the path inside SP_DEVICE_INTERFACE_DETAIL_DATA_W.
const DETAIL_PATH_OFFSET: usize = 4;
/// The `cbSize` Windows expects for that struct.
const DETAIL_SIZE: u32 = if cfg!(target_pointer_width = "64") {
    8
} else {
    6
};

#[link(name = "setupapi")]
unsafe extern "system" {
    fn SetupDiGetClassDevsW(class: *const Guid, en: *const u16, hwnd: Handle, flags: u32)
    -> Handle;
    fn SetupDiEnumDeviceInterfaces(
        set: Handle,
        info: *const c_void,
        class: *const Guid,
        index: u32,
        data: *mut InterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        set: Handle,
        data: *const InterfaceData,
        detail: *mut c_void,
        size: u32,
        required: *mut u32,
        info: *mut c_void,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(set: Handle) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        device: Handle,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

struct InfoSet(Handle);

impl Drop for InfoSet {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetupDiGetClassDevsW and is freed once.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Returns the paths of all connected HID interfaces with this vendor and
/// product ID.
pub fn find(vid: u16, pid: u16) -> Result<Vec<String>> {
    let wanted = format!("vid_{vid:04x}&pid_{pid:04x}");
    let mut paths = all_paths()?;
    paths.retain(|p| p.to_ascii_lowercase().contains(&wanted));
    Ok(paths)
}

fn all_paths() -> Result<Vec<String>> {
    // SAFETY: valid GUID pointer; the other pointers may be null.
    let raw = unsafe {
        SetupDiGetClassDevsW(
            &HID_GUID,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if raw as isize == -1 {
        return Err(Error::last_os_error());
    }
    let set = InfoSet(raw);
    let mut paths = Vec::new();
    for index in 0.. {
        let mut data = InterfaceData {
            size: size_of::<InterfaceData>() as u32,
            class: Guid(0, 0, 0, [0; 8]),
            flags: 0,
            reserved: 0,
        };
        // SAFETY: `data` is a correctly sized, writable struct.
        if unsafe { SetupDiEnumDeviceInterfaces(set.0, null(), &HID_GUID, index, &mut data) } == 0 {
            let err = Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_ITEMS) {
                break;
            }
            return Err(err);
        }

        let mut needed = 0u32;
        // SAFETY: a null buffer of size 0 asks for the required size.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(set.0, &data, null_mut(), 0, &mut needed, null_mut())
        };
        if (needed as usize) <= DETAIL_PATH_OFFSET {
            return Err(Error::last_os_error());
        }
        // u32 elements give the buffer the alignment the struct needs.
        let mut detail = vec![0u32; (needed as usize).div_ceil(4)];
        detail[0] = DETAIL_SIZE;
        // SAFETY: `detail` holds at least `needed` bytes.
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                set.0,
                &data,
                detail.as_mut_ptr().cast(),
                needed,
                null_mut(),
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        let wide: Vec<u16> = detail[DETAIL_PATH_OFFSET / 4..]
            .iter()
            .flat_map(|w| [*w as u16, (*w >> 16) as u16])
            .take_while(|c| *c != 0)
            .collect();
        paths.push(String::from_utf16_lossy(&wide));
    }
    Ok(paths)
}

pub struct HidDevice(File);

impl HidDevice {
    pub fn open(path: &str) -> Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ_WRITE)
            .open(path)
            .map(HidDevice)
    }

    /// Reads a feature report. `buf[0]` selects the report ID, and `buf` must
    /// be as long as the device's longest feature report.
    pub fn get_feature(&self, buf: &mut [u8]) -> Result<()> {
        let len = buf.len() as u32;
        self.ioctl(IOCTL_HID_GET_FEATURE, null(), 0, buf.as_mut_ptr(), len)
    }

    /// Sends a feature report. `buf[0]` is the report ID, and `buf` must be as
    /// long as the device's longest feature report (pad with zeros).
    pub fn set_feature(&self, buf: &[u8]) -> Result<()> {
        let len = buf.len() as u32;
        self.ioctl(IOCTL_HID_SET_FEATURE, buf.as_ptr(), len, null_mut(), 0)
    }

    fn ioctl(
        &self,
        code: u32,
        input: *const u8,
        input_len: u32,
        output: *mut u8,
        output_len: u32,
    ) -> Result<()> {
        let mut returned = 0;
        // SAFETY: callers pass pointers and lengths from live slices, and the
        // handle is synchronous, so the call is finished when it returns.
        let ok = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle().cast(),
                code,
                input.cast(),
                input_len,
                output.cast(),
                output_len,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl HidDevice {
    /// Opens a device for [`HidDevice::write_report`] and
    /// [`HidDevice::read_report`], whose reads can time out. Such a handle
    /// cannot be used for feature reports.
    pub fn open_reports(path: &str) -> Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ_WRITE)
            .custom_flags(reports::FILE_FLAG_OVERLAPPED)
            .open(path)
            .map(HidDevice)
    }

    /// Sends an output report. `buf[0]` is the report ID, and `buf` must be as
    /// long as the device's output report.
    pub fn write_report(&self, buf: &[u8], timeout: Duration) -> Result<()> {
        reports::write(&self.0, buf, timeout)
    }

    /// Waits for the next input report; `None` if none came in time.
    pub fn read_report(&self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>> {
        reports::read(&self.0, buf, timeout)
    }
}
