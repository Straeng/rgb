//! Starts the watcher at sign-in, through a scheduled task. The program is first
//! copied under Program Files, as a task running as admin must not start a file
//! that others can replace.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::windows::{powershell, system32};

const REGISTER: &str = r"
$ErrorActionPreference = 'Stop'
$me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$action = New-ScheduledTaskAction -Execute $env:SC_EXE -Argument 'watch'
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $me
$level = if ($env:SC_BASIC) { 'Limited' } else { 'Highest' }
$principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel $level
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit 0
Register-ScheduledTask -TaskName 'system-check' -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName 'system-check'
";

const REMOVE: &str = r"
$ErrorActionPreference = 'Stop'
if (Get-ScheduledTask -TaskName 'system-check' -ErrorAction SilentlyContinue) {
  Stop-ScheduledTask -TaskName 'system-check'
  Unregister-ScheduledTask -TaskName 'system-check' -Confirm:$false
}
";

fn folder() -> Result<PathBuf, String> {
    let programs = std::env::var_os("ProgramFiles").ok_or("ProgramFiles is not set")?;
    Ok(PathBuf::from(programs).join("system-check"))
}

fn run(script: &str, variables: &[(&str, &str)]) -> Result<(), String> {
    let output = powershell()
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .envs(variables.iter().copied())
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
}

fn admin() -> bool {
    // Succeeds only when elevated.
    crate::windows::command(&system32("net.exe"))
        .arg("session")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A watcher that was just stopped can hold its file for a moment longer.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut result = std::fs::copy(from, to);
    for _ in 0..20 {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
        result = std::fs::copy(from, to);
    }
    result.map(drop)
}

pub fn install(basic: bool) -> Result<String, String> {
    if !admin() {
        return Err("run this from an admin PowerShell".into());
    }
    let folder = folder()?;
    let target = folder.join("system-check.exe");
    let source = std::env::current_exe().map_err(|e| e.to_string())?;
    // An earlier watcher holds the file open.
    run(REMOVE, &[])?;
    if source != target {
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        copy(&source, &target)
            .map_err(|e| format!("cannot copy to {}: {e}", target.display()))?;
    }
    let target = target.to_string_lossy();
    let basic_flag = if basic { "1" } else { "" };
    run(REGISTER, &[("SC_EXE", &target), ("SC_BASIC", basic_flag)])?;
    Ok(format!("Watching now, and from every sign-in. Installed: {target}"))
}

pub fn uninstall() -> Result<String, String> {
    if !admin() {
        return Err("run this from an admin PowerShell".into());
    }
    run(REMOVE, &[])?;
    let target = folder()?.join("system-check.exe");
    if std::env::current_exe().ok().as_ref() == Some(&target) {
        return Ok(format!("Task removed. Delete {} by hand.", target.display()));
    }
    if target.exists() {
        std::fs::remove_file(&target).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir(folder()?);
    }
    Ok("Removed. What was recorded is kept.".into())
}
