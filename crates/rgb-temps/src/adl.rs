//! AMD graphics cards, through the library installed with the AMD driver. It
//! reports more sensors than Windows itself does.

use std::ffi::{c_int, c_void};
use std::ptr::null_mut;

use crate::library::Library;
use crate::{Reading, Source, text};

const ADL_OK: c_int = 0;

/// Positions in the driver's sensor table (ADL_PMLOG_*).
const SENSORS: [(usize, &str); 7] = [
    (8, "GPU"),
    (27, "GPU hot spot"),
    (9, "GPU memory"),
    (10, "GPU core VRM"),
    (11, "GPU memory VRM"),
    (12, "GPU liquid"),
    (24, "GPU SoC VRM"),
];

#[repr(C)]
#[derive(Clone)]
struct AdapterInfo {
    size: c_int,
    index: c_int,
    udid: [u8; 256],
    bus: c_int,
    device: c_int,
    function: c_int,
    vendor: c_int,
    name: [u8; 256],
    display: [u8; 256],
    present: c_int,
    exist: c_int,
    driver_path: [u8; 256],
    driver_path_ext: [u8; 256],
    pnp: [u8; 256],
    os_display: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Sensor {
    supported: c_int,
    value: c_int,
}

#[repr(C)]
struct LogData {
    size: c_int,
    sensors: [Sensor; 256],
}

type Alloc = extern "C" fn(c_int) -> *mut c_void;
type Create = unsafe extern "C" fn(Alloc, c_int, *mut *mut c_void) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void) -> c_int;
type Count = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type Info = unsafe extern "C" fn(*mut c_void, *mut AdapterInfo, c_int) -> c_int;
type Query = unsafe extern "C" fn(*mut c_void, c_int, *mut LogData) -> c_int;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

extern "C" fn alloc(size: c_int) -> *mut c_void {
    // SAFETY: plain C allocation, as the library asks for.
    unsafe { malloc(size.max(0) as usize) }
}

struct Card {
    index: c_int,
    id: String,
    /// Added to sensor names when there is more than one card.
    name: String,
}

pub struct Adl {
    context: *mut c_void,
    destroy: Destroy,
    query: Query,
    cards: Vec<Card>,
}

impl Adl {
    /// `None` without an AMD card whose sensors can be read.
    pub fn open() -> Option<Self> {
        let lib = Library::open("atiadlxx.dll")?;
        // SAFETY: the types match AMD's published ADL headers.
        let (create, destroy, count, info, query) = unsafe {
            (
                lib.get::<Create>(c"ADL2_Main_Control_Create")?,
                lib.get::<Destroy>(c"ADL2_Main_Control_Destroy")?,
                lib.get::<Count>(c"ADL2_Adapter_NumberOfAdapters_Get")?,
                lib.get::<Info>(c"ADL2_Adapter_AdapterInfo_Get")?,
                lib.get::<Query>(c"ADL2_New_QueryPMLogData_Get")?,
            )
        };
        let mut context = null_mut();
        // SAFETY: valid callback and out pointer; 1 = only connected adapters.
        if unsafe { create(alloc, 1, &mut context) } != ADL_OK {
            return None;
        }
        // From here on, dropping `adl` frees the context.
        let mut adl = Adl {
            context,
            destroy,
            query,
            cards: Vec::new(),
        };

        let mut n = 0;
        // SAFETY: live context and out pointer.
        if unsafe { count(context, &mut n) } != ADL_OK || n <= 0 {
            return None;
        }
        // SAFETY: all-zero is valid for this struct of integers.
        let mut infos = vec![unsafe { std::mem::zeroed::<AdapterInfo>() }; n as usize];
        let bytes = size_of_val(infos.as_slice()) as c_int;
        // SAFETY: the buffer holds `n` entries, `bytes` long.
        if unsafe { info(context, infos.as_mut_ptr(), bytes) } != ADL_OK {
            return None;
        }
        for i in infos {
            // One card is listed once per display output.
            let id = format!("amd/{}.{}.{}", i.bus, i.device, i.function);
            if adl.cards.iter().all(|c| c.id != id) && adl.log(i.index).is_some() {
                adl.cards.push(Card {
                    index: i.index,
                    id,
                    name: text(&i.name),
                });
            }
        }
        (!adl.cards.is_empty()).then_some(adl)
    }

    fn log(&self, index: c_int) -> Option<Box<LogData>> {
        let mut data = Box::new(LogData {
            size: size_of::<LogData>() as c_int,
            sensors: [Sensor {
                supported: 0,
                value: 0,
            }; 256],
        });
        // SAFETY: live context and a full-size output struct.
        (unsafe { (self.query)(self.context, index, &mut *data) } == ADL_OK).then_some(data)
    }
}

impl Drop for Adl {
    fn drop(&mut self) {
        // SAFETY: created in `open` and destroyed once.
        unsafe { (self.destroy)(self.context) };
    }
}

impl Source for Adl {
    fn read(&mut self, out: &mut Vec<Reading>) {
        for card in &self.cards {
            let Some(data) = self.log(card.index) else {
                continue;
            };
            for (at, name) in SENSORS {
                let sensor = data.sensors[at];
                if sensor.supported != 0 {
                    out.push(Reading {
                        id: format!("{}/{at}", card.id),
                        name: if self.cards.len() > 1 {
                            format!("{name} ({})", card.name)
                        } else {
                            name.into()
                        },
                        celsius: sensor.value as f32,
                    });
                }
            }
        }
    }
}

const _: () = assert!(size_of::<AdapterInfo>() == 1572 && size_of::<LogData>() == 2052);
