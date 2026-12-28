//! Thermal zones defined by the firmware, through Windows performance counters.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use crate::library::{Library, wide};
use crate::{Reading, Source, wide_text};

const PDH_OK: u32 = 0;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const PDH_FMT_DOUBLE: u32 = 0x200;

#[repr(C)]
#[derive(Clone, Copy)]
struct Item {
    name: *const u16,
    status: u32,
    value: f64,
}

type Open = unsafe extern "system" fn(*const u16, usize, *mut *mut c_void) -> u32;
type Add = unsafe extern "system" fn(*mut c_void, *const u16, usize, *mut *mut c_void) -> u32;
type Collect = unsafe extern "system" fn(*mut c_void) -> u32;
type Values = unsafe extern "system" fn(*mut c_void, u32, *mut u32, *mut u32, *mut c_void) -> u32;

pub struct ThermalZones {
    query: *mut c_void,
    counter: *mut c_void,
    collect: Collect,
    values: Values,
    close: Collect,
}

impl ThermalZones {
    pub fn open() -> Option<Self> {
        let lib = Library::open("pdh.dll")?;
        // SAFETY: the types match pdh.h.
        let (open, add, collect, values, close) = unsafe {
            (
                lib.get::<Open>(c"PdhOpenQueryW")?,
                lib.get::<Add>(c"PdhAddEnglishCounterW")?,
                lib.get::<Collect>(c"PdhCollectQueryData")?,
                lib.get::<Values>(c"PdhGetFormattedCounterArrayW")?,
                lib.get::<Collect>(c"PdhCloseQuery")?,
            )
        };
        let mut query = null_mut();
        // SAFETY: null selects live data.
        if unsafe { open(null(), 0, &mut query) } != PDH_OK {
            return None;
        }
        let mut zones = ThermalZones {
            query,
            counter: null_mut(),
            collect,
            values,
            close,
        };
        let path = wide(r"\Thermal Zone Information(*)\High Precision Temperature");
        // SAFETY: open query and NUL-terminated path.
        let ok = unsafe { add(query, path.as_ptr(), 0, &mut zones.counter) } == PDH_OK;
        ok.then_some(zones)
    }
}

impl Drop for ThermalZones {
    fn drop(&mut self) {
        // SAFETY: opened in `open` and closed once.
        unsafe { (self.close)(self.query) };
    }
}

impl Source for ThermalZones {
    fn read(&mut self, out: &mut Vec<Reading>) {
        let (mut bytes, mut count) = (0u32, 0u32);
        // SAFETY: a zero size asks how much room is needed.
        let sized = unsafe {
            (self.collect)(self.query) == PDH_OK
                && (self.values)(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    null_mut(),
                ) == PDH_MORE_DATA
        };
        if !sized {
            return;
        }
        // u64 elements give the buffer the alignment `Item` needs.
        let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
        // SAFETY: the buffer is at least `bytes` long.
        let status = unsafe {
            (self.values)(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                buf.as_mut_ptr().cast(),
            )
        };
        if status != PDH_OK {
            return;
        }
        // SAFETY: on success the buffer starts with `count` items.
        let items =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<Item>(), count as usize) };
        for item in items.iter().filter(|i| i.status <= 1) {
            let mut units = Vec::new();
            // SAFETY: names are NUL-terminated strings inside `buf`.
            unsafe {
                let mut at = item.name;
                while *at != 0 {
                    units.push(*at);
                    at = at.add(1);
                }
            }
            let zone = wide_text(&units);
            out.push(Reading {
                name: format!("ACPI zone {}", zone.rsplit('.').next().unwrap_or(&zone)),
                id: format!("acpi/{zone}"),
                // Reported in tenths of a kelvin.
                celsius: (item.value / 10.0 - 273.15) as f32,
            });
        }
    }
}
