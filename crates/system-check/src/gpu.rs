//! NVIDIA settings, through the `nvidia-smi` tool that comes with the driver.

use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Stdio};
use std::ptr::null;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::checks::{Finding, Level, finding};
use crate::windows::{command, system32};

fn run(args: &[&str]) -> Option<String> {
    let output = command(&system32("nvidia-smi.exe"))
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Empty without an NVIDIA card.
pub fn check() -> Vec<Finding> {
    let query = "--query-gpu=name,power.limit,power.default_limit,fan.speed";
    let mut found: Vec<_> = run(&[query, "--format=csv,noheader,nounits"])
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(card)
        .collect();
    if let Some(memory) = run(&["-q", "-d", "MEMORY"]) {
        found.extend(resizable_bar(&memory));
    }
    found
}

fn card(line: &str) -> Option<Finding> {
    let fields: Vec<_> = line.split(',').map(str::trim).collect();
    let [name, limit, default, fan] = fields[..] else {
        return None;
    };
    let lowered = matches!(
        (limit.parse::<f32>(), default.parse::<f32>()),
        (Ok(limit), Ok(default)) if limit < default
    );
    Some(finding(
        if lowered { Level::Look } else { Level::Ok },
        format!("{name}: power limit {limit} W (default {default} W), fan {fan} %."),
    ))
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(security: *const c_void, name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const u64, len: u32) -> i32;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
}

const EXTENDED_LIMITS: i32 = 9;
const KILL_ON_CLOSE: u64 = 0x2000;

/// Has Windows end the child when this program ends, even if it is closed or
/// killed without running any more of its own code.
fn end_with_us(child: &Child) {
    // JOBOBJECT_EXTENDED_LIMIT_INFORMATION; the flags are at byte 16.
    let mut limits = [0u64; 18];
    limits[2] = KILL_ON_CLOSE;
    // SAFETY: the structure is full size and the child's handle is open. The job
    // is never closed here, so it lasts as long as this process.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if !job.is_null()
            && SetInformationJobObject(job, EXTENDED_LIMITS, limits.as_ptr(), 144) != 0
        {
            AssignProcessToJobObject(job, child.as_raw_handle().cast());
        }
    }
}

/// Ends the tool it started when dropped.
pub struct Running(Option<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// What the card is doing right now. `None` for what it does not report.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Live {
    pub watts: Option<f32>,
    pub fan_percent: Option<f32>,
    pub core_mhz: Option<f32>,
    pub memory_mhz: Option<f32>,
    /// NVIDIA's bits for why the clocks are held back.
    pub reasons: u64,
}

impl Live {
    /// Slowed by temperature, or by the board protecting itself.
    pub fn heat(&self) -> bool {
        self.reasons & (0x08 | 0x20 | 0x40) != 0
    }

    /// At its power limit, which is normal under full load.
    pub fn power(&self) -> bool {
        self.reasons & (0x04 | 0x80) != 0
    }
}

/// Readings at this interval. One copy of the tool
/// is left running, as starting it anew each time costs much more.
pub fn watch(interval: Duration) -> (Receiver<Live>, Running) {
    let (send, receive) = channel();
    let mut child = command(&system32("nvidia-smi.exe"))
        .args([
            "--query-gpu=power.draw,fan.speed,clocks.sm,clocks.mem,clocks_throttle_reasons.active",
            "--format=csv,noheader,nounits",
        ])
        .arg(format!("--loop={}", interval.as_secs().max(1)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok();
    if let Some(child) = &child {
        end_with_us(child);
    }
    if let Some(output) = child.as_mut().and_then(|c| c.stdout.take()) {
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(values) = parse_live(&line)
                    && send.send(values).is_err()
                {
                    break;
                }
            }
        });
    }
    (receive, Running(child))
}

fn parse_live(line: &str) -> Option<Live> {
    let fields: Vec<_> = line.split(',').map(str::trim).collect();
    let [watts, fan, core, memory, reasons] = fields[..] else {
        return None;
    };
    let number = |s: &str| s.parse().ok();
    Some(Live {
        watts: number(watts),
        fan_percent: number(fan),
        core_mhz: number(core),
        memory_mhz: number(memory),
        reasons: u64::from_str_radix(reasons.trim_start_matches("0x"), 16).unwrap_or(0),
    })
}

/// With Resizable BAR the processor sees all graphics memory, not only 256 MB.
fn resizable_bar(report: &str) -> Option<Finding> {
    let section = report.split_once("BAR1 Memory Usage")?.1;
    let total = section.lines().find(|l| l.trim().starts_with("Total"))?;
    let megabytes: u32 = total.split_whitespace().rev().nth(1)?.parse().ok()?;
    Some(if megabytes > 256 {
        finding(Level::Ok, "Resizable BAR is on.".into())
    } else {
        finding(Level::Look, "Resizable BAR is off; it is set in the BIOS.".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nvidia_smi() {
        assert_eq!(card("RTX, 200.00, 200.00, 0").unwrap().level, Level::Ok);
        assert_eq!(card("RTX, 150.00, 200.00, 30").unwrap().level, Level::Look);
        assert!(card("nonsense").is_none());
        let live = parse_live("35.84, [N/A], 210, 10001, 0x0000000000000001").unwrap();
        assert_eq!((live.watts, live.fan_percent, live.core_mhz), (Some(35.84), None, Some(210.0)));
        assert!(!live.heat() && !live.power());
        let busy = parse_live("200, 60, 2700, 10501, 0x24").unwrap();
        assert!(busy.heat() && busy.power());
        assert!(parse_live("nonsense").is_none());
        let report = "  FB Memory Usage\n    Total : 12282 MiB\n  BAR1 Memory Usage\n    Total   : 16384 MiB\n";
        assert_eq!(resizable_bar(report).unwrap().level, Level::Ok);
        assert_eq!(
            resizable_bar(&report.replace("16384", "256")).unwrap().level,
            Level::Look
        );
    }
}
