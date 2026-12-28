//! Drives, through the standard Windows storage query. Opening a drive with no
//! access rights is enough for this, and nothing is read from the disk itself.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;

use crate::ioctl::ioctl;
use crate::{Reading, Source, text};

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const DEVICE_PROPERTY: u32 = 0;
const DEVICE_TEMPERATURE_PROPERTY: u32 = 52;
const FILE_SHARE_READ_WRITE: u32 = 0x3;
const MAX_DRIVES: u32 = 32;
const HEADER: usize = 24;
const ENTRY: usize = 16;

pub struct Disks;

impl Source for Disks {
    fn read(&mut self, out: &mut Vec<Reading>) {
        // Checked every time, so drives plugged in later show up too.
        for n in 0..MAX_DRIVES {
            let file = OpenOptions::new()
                .access_mode(0)
                .share_mode(FILE_SHARE_READ_WRITE)
                .open(format!(r"\\.\PhysicalDrive{n}"));
            let Ok(file) = file else { continue };
            let Some(temps) = query(&file, DEVICE_TEMPERATURE_PROPERTY) else {
                continue;
            };
            let (model, serial) = query(&file, DEVICE_PROPERTY)
                .map(|d| identity(&d))
                .unwrap_or_default();
            let model = if model.is_empty() {
                format!("Drive {n}")
            } else {
                model
            };
            for (index, celsius) in temperatures(&temps) {
                out.push(Reading {
                    id: format!("disk/{model}/{serial}/{index}"),
                    // Sensor 0 is the drive's overall temperature.
                    name: match index {
                        0 => model.clone(),
                        i => format!("{model} sensor {i}"),
                    },
                    celsius,
                });
            }
        }
    }
}

fn query(file: &File, property: u32) -> Option<Vec<u8>> {
    let mut input = [0; 12];
    input[..4].copy_from_slice(&property.to_le_bytes());
    let mut out = vec![0; 1024];
    let len = ioctl(file, IOCTL_STORAGE_QUERY_PROPERTY, &input, &mut out).ok()?;
    out.truncate(len);
    Some(out)
}

/// Parses STORAGE_TEMPERATURE_DATA_DESCRIPTOR into sensor index and °C.
fn temperatures(data: &[u8]) -> Vec<(u16, f32)> {
    if data.len() < HEADER {
        return Vec::new();
    }
    let count = u16::from_le_bytes([data[12], data[13]]) as usize;
    data[HEADER..]
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .take(count)
        .map(|e| {
            let index = u16::from_le_bytes([e[0], e[1]]);
            (index, i16::from_le_bytes([e[2], e[3]]).into())
        })
        // The smallest value means "not reported".
        .filter(|(_, t)| *t != f32::from(i16::MIN))
        .collect()
}

/// Model and serial number from STORAGE_DEVICE_DESCRIPTOR.
fn identity(data: &[u8]) -> (String, String) {
    let string = |field: usize| {
        let offset = data.get(field..field + 4)?;
        let offset = u32::from_le_bytes(offset.try_into().ok()?) as usize;
        (offset != 0).then(|| data.get(offset..).map(text))?
    };
    (
        string(16).unwrap_or_default(),
        string(24).unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real answer from a three-sensor NVMe drive.
    #[test]
    fn parses_a_real_answer() {
        let mut data = vec![0u8; 72];
        data[12] = 3;
        for (at, bytes) in [
            (24, [0, 0, 0x25, 0]),
            (40, [1, 0, 0x35, 0]),
            (56, [2, 0, 0x27, 0]),
        ] {
            data[at..at + 4].copy_from_slice(&bytes);
        }
        assert_eq!(temperatures(&data), [(0, 37.0), (1, 53.0), (2, 39.0)]);
    }

    #[test]
    fn tolerates_short_and_unreported_data() {
        assert!(temperatures(&[0; 10]).is_empty());
        let mut data = vec![0u8; 40];
        data[12] = 5;
        data[26..28].copy_from_slice(&i16::MIN.to_le_bytes());
        assert!(temperatures(&data).is_empty());
        assert_eq!(identity(&[0; 3]), Default::default());
        assert_eq!(identity(&[0xFF; 40]), Default::default());
    }
}
