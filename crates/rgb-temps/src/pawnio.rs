//! The PawnIO driver, which gives administrators limited hardware access.
//!
//! It runs small signed modules that decide what may be touched. The ones used
//! here are built into the program; see the `pawnio` folder.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result};
use std::os::windows::fs::OpenOptionsExt;

use crate::ioctl::ioctl;

const DEVICE: &str = r"\\?\GLOBALROOT\Device\PawnIO";
const FILE_SHARE_READ_WRITE: u32 = 0x3;
const LOAD_BINARY: u32 = 0xA1B2_2084;
const EXECUTE: u32 = 0xA1B2_2104;
const NAME_LEN: usize = 32;

/// Whether CPU and motherboard sensors can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Full,
    NeedsAdmin,
    /// PawnIO is not installed or not running.
    NoDriver,
}

pub fn access() -> Access {
    match open() {
        Ok(_) => Access::Full,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Access::NeedsAdmin,
        Err(_) => Access::NoDriver,
    }
}

fn open() -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .open(DEVICE)
}

/// A loaded module; it is unloaded when dropped.
pub struct Module(File);

impl Module {
    /// Fails without admin rights, or if the module does not suit this PC.
    pub fn load(blob: &[u8]) -> Result<Self> {
        let file = open()?;
        ioctl(&file, LOAD_BINARY, blob, &mut [])?;
        Ok(Module(file))
    }

    /// Calls a function that returns nothing.
    pub fn run(&self, name: &str, args: &[u64]) -> Result<()> {
        ioctl(&self.0, EXECUTE, &request(name, args), &mut []).map(drop)
    }

    /// Calls a function that returns one value.
    pub fn get(&self, name: &str, args: &[u64]) -> Result<u64> {
        let mut out = [0; 8];
        match ioctl(&self.0, EXECUTE, &request(name, args), &mut out)? {
            8 => Ok(u64::from_ne_bytes(out)),
            _ => Err(Error::from(ErrorKind::UnexpectedEof)),
        }
    }
}

/// The function name padded with zeros, followed by the arguments.
fn request(name: &str, args: &[u64]) -> Vec<u8> {
    assert!(name.len() < NAME_LEN);
    let mut data = name.as_bytes().to_vec();
    data.resize(NAME_LEN, 0);
    data.extend(args.iter().flat_map(|a| a.to_ne_bytes()));
    data
}
