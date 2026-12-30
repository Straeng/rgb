//! The watcher's icon, drawn here: a pulse line on a rounded square, whose colour
//! says how things are.

use std::ffi::c_void;
use std::ptr::null_mut;

pub const SIZE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mood {
    Fine,
    Warm,
    /// Something has been reported and not looked at.
    Alert,
}

/// The pulse, from left to right.
const LINE: [(f32, f32); 7] = [
    (3.0, 17.0),
    (9.0, 17.0),
    (12.0, 11.0),
    (16.0, 25.0),
    (20.0, 6.0),
    (23.5, 17.0),
    (29.0, 17.0),
];
const HALF_WIDTH: f32 = 1.7;
const CORNER: f32 = 7.0;

fn distance((x, y): (f32, f32), (ax, ay): (f32, f32), (bx, by): (f32, f32)) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let along = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - ax - along * dx).hypot(y - ay - along * dy)
}

/// Pixels in rows from the top, each as `0xAARRGGBB`.
pub fn pixels(mood: Mood) -> Vec<u32> {
    let (ground, line) = match mood {
        Mood::Fine => ([30.0, 36.0, 48.0], [46.0, 230.0, 140.0]),
        Mood::Warm => ([30.0, 36.0, 48.0], [255.0, 196.0, 0.0]),
        Mood::Alert => ([205.0, 40.0, 40.0], [255.0, 255.0, 255.0]),
    };
    let middle = SIZE as f32 / 2.0;
    (0..SIZE * SIZE)
        .map(|i| {
            let at = ((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
            // How far outside the square that the rounded corners are cut from.
            let past = |v: f32| ((v - middle).abs() - (middle - CORNER)).max(0.0);
            let cover = (CORNER + 0.5 - past(at.0).hypot(past(at.1))).clamp(0.0, 1.0);
            let near = LINE
                .windows(2)
                .map(|w| distance(at, w[0], w[1]))
                .fold(f32::MAX, f32::min);
            // Partly covered pixels are blended, for smooth edges.
            let on_line = (HALF_WIDTH + 0.5 - near).clamp(0.0, 1.0);
            let mix = |n: usize| (ground[n] + (line[n] - ground[n]) * on_line) as u32;
            (((cover * 255.0) as u32) << 24) | (mix(0) << 16) | (mix(1) << 8) | mix(2)
        })
        .collect()
}

#[repr(C)]
struct IconInfo {
    is_icon: i32,
    hotspot_x: u32,
    hotspot_y: u32,
    mask: *mut c_void,
    color: *mut c_void,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateBitmap(w: i32, h: i32, planes: u32, bits: u32, data: *const c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateIconIndirect(info: *const IconInfo) -> *mut c_void;
    fn DestroyIcon(icon: *mut c_void) -> i32;
}

/// A Windows icon, freed when dropped.
pub struct Icon(*mut c_void);

impl Icon {
    pub fn new(mood: Mood) -> Self {
        let colors = pixels(mood);
        // One bit a pixel; the transparency comes from the colours.
        let mask = [0u8; SIZE * SIZE / 8];
        let side = SIZE as i32;
        // SAFETY: both buffers have the size the dimensions call for, and the
        // bitmaps are copied into the icon, so they can be freed at once.
        unsafe {
            let color = CreateBitmap(side, side, 1, 32, colors.as_ptr().cast());
            let mask = CreateBitmap(side, side, 1, 1, mask.as_ptr().cast());
            let info = IconInfo {
                is_icon: 1,
                hotspot_x: 0,
                hotspot_y: 0,
                mask,
                color,
            };
            let icon = CreateIconIndirect(&info);
            DeleteObject(color);
            DeleteObject(mask);
            Icon(icon)
        }
    }

    pub fn handle(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.0 != null_mut() {
            // SAFETY: made in `new` and destroyed once.
            unsafe { DestroyIcon(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_a_rounded_square_with_a_line_and_makes_an_icon() {
        let pixels = pixels(Mood::Fine);
        let at = |x: usize, y: usize| pixels[y * SIZE + x];
        assert_eq!(at(0, 0) >> 24, 0, "the corner is clear");
        assert_eq!(at(16, 2), 0xFF1E_2430);
        assert_eq!(at(5, 16), 0xFF2E_E68C);
        for mood in [Mood::Fine, Mood::Warm, Mood::Alert] {
            assert!(!Icon::new(mood).handle().is_null());
        }
    }
}
