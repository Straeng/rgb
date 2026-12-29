//! A record of what the program does, for finding out why something does not
//! work. Nothing is written until [`to`] names a file, so tests leave no trace.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Beyond this size the log starts over, keeping one older file.
const LIMIT: u64 = 1 << 20;

static FILE: OnceLock<PathBuf> = OnceLock::new();

fn file() -> Option<&'static PathBuf> {
    FILE.get()
}

/// Logs to this file from now on. Only the first call counts.
pub fn to(path: PathBuf) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    let _ = FILE.set(path);
}

/// Adds one line. Logging never gets in the way, so failures are ignored.
pub fn line(message: fmt::Arguments) {
    let Some(path) = file() else { return };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    if let Ok(mut file) = file {
        // Seconds since 1970, to see the order and the gaps.
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(file, "{:.3} {message}", time.as_secs_f64());
    }
}

/// Adds the bytes of one message to or from a device.
pub fn bytes(label: &str, data: &[u8]) {
    if file().is_none() {
        return;
    }
    // Trailing zeros are padding.
    let end = data.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
    let hex: Vec<_> = data[..end].iter().map(|b| format!("{b:02x}")).collect();
    line(format_args!("{label} {}", hex.join(" ")));
}
