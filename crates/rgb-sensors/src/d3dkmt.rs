//! Graphics cards of any make, through the figure Task Manager shows.

use std::ffi::c_void;
use std::ptr::null_mut;

use crate::{Reading, Source, wide_text};

const UNNAMED: &str = "GPU";
const VENDOR_AMD: u32 = 0x1002;
const SEGMENT_SIZE: u32 = 3;
const ADDRESS: u32 = 6;
const REGISTRY_INFO: u32 = 8;
const DEVICE_IDS: u32 = 31;
const PERF_DATA: u32 = 62;

#[repr(C)]
#[derive(Clone, Default)]
struct Adapter {
    handle: u32,
    luid: [u32; 2],
    sources: u32,
    precise: i32,
}

#[repr(C)]
struct Enum {
    count: u32,
    adapters: *mut Adapter,
}

#[repr(C)]
struct Query {
    adapter: u32,
    kind: u32,
    data: *mut c_void,
    size: u32,
}

/// D3DKMT_ADAPTER_PERFDATA
#[repr(C)]
#[derive(Default)]
struct PerfData {
    index: u32,
    clocks_and_bandwidth: [u64; 5],
    fan_rpm: u32,
    power: u32,
    /// Tenths of a degree Celsius.
    temperature: u32,
    power_state: u8,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTEnumAdapters2(args: *mut Enum) -> i32;
    fn D3DKMTQueryAdapterInfo(args: *const Query) -> i32;
    fn D3DKMTCloseAdapter(handle: *const u32) -> i32;
}

pub struct Gpus {
    /// Set when AMD's own library already covers those cards.
    pub skip_amd: bool,
}

impl Source for Gpus {
    fn read(&mut self, out: &mut Vec<Reading>) {
        let mut found = Vec::new();
        for adapter in adapters() {
            found.extend(self.read_one(adapter.handle));
            // SAFETY: the handle came from the enumeration and is closed once.
            unsafe { D3DKMTCloseAdapter(&adapter.handle) };
        }
        drop_copies(&mut found);
        out.append(&mut found);
    }
}

/// Virtual adapters repeat a real card's reading under another bus address,
/// without a name. Those go if a named card of the same model is there.
fn drop_copies(found: &mut Vec<Reading>) {
    // The id up to the last slash is the model.
    let model = |id: &str| id.rsplit_once('/').map_or(id, |(model, _)| model).to_string();
    let named: Vec<_> = found
        .iter()
        .filter(|r| r.name != UNNAMED)
        .map(|r| model(&r.id))
        .collect();
    found.retain(|r| r.name != UNNAMED || !named.contains(&model(&r.id)));
}

impl Gpus {
    fn read_one(&self, handle: u32) -> Option<Reading> {
        // Physical adapter index, vendor, device, subsystem IDs, revision, bus.
        let ids: [u32; 7] = query(handle, DEVICE_IDS, [0; 7])?;
        if self.skip_amd && ids[1] == VENDOR_AMD {
            return None;
        }
        let perf = query(handle, PERF_DATA, PerfData::default())?;
        if perf.temperature == 0 {
            return None;
        }
        let [bus, device, function] = query(handle, ADDRESS, [0u32; 3])?;
        // Four 260-character strings, the first being the adapter name.
        let name = query(handle, REGISTRY_INFO, [0u16; 260 * 4])
            .map(|s| wide_text(&s[..260]))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| UNNAMED.into());
        Some(Reading {
            id: format!(
                "gpu/{:04x}:{:04x}/{bus}.{device}.{function}",
                ids[1], ids[2]
            ),
            name,
            celsius: perf.temperature as f32 / 10.0,
        })
    }
}

pub struct VideoCard {
    /// The part of performance counter names that identifies this card.
    pub instance: String,
    /// Bytes of its own memory.
    pub memory: u64,
}

/// Cards with memory of their own, the one with most first. Some are virtual
/// adapters that claim a real card's memory.
pub fn cards() -> Vec<VideoCard> {
    let mut found = Vec::new();
    for adapter in adapters() {
        // Dedicated video, dedicated system and shared memory.
        let sizes: Option<[u64; 3]> = query(adapter.handle, SEGMENT_SIZE, [0; 3]);
        // SAFETY: the handle came from the enumeration and is closed once.
        unsafe { D3DKMTCloseAdapter(&adapter.handle) };
        let memory = sizes.map_or(0, |s| s[0]);
        if memory > 0 {
            let [low, high] = adapter.luid;
            found.push(VideoCard {
                instance: format!("luid_0x{high:08X}_0x{low:08X}_"),
                memory,
            });
        }
    }
    found.sort_by_key(|card| std::cmp::Reverse(card.memory));
    found
}

fn adapters() -> Vec<Adapter> {
    let mut args = Enum {
        count: 0,
        adapters: null_mut(),
    };
    // SAFETY: a null list asks for the number of adapters.
    if unsafe { D3DKMTEnumAdapters2(&mut args) } != 0 {
        return Vec::new();
    }
    let mut list = vec![Adapter::default(); args.count as usize];
    args.adapters = list.as_mut_ptr();
    // SAFETY: the list has room for `count` entries.
    if unsafe { D3DKMTEnumAdapters2(&mut args) } != 0 {
        return Vec::new();
    }
    list.truncate(args.count as usize);
    list
}

/// `T` must be the plain-integer struct Windows documents for `kind`.
fn query<T>(adapter: u32, kind: u32, mut data: T) -> Option<T> {
    let args = Query {
        adapter,
        kind,
        data: (&raw mut data).cast(),
        size: size_of::<T>() as u32,
    };
    // SAFETY: `data` is writable and `size` long.
    (unsafe { D3DKMTQueryAdapterInfo(&args) } == 0).then_some(data)
}

const _: () = assert!(size_of::<PerfData>() == 64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unnamed_copy_of_a_card_is_dropped() {
        let reading = |id: &str, name: &str| Reading {
            id: id.into(),
            name: name.into(),
            celsius: 40.0,
        };
        let mut found = vec![
            reading("gpu/10de:2786/0.0.0", UNNAMED),
            reading("gpu/10de:2786/1.0.0", "RTX"),
            reading("gpu/8086:4680/0.2.0", UNNAMED),
        ];
        drop_copies(&mut found);
        let ids: Vec<_> = found.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["gpu/10de:2786/1.0.0", "gpu/8086:4680/0.2.0"]);
    }
}
