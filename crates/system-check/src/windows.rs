//! Settings asked of Windows through one PowerShell script that only reads. It
//! answers in lines of fields separated by `|`.

use std::os::windows::process::CommandExt;
use std::process::Command;

use crate::checks::{Finding, Level, finding};

const SCRIPT: &str = r"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Get-PnpDevice -PresentOnly -Class Display, SCSIAdapter | Where-Object InstanceId -like 'PCI\*' | ForEach-Object {
  $keys = 'CurrentLinkSpeed', 'MaxLinkSpeed', 'CurrentLinkWidth', 'MaxLinkWidth'
  $v = foreach ($k in $keys) { (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName ('DEVPKEY_PciDevice_' + $k)).Data }
  if (@($v).Count -eq 4) { 'link|' + $_.FriendlyName + '|' + ($v -join '|') }
}
Get-PhysicalDisk | ForEach-Object { 'disk|' + $_.FriendlyName + '|' + $_.HealthStatus }
Get-Volume | Where-Object { $_.DriveLetter -and $_.DriveType -eq 'Fixed' } | ForEach-Object {
  'volume|' + $_.DriveLetter + '|' + [long]$_.SizeRemaining + '|' + [long]$_.Size
}
'power|' + (powercfg /getactivescheme)
Get-CimInstance Win32_VideoController | Where-Object CurrentRefreshRate | ForEach-Object {
  'screen|' + $_.Name + '|' + $_.CurrentRefreshRate + '|' + $_.MaxRefreshRate
}
$c = 'HKLM:\SYSTEM\CurrentControlSet\Control'
'secureboot|' + (Get-ItemProperty ($c + '\SecureBoot\State')).UEFISecureBootEnabled
'integrity|' + (Get-ItemProperty ($c + '\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity')).Enabled
'faststartup|' + (Get-ItemProperty ($c + '\Session Manager\Power')).HiberbootEnabled
Get-CimInstance Win32_PnPSignedDriver | Where-Object {
  $_.DriverProviderName -ne 'Microsoft' -and $_.DeviceName -notmatch 'Virtual|Tunnel' -and
  ($_.DeviceClass -in 'DISPLAY', 'NET', 'MEDIA', 'SCSIADAPTER' -or $_.DeviceName -match 'Management Engine')
} | Sort-Object DeviceName -Unique | ForEach-Object {
  $date = if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') }
  'version|Driver|' + $_.DeviceName + '|' + $_.DriverVersion + '|' + $date
}
Get-PhysicalDisk | ForEach-Object { 'version|Drive firmware|' + $_.FriendlyName + '|' + $_.FirmwareVersion + '|' }
$r = (Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0').'Update Revision'
if ($r) { 'version|Microcode|Processor|0x' + [BitConverter]::ToUInt32($r, $r.Length - 4).ToString('X') + '|' }
'version|Windows|Build|' + [Environment]::OSVersion.Version.Build + '|'
Get-PnpDevice -PresentOnly | Where-Object Status -eq 'Error' | ForEach-Object { 'problem|' + $_.FriendlyName }
";

/// The full path, so that another program of the same name is never started,
/// which matters when running as admin.
pub fn system32(program: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{program}")
}

const NO_WINDOW: u32 = 0x0800_0000;

/// A command that opens no window, also when this program has none.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(NO_WINDOW);
    command
}

/// Without the user's module folder, as anyone running as the user can write
/// there and this may run as admin.
pub fn powershell() -> Command {
    let mut command = command(&system32(r"WindowsPowerShell\v1.0\powershell.exe"));
    command.env("PSModulePath", system32(r"WindowsPowerShell\v1.0\Modules"));
    command
}

pub struct Volume {
    pub letter: String,
    pub free: u64,
    pub size: u64,
}

#[derive(Debug, PartialEq)]
pub struct Version {
    pub kind: String,
    pub name: String,
    pub version: String,
    /// Empty where unknown.
    pub date: String,
}

#[derive(Default)]
pub struct Answer {
    pub findings: Vec<Finding>,
    pub settings: Vec<Finding>,
    pub versions: Vec<Version>,
    pub volumes: Vec<Volume>,
}

/// `None` if the script could not be run.
pub fn query() -> Option<Answer> {
    let output = powershell()
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| {
            let text = String::from_utf8_lossy(&output.stdout);
            Answer {
                findings: judge(&text),
                settings: settings(&text),
                versions: versions(&text),
                volumes: volumes(&text),
            }
        })
}

fn settings(text: &str) -> Vec<Finding> {
    text.lines()
        .filter_map(|line| {
            let (name, value) = line.trim().split_once('|')?;
            let on = value == "1";
            let (level, text) = match name {
                "secureboot" if on => (Level::Ok, "Secure Boot is on."),
                "secureboot" => (
                    Level::Look,
                    "Secure Boot is off. It stops tampered boot software, and some games \
                     require it. It is set in the BIOS.",
                ),
                "integrity" if on => (Level::Ok, "Memory integrity is on."),
                "integrity" => (
                    Level::Look,
                    "Memory integrity is off. It guards against harmful drivers, and is under \
                     Windows Security, Device security.",
                ),
                "faststartup" if on => (
                    Level::Ok,
                    "Fast startup is on, so Shut down keeps part of Windows. Use Restart after \
                     updating drivers.",
                ),
                "faststartup" => (Level::Ok, "Fast startup is off."),
                _ => return None,
            };
            Some(finding(level, text.into()))
        })
        .collect()
}

