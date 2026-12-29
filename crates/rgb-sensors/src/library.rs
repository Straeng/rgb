//! Loads system DLLs that may be missing or have no import library.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;

/// Only look in System32, so a DLL placed next to the program is not loaded.
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Never unloaded, so its functions stay valid.
pub struct Library(*mut c_void);

impl Library {
    pub fn open(name: &str) -> Option<Self> {
        let name = wide(name);
        // SAFETY: `name` is NUL-terminated.
        let module =
            unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        (!module.is_null()).then_some(Library(module))
    }

    /// # Safety
    /// `F` must be a function pointer type matching the exported function.
    pub unsafe fn get<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        // SAFETY: the module is loaded and `name` is NUL-terminated.
        let f = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        // SAFETY: same size, and the caller vouches for the type.
        (!f.is_null()).then(|| unsafe { std::mem::transmute_copy(&f) })
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
