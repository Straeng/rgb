//! Looks at hardware settings and sensors. It only reads; changes are made by the
//! user, for instance in the BIOS.

mod alerts;
mod checks;
mod console;
mod events;
mod findings;
mod gather;
mod gpu;
mod history;
mod icon;
mod install;
mod journal;
mod net;
mod overview;
mod plots;
mod problems;
mod processes;
mod report;
mod smbios;
mod tray;
mod versions;
mod watch;
mod windows;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use rgb_core::log;

/// Check this PC's hardware settings and sensors. Without a command, opens the
/// console.
#[derive(Parser)]
#[command(name = "system-check", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the console (the default)
    Monitor {
        /// Also add the figures to this CSV file
        #[arg(long, value_name = "FILE")]
        csv: Option<PathBuf>,
    },
    /// Print hardware, readings and what has happened
    Report {
        /// Save to a file to send to someone, by default on the desktop
        #[arg(long, value_name = "FILE", num_args = 0..=1)]
        save: Option<Option<PathBuf>>,
    },
    /// Watch in the background, with an icon beside the clock
    Watch,
    /// Start watching at every sign-in (needs admin)
    Install {
        /// Watch without admin rights: no CPU and board temperatures or fans
        #[arg(long)]
        basic: bool,
    },
    /// Stop watching at sign-in (needs admin)
    Uninstall,
}

/// `%RGB_LOG%`, else the same file as `rgb` uses.
fn log_path() -> Option<PathBuf> {
    std::env::var_os("RGB_LOG")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"rgb\rgb.log")))
        .filter(|path| path.as_os_str() != "off")
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    if let Some(path) = log_path() {
        log::to(path);
    }
    log::line(format_args!("start: system-check"));
    let csv = match command {
        Some(Command::Report { save: None }) => {
            // Ignoring errors: the text may be piped to something that stops early.
            let _ = std::io::stdout().write_all(report::build().0.as_bytes());
            return ExitCode::SUCCESS;
        }
        Some(Command::Report { save: Some(path) }) => return finish(report::save(path)),
        Some(Command::Watch) => return finish(watch::run().map(|()| String::new())),
        Some(Command::Install { basic }) => return finish(install::install(basic)),
        Some(Command::Uninstall) => return finish(install::uninstall()),
        Some(Command::Monitor { csv }) => csv,
        None => None,
    };
    if let Err(e) = console::run(csv.as_deref()) {
        log::line(format_args!("error: {e}"));
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The watcher has no window left to print to, and printing there must not
/// make it fail.
fn finish(result: Result<String, String>) -> ExitCode {
    match result {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            log::line(format_args!("error: {e}"));
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
