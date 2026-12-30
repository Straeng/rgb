//! Signs of trouble: errors Windows has recorded in the last week, and time spent
//! in drivers.

use crate::windows::powershell;

const SCRIPT: &str = r"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$p = Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter 'Name=''_Total'''
'drivers|' + $p.PercentDPCTime + '|' + $p.PercentInterruptTime
Get-WinEvent -FilterHashtable @{LogName='System','Application'; Level=1,2; StartTime=(Get-Date).AddDays(-7)} |
  Group-Object { $k = $_.ProviderName + '/' + $_.Id; if ($_.Id -in 1000,1002) { $k += '/' + $_.Properties[0].Value }; $k } |
  Sort-Object Count -Descending | Select-Object -First 100 | ForEach-Object {
    $e = $_.Group[0]
    $what = if ($e.Id -in 1000,1002) { $e.Properties[0].Value } else { '' }
    $text = ($e.Message -replace '\s+', ' ') -replace '\|', '/'
    'event|' + $_.Count + '|' + $e.ProviderName + '|' + $e.Id + '|' + $what + '|' + $e.TimeCreated.ToString('yyyy-MM-dd HH:mm') + '|' + $text
  }
";

#[derive(Debug, PartialEq)]
pub struct Event {
    pub count: u32,
    pub source: String,
    pub id: u32,
    /// The program concerned, for crashes and hangs.
    pub program: String,
    pub last: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Trouble {
    /// Share of processor time in deferred driver work and in interrupts, at the
    /// moment of asking.
    pub drivers: Option<(f32, f32)>,
    pub events: Vec<Event>,
}

/// What an event usually means; `None` for those not known here.
pub fn meaning(event: &Event) -> Option<&'static str> {
    let source = event.source.to_ascii_lowercase();
    Some(match (source.as_str(), event.id) {
        ("nvlddmkm" | "amdkmdag", _) | ("display", 4101) => {
            "Graphics driver trouble. Update it, or remove it and install it again."
        }
        ("microsoft-windows-whea-logger", _) => {
            "Hardware error. Check overclocks, the memory and temperatures."
        }
        ("microsoft-windows-kernel-power", 41) => {
            "The PC restarted without shutting down: a crash, power loss or reset."
        }
        ("microsoft-windows-wer-systemerrorreporting", 1001) => "A blue screen.",
        ("disk" | "stornvme" | "ntfs" | "microsoft-windows-ntfs", _) => {
            "Storage trouble. Back up, then check the drive."
        }
        ("application error", 1000) => "A program crashed.",
        ("application hang", 1002) => "A program stopped responding.",
        ("service control manager", _) => "A background service failed.",
        ("microsoft-windows-distributedcom", 10010) => {
            "A Windows component answered too slowly. Common, and usually harmless."
        }
        _ => return None,
    })
}

fn parse(text: &str) -> Trouble {
    let mut trouble = Trouble::default();
    for line in text.lines() {
        let fields: Vec<_> = line.trim().splitn(7, '|').collect();
        match fields[..] {
            ["drivers", dpc, interrupt] => {
                trouble.drivers = dpc.parse().ok().zip(interrupt.parse().ok());
            }
            ["event", count, source, id, program, last, message] => {
                let (Ok(count), Ok(id)) = (count.parse(), id.parse()) else {
                    continue;
                };
                trouble.events.push(Event {
                    count,
                    source: source.into(),
                    id,
                    program: program.into(),
                    last: last.into(),
                    message: message.into(),
                });
            }
            _ => {}
        }
    }
    trouble
}

/// `None` if the script could not be run.
pub fn query() -> Option<Trouble> {
    let output = powershell()
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
        .ok()?;
    // Having no events to report counts as a failure to PowerShell, so the exit
    // code is not looked at.
    Some(parse(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_events_and_driver_time() {
        let trouble = parse(
            "drivers|1|0\r\nevent|3|Application Error|1000|game.exe|2026-12-30 10:00|Faulting | more\r\n\
             event|x|bad|1||y|z\r\nnoise\r\n",
        );
        assert_eq!(trouble.drivers, Some((1.0, 0.0)));
        assert_eq!(trouble.events.len(), 1);
        assert_eq!(trouble.events[0].program, "game.exe");
        assert_eq!(trouble.events[0].message, "Faulting | more");
        assert_eq!(meaning(&trouble.events[0]), Some("A program crashed."));
    }
}
