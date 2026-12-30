//! The icon beside the clock, its notifications and its menu.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::icon::{Icon, Mood};

type Handle = *mut c_void;
type WindowProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: WindowProc,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
struct Message {
    window: Handle,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: [i32; 2],
    private: u32,
}

/// NOTIFYICONDATAW
#[repr(C)]
struct IconData {
    size: u32,
    window: Handle,
    id: u32,
    flags: u32,
    callback: u32,
    icon: Handle,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    title: [u16; 64],
    info_flags: u32,
    guid: [u8; 16],
    balloon_icon: Handle,
}

const _: () = assert!(size_of::<IconData>() == 976);

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        param: Handle,
    ) -> Handle;
    fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn PeekMessageW(m: *mut Message, window: Handle, low: u32, high: u32, remove: u32) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn ChangeWindowMessageFilterEx(window: Handle, message: u32, action: u32, info: Handle) -> i32;
    fn CreatePopupMenu() -> Handle;
    fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: Handle,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        window: Handle,
        rect: Handle,
    ) -> i32;
    fn DestroyMenu(menu: Handle) -> i32;
    fn GetCursorPos(point: *mut [i32; 2]) -> i32;
    fn SetForegroundWindow(window: Handle) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(action: u32, data: *const IconData) -> i32;
}

const CALLBACK: u32 = 0x8001;
const DOUBLE_CLICK: u32 = 0x203;
const RIGHT_BUTTON_UP: u32 = 0x205;
const NOTIFICATION_CLICKED: u32 = 0x405;
const ADD: u32 = 0;
const MODIFY: u32 = 1;
const DELETE: u32 = 2;
/// Message, icon and tip.
const BASIC: u32 = 0x1 | 0x2 | 0x4;
const WITH_INFO: u32 = 0x10;
const WARNING_INFO: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Open = 1,
    Exit = 2,
}

static ACTION: AtomicU32 = AtomicU32::new(0);
/// Set when Explorer has restarted and forgotten the icon.
static RESTARTED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Copies as much as fits, ending with a zero.
fn fill(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    let units: Vec<_> = text.encode_utf16().take(room).collect();
    to.fill(0);
    to[..units.len()].copy_from_slice(&units);
}

fn menu(window: Handle) {
    let (open, exit) = (wide("Open system-check"), wide("Stop watching"));
    let mut at = [0; 2];
    // SAFETY: the menu is made, shown and destroyed here; strings outlive it.
    unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, 0, Action::Open as usize, open.as_ptr());
        AppendMenuW(menu, 0, Action::Exit as usize, exit.as_ptr());
        GetCursorPos(&mut at);
        // Without this the menu stays when clicking elsewhere.
        SetForegroundWindow(window);
        // Return the chosen id instead of sending a message.
        let chosen = TrackPopupMenu(menu, 0x100, at[0], at[1], 0, window, null_mut());
        DestroyMenu(menu);
        ACTION.store(chosen as u32, Ordering::Relaxed);
    }
}

unsafe extern "system" fn procedure(window: Handle, message: u32, w: usize, l: isize) -> isize {
    if message == CALLBACK {
        match l as u32 {
            DOUBLE_CLICK | NOTIFICATION_CLICKED => {
                ACTION.store(Action::Open as u32, Ordering::Relaxed);
            }
            RIGHT_BUTTON_UP => menu(window),
            _ => {}
        }
        return 0;
    }
    if message == TASKBAR_CREATED.load(Ordering::Relaxed) {
        RESTARTED.store(true, Ordering::Relaxed);
    }
    // SAFETY: the arguments are passed on unchanged.
    unsafe { DefWindowProcW(window, message, w, l) }
}

pub struct Tray {
    data: IconData,
    added: bool,
    /// Kept while Windows may be showing it.
    icon: Icon,
    mood: Mood,
    /// Set by a notification, until the console has been opened.
    unseen: bool,
}