/// NVIDIA's own number is the end of the Windows one: 32.0.16.1088 is 610.88.
fn nvidia_version(windows: &str) -> Option<String> {
    let digits: String = windows.chars().filter(char::is_ascii_digit).collect();
    let end = digits.get(digits.len().checked_sub(5)?..)?;
    Some(format!("{}.{}", &end[..3], &end[3..]))
}

fn versions(text: &str) -> Vec<Version> {
    text.lines()
        .filter_map(|line| match line.trim().split('|').collect::<Vec<_>>()[..] {
            ["version", kind, name, version, date] if !version.is_empty() => {
                let graphics = name.starts_with("NVIDIA GeForce");
                let nvidia = graphics.then(|| nvidia_version(version)).flatten();
                Some(Version {
                    kind: kind.into(),
                    name: name.into(),
                    version: nvidia.unwrap_or_else(|| version.into()),
                    date: date.into(),
                })
            }
            _ => None,
        })
        .collect()
}

fn volumes(text: &str) -> Vec<Volume> {
    text.lines()
        .filter_map(|line| match line.trim().split('|').collect::<Vec<_>>()[..] {
            ["volume", letter, free, size] => Some(Volume {
                letter: letter.into(),
                free: free.parse().ok()?,
                size: size.parse().ok()?,
            }),
            _ => None,
        })
        .collect()
}

fn judge(text: &str) -> Vec<Finding> {
    text.lines()
        .filter_map(|line| judge_line(&line.trim().split('|').collect::<Vec<_>>()))
        .collect()
}

fn judge_line(fields: &[&str]) -> Option<Finding> {
    let number = |s: &str| s.parse::<u64>().ok();
    let level = |good: bool| if good { Level::Ok } else { Level::Look };
    Some(match fields {
        ["link", name, speed, max_speed, width, max_width] => {
            let [speed, max_speed, width, max_width] =
                [speed, max_speed, width, max_width].map(|s| number(s).unwrap_or(0));
            // Virtual devices have no real link.
            if max_width == 0 {
                return None;
            }
            finding(
                level(speed >= max_speed && width >= max_width),
                format!(
                    "{name}: PCIe gen {speed} x{width} (it can do gen {max_speed} x{max_width})."
                ),
            )
        }
        ["disk", name, health] => finding(
            level(*health == "Healthy"),
            format!("{name}: health {health}."),
        ),
        ["volume", letter, free, size] => {
            let (free, size) = (number(free)?, number(size)?);
            finding(
                // Windows and SSDs both work poorly when nearly full.
                level(free * 100 >= size.saturating_mul(15) || free >= 200 << 30),
                format!(
                    "{letter}: has {} GB free of {} GB.",
                    free >> 30,
                    size >> 30
                ),
            )
        }
        ["power", scheme] => {
            let name = scheme.split_once('(')?.1.trim_end_matches(')');
            finding(Level::Ok, format!("Power plan: {name}."))
        }
        ["screen", name, now, max] => {
            let (now, max) = (number(now)?, number(max)?);
            finding(
                // Rates such as 143.9 are reported a step below the maximum.
                level(now + 1 >= max),
                format!("{name}: screen at {now} Hz, highest reported {max} Hz."),
            )
        }
        ["problem", name] => finding(Level::Look, format!("{name}: Windows reports a problem.")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_settings_and_versions() {
        let text = "secureboot|0\r\nintegrity|1\r\nfaststartup|1\r\n\
                    version|Driver|NVIDIA GeForce RTX 4070|32.0.16.1088|2026-07-22\r\n\
                    version|Driver|Realtek Audio|6.0.9400.1|\r\nversion|Driver|Empty||\r\n";
        let levels: Vec<_> = settings(text).iter().map(|f| f.level == Level::Ok).collect();
        assert_eq!(levels, [false, true, true]);
        let found = versions(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].version, "610.88");
        assert_eq!(found[1].version, "6.0.9400.1");
        assert_eq!(nvidia_version("1.2"), None);
    }

    #[test]
    fn judges_each_kind_of_line() {
        let found = judge(
            "link|GPU|4|4|16|16\r\nlink|VMD|0|0|0|0\r\nlink|SSD|3|4|4|4\r\ndisk|SSD|Healthy\r\n\
             volume|C|23622320128|208305913856\r\nvolume|D|130996502528|1786706395136\r\n\
             power|GUID: 381b  (Balanced)\r\nscreen|GPU|60|144\r\nproblem|Thing\r\nnoise\r\n",
        );
        let levels: Vec<_> = found.iter().map(|f| f.level == Level::Ok).collect();
        assert_eq!(levels, [true, false, true, false, false, true, false, false]);
        assert_eq!(found[5].text, "Power plan: Balanced.");
    }
}
