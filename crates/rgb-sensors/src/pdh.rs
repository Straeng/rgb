//! Windows performance counters.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

use crate::library::{Library, wide};
use crate::wide_text;

const PDH_OK: u32 = 0;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const PDH_FMT_DOUBLE: u32 = 0x200;
/// Without this, percentages above 100 are cut off.
const PDH_FMT_NOCAP100: u32 = 0x8000;
const FORMAT: u32 = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;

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

/// A counter with a wildcard, giving one value per instance.
pub struct Counter {
    query: *mut c_void,
    counter: *mut c_void,
    collect: Collect,
    values: Values,
    close: Collect,
}

impl Counter {
    /// `path` uses the English names, whatever language Windows is in.
    pub fn open(path: &str) -> Option<Self> {
        let lib = Library::open("pdh.dll")?;
        // SAFETY: `Collect` also fits PdhCloseQuery, the only other use.
        let simple = |name: &CStr| unsafe { lib.get::<Collect>(name) };
        // SAFETY: the types match pdh.h.
        let (open, add, values) = unsafe {
            (
                lib.get::<Open>(c"PdhOpenQueryW")?,
                lib.get::<Add>(c"PdhAddEnglishCounterW")?,
                lib.get::<Values>(c"PdhGetFormattedCounterArrayW")?,
            )
        };
        let (collect, close) = (simple(c"PdhCollectQueryData")?, simple(c"PdhCloseQuery")?);
        let mut query = null_mut();
        // SAFETY: null selects live data.
        if unsafe { open(null(), 0, &mut query) } != PDH_OK {
            return None;
        }
        let mut this = Counter {
            query,
            counter: null_mut(),
            collect,
            values,
            close,
        };
        let path = wide(path);
        // SAFETY: open query and NUL-terminated path.
        let ok = unsafe { add(query, path.as_ptr(), 0, &mut this.counter) } == PDH_OK;
        ok.then_some(this)
    }

    /// Instance names and values. Empty if there are none, and on the first
    /// call for counters that measure a rate.
    pub fn read(&mut self) -> Vec<(String, f64)> {
        let (mut bytes, mut count) = (0u32, 0u32);
        // SAFETY: a zero size asks how much room is needed.
        let sized = unsafe {
            (self.collect)(self.query) == PDH_OK
                && (self.values)(
                    self.counter,
                    FORMAT,
                    &mut bytes,
                    &mut count,
                    null_mut(),
                ) == PDH_MORE_DATA
        };
        if !sized {
            return Vec::new();
        }
        // u64 elements give the buffer the alignment `Item` needs.
        let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
        // SAFETY: the buffer is at least `bytes` long.
        let status = unsafe {
            (self.values)(
                self.counter,
                FORMAT,
                &mut bytes,
                &mut count,
                buf.as_mut_ptr().cast(),
            )
        };
        if status != PDH_OK {
            return Vec::new();
        }
        // SAFETY: on success the buffer starts with `count` items.
        let items =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<Item>(), count as usize) };
        items
            .iter()
            .filter(|i| i.status <= 1)
            .map(|item| {
                let mut units = Vec::new();
                // SAFETY: names are NUL-terminated strings inside `buf`.
                unsafe {
                    let mut at = item.name;
                    while *at != 0 {
                        units.push(*at);
                        at = at.add(1);
                    }
                }
                (wide_text(&units), item.value)
            })
            .collect()
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // SAFETY: opened in `open` and closed once.
        unsafe { (self.close)(self.query) };
    }
}