impl Tray {
    /// `None` if the hidden window the icon needs cannot be made.
    pub fn new(tip: &str) -> Option<Self> {
        let class_name = wide("system-check-tray");
        // SAFETY: all zero is valid for this struct of numbers and pointers
        // other than the procedure, which is set.
        let class = WindowClass {
            style: 0,
            procedure,
            class_extra: 0,
            window_extra: 0,
            instance: null_mut(),
            icon: null_mut(),
            cursor: null_mut(),
            background: null_mut(),
            menu_name: null(),
            class_name: class_name.as_ptr(),
        };
        // SAFETY: the class and its name outlive both calls.
        let window = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if window.is_null() {
            return None;
        }
        let name = wide("TaskbarCreated");
        // SAFETY: a NUL-terminated name and an open window. The filter lets the
        // message through from Explorer when this program runs as admin.
        unsafe {
            let created = RegisterWindowMessageW(name.as_ptr());
            TASKBAR_CREATED.store(created, Ordering::Relaxed);
            ChangeWindowMessageFilterEx(window, created, 1, null_mut());
        }
        // SAFETY: all zero is valid for this struct.
        let mut data: IconData = unsafe { std::mem::zeroed() };
        data.size = size_of::<IconData>() as u32;
        data.window = window;
        data.id = 1;
        data.callback = CALLBACK;
        data.flags = BASIC;
        let icon = Icon::new(Mood::Fine);
        data.icon = icon.handle();
        fill(&mut data.tip, tip);
        let mut tray = Tray {
            data,
            added: false,
            icon,
            mood: Mood::Fine,
            unseen: false,
        };
        tray.send(ADD);
        Some(tray)
    }

    fn send(&mut self, action: u32) {
        // SAFETY: a filled in struct of the stated size.
        let ok = unsafe { Shell_NotifyIconW(action, &self.data) } != 0;
        if action == ADD {
            // Fails right after sign-in, before the taskbar is there.
            self.added = ok;
        }
    }

    /// Draws the icon again if it should look different.
    fn repaint(&mut self) {
        let mood = if self.unseen { Mood::Alert } else { self.mood };
        let icon = Icon::new(mood);
        self.data.icon = icon.handle();
        self.data.flags = BASIC;
        self.send(MODIFY);
        // The old one goes only now that Windows has the new.
        self.icon = icon;
    }

    /// The text shown on hovering, and whether something is warm.
    pub fn status(&mut self, text: &str, warm: bool) {
        fill(&mut self.data.tip, text);
        let mood = if warm { Mood::Warm } else { Mood::Fine };
        if mood != self.mood {
            self.mood = mood;
            self.repaint();
        }
        self.data.flags = BASIC;
        self.send(if self.added { MODIFY } else { ADD });
    }

    /// Shows a notification, and marks the icon until it has been opened.
    pub fn notify(&mut self, title: &str, text: &str) {
        fill(&mut self.data.title, title);
        fill(&mut self.data.info, text);
        self.data.info_flags = WARNING_INFO;
        self.unseen = true;
        self.repaint();
        self.data.flags = BASIC | WITH_INFO;
        self.send(MODIFY);
        self.data.flags = BASIC;
    }

    /// Handles what Windows has sent, and returns what the user asked for.
    pub fn poll(&mut self) -> Option<Action> {
        // SAFETY: all zero is valid for a message, which is only filled in.
        unsafe {
            let mut message: Message = std::mem::zeroed();
            while PeekMessageW(&mut message, null_mut(), 0, 0, 1) != 0 {
                DispatchMessageW(&message);
            }
        }
        if RESTARTED.swap(false, Ordering::Relaxed) {
            self.data.flags = BASIC;
            self.send(ADD);
        }
        match ACTION.swap(0, Ordering::Relaxed) {
            1 => {
                self.unseen = false;
                self.repaint();
                Some(Action::Open)
            }
            2 => Some(Action::Exit),
            _ => None,
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.send(DELETE);
    }
}
