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

const PROTOCOL_PROPERTY: u32 = 50;
const PROTOCOL_NVME: u32 = 3;
const LOG_PAGE: u32 = 2;
const HEALTH_LOG: u32 = 2;
/// Size of STORAGE_PROTOCOL_SPECIFIC_DATA.
const PROTOCOL_DATA: usize = 40;
const LOG: usize = 512;

/// What an NVMe drive says about its own condition.
#[derive(Debug, Clone, PartialEq)]
pub struct DriveHealth {
    pub name: String,
    /// Non-zero when the drive itself warns of a problem.
    pub warning: u8,
    /// Spare blocks left, and the level at which that is too few, in percent.
    pub spare: u8,
    pub spare_limit: u8,
    /// Share of the rated life used, in percent; can pass 100.
    pub used: u8,
    pub written_bytes: u64,
    pub power_on_hours: u64,
    pub unsafe_shutdowns: u64,
    /// Data that could not be read back correctly.
    pub media_errors: u64,
}

/// Every NVMe drive that answers.
pub fn drive_health() -> Vec<DriveHealth> {
    (0..MAX_DRIVES).filter_map(health).collect()
}

fn health(drive: u32) -> Option<DriveHealth> {
    let file = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ_WRITE)
        .open(format!(r"\\.\PhysicalDrive{drive}"))
        .ok()?;
    // STORAGE_PROPERTY_QUERY followed by the protocol data and room for the log.
    let mut input = vec![0; 8 + PROTOCOL_DATA + LOG];
    for (at, value) in [
        (0, PROTOCOL_PROPERTY),
        (8, PROTOCOL_NVME),
        (12, LOG_PAGE),
        (16, HEALTH_LOG),
        (24, PROTOCOL_DATA as u32),
        (28, LOG as u32),
    ] {
        input[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut out = vec![0; input.len()];
    let len = ioctl(&file, IOCTL_STORAGE_QUERY_PROPERTY, &input, &mut out).ok()?;
    // The log follows the two header fields and the protocol data.
    let log = out.get(..len)?.get(8 + PROTOCOL_DATA..)?;
    let mut health = parse_health(log)?;
    health.name = query(&file, DEVICE_PROPERTY)
        .map(|d| identity(&d).0)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Drive {drive}"));
    Some(health)
}

/// Parses the NVMe SMART / Health Information log page.
fn parse_health(log: &[u8]) -> Option<DriveHealth> {
    // The counters are 16 bytes long; the low 8 are far more than enough.
    let count = |at: usize| Some(u64::from_le_bytes(log.get(at..at + 8)?.try_into().ok()?));
    Some(DriveHealth {
        name: String::new(),
        warning: *log.first()?,
        spare: *log.get(3)?,
        spare_limit: *log.get(4)?,
        used: *log.get(5)?,
        // Counted in thousands of 512-byte units.
        written_bytes: count(48)?.saturating_mul(512_000),
        power_on_hours: count(128)?,
        unsafe_shutdowns: count(144)?,
        media_errors: count(160)?,
    })
}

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
    fn parses_a_health_log() {
        let mut log = vec![0; 512];
        (log[3], log[4], log[5]) = (100, 10, 3);
        log[48] = 2;
        log[128] = 200;
        log[160] = 1;
        let health = parse_health(&log).unwrap();
        assert_eq!((health.spare, health.spare_limit, health.used), (100, 10, 3));
        assert_eq!(health.written_bytes, 1_024_000);
        assert_eq!((health.power_on_hours, health.media_errors), (200, 1));
        assert!(parse_health(&log[..100]).is_none());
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
