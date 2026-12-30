//! The hardware table the firmware provides (SMBIOS). Reading it changes nothing.

#[derive(Debug, Default, PartialEq)]
pub struct Firmware {
    pub board: String,
    pub cpu: String,
    pub bios_version: String,
    pub bios_date: String,
    /// Only slots with a module in them.
    pub modules: Vec<Module>,
}

#[derive(Debug, PartialEq)]
pub struct Module {
    /// Name of the slot, such as `Controller0-DIMM1`.
    pub slot: String,
    pub part: String,
    pub megabytes: u32,
    /// Current speed in MT/s; 0 if not reported.
    pub speed: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemFirmwareTable(provider: u32, table: u32, buffer: *mut u8, size: u32) -> u32;
}

const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
/// Bytes Windows puts before the structures.
const HEADER: usize = 8;

/// `None` if Windows does not give the table.
pub fn read() -> Option<Firmware> {
    // SAFETY: a null buffer of size 0 asks for the size.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    let mut data = vec![0; size as usize];
    // SAFETY: the buffer is `size` bytes long.
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, data.as_mut_ptr(), size) };
    (written > 0 && written <= size).then(|| parse(data.get(HEADER..).unwrap_or(&[])))
}

/// Each structure is a fixed part, whose second byte is its length, followed by
/// its strings, each ending in NUL, and one more NUL.
fn parse(mut data: &[u8]) -> Firmware {
    let mut found = Firmware::default();
    while data.len() >= 4 {
        let (kind, length) = (data[0], usize::from(data[1]));
        if length < 4 || length > data.len() {
            break;
        }
        let (fixed, rest) = data.split_at(length);
        let Some(end) = rest.windows(2).position(|w| w == [0, 0]) else {
            break;
        };
        let strings: Vec<&[u8]> = rest[..end].split(|b| *b == 0).collect();
        // Strings are numbered from 1; 0 means there is none.
        let string = |at: usize| {
            fixed
                .get(at)
                .and_then(|n| usize::from(*n).checked_sub(1))
                .and_then(|n| strings.get(n))
                .map_or(String::new(), |s| String::from_utf8_lossy(s).trim().into())
        };
        let word = |at: usize| {
            fixed
                .get(at..at + 2)
                .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
        };
        match kind {
            0 => {
                found.bios_version = string(0x05);
                found.bios_date = string(0x08);
            }
            2 => found.board = string(0x05),
            4 => found.cpu = string(0x10),
            17 => {
                let megabytes = match word(0x0C) {
                    // Empty slot or unknown.
                    0 | 0xFFFF => 0,
                    // Too big for the field; given separately.
                    0x7FFF => u32::from(word(0x1C)) | u32::from(word(0x1E)) << 16,
                    // The top bit means the figure is in KB.
                    n if n & 0x8000 != 0 => u32::from(n & 0x7FFF) / 1024,
                    n => u32::from(n),
                };
                if megabytes > 0 {
                    found.modules.push(Module {
                        slot: string(0x10),
                        part: string(0x1A),
                        megabytes,
                        speed: word(0x20),
                    });
                }
            }
            _ => {}
        }
        data = &rest[end + 2..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure(kind: u8, fields: &[(usize, &[u8])], strings: &[&str]) -> Vec<u8> {
        let mut data = vec![0u8; 0x22];
        data[0] = kind;
        data[1] = 0x22;
        for (at, bytes) in fields {
            data[*at..at + bytes.len()].copy_from_slice(bytes);
        }
        for s in strings {
            data.extend(s.bytes().chain([0]));
        }
        data.extend(if strings.is_empty() { &[0, 0][..] } else { &[0] });
        data
    }

    #[test]
    fn reads_bios_and_filled_memory_slots() {
        let table = [
            structure(0, &[(0x05, &[1]), (0x08, &[2])], &["2204", "11/30/2022"]),
            // An empty slot, then 16 GB at 4000 MT/s.
            structure(17, &[], &[]),
            structure(
                17,
                &[
                    (0x0C, &16384u16.to_le_bytes()),
                    (0x10, &[1]),
                    (0x1A, &[2]),
                    (0x20, &4000u16.to_le_bytes()),
                ],
                &["Controller0-DIMM0", "PART  "],
            ),
        ]
        .concat();
        let found = parse(&table);
        assert_eq!(found.bios_version, "2204");
        assert_eq!(found.bios_date, "11/30/2022");
        assert_eq!(
            found.modules,
            [Module {
                slot: "Controller0-DIMM0".into(),
                part: "PART".into(),
                megabytes: 16384,
                speed: 4000,
            }]
        );
    }

    #[test]
    fn tolerates_a_cut_off_table() {
        let whole = structure(17, &[(0x0C, &[0, 64])], &["x"]);
        for length in 0..whole.len() {
            assert!(parse(&whole[..length]).modules.is_empty());
        }
    }
}
