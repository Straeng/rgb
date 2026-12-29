//! The hardware check made at startup.

use std::ffi::c_void;
use std::ptr::null_mut;

use rgb_core::{Host, log};

use crate::modules::Module;

const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 2;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

/// Reads the motherboard model the firmware reports. Empty if it cannot be read,
/// which no backend accepts as a verified board.
pub fn detect() -> Host {
    let host = Host {
        board_vendor: firmware_value("BaseBoardManufacturer"),
        board: firmware_value("BaseBoardProduct"),
    };
    log::line(format_args!("board: {} {}", host.board_vendor, host.board));
    host
}

fn firmware_value(name: &str) -> String {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\BIOS"), wide(name));
    let mut data = [0u16; 256];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: the strings are NUL-terminated and `size` is the length of `data`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return String::new();
    }
    let end = data.iter().position(|c| *c == 0).unwrap_or(data.len());
    String::from_utf16_lossy(&data[..end]).trim().to_string()
}

/// One line saying what was found.
pub fn summary(host: &Host, modules: &[Module]) -> String {
    let board = match host.board.as_str() {
        "" => "unknown board",
        name => name,
    };
    let supported: Vec<_> = modules
        .iter()
        .filter(|m| !m.devices.is_empty())
        .map(|m| m.name)
        .collect();
    if supported.is_empty() {
        format!("{board}: no supported lighting hardware")
    } else {
        format!("{board}: lighting supported ({})", supported.join(", "))
    }
}
