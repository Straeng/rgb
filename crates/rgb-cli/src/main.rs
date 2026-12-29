mod host;
mod modules;
mod prefs;
mod tui;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use rgb_core::{Device, Effect, Error, Lighting, Result, Rgb, Speed, log};

/// Control the RGB lighting of this PC. Without a command, opens the interactive view.
#[derive(Parser)]
#[command(name = "rgb", version)]
struct Cli {
    /// Log to this file instead of %APPDATA%\rgb\rgb.log; "off" logs nothing
    #[arg(long, global = true, value_name = "FILE")]
    log: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the interactive view
    Tui,
    /// Show devices, zones and what they are doing
    List,
    /// Set a solid colour: rgb set red, or rgb set ff6400 jrainbow1
    Set {
        /// Colour name or hex value such as ff6400
        color: Rgb,
        #[command(flatten)]
        target: Target,
        /// Percent, in steps of 10
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u8).range(0..=100))]
        brightness: u8,
    },
    /// Turn lighting off
    Off {
        #[command(flatten)]
        target: Target,
    },
    /// Run a built-in effect: rgb effect rainbow-wave
    Effect {
        /// static, breathing, flashing, double-flashing, lightning, meteor,
        /// color-ring, color-wave, rainbow-wave or fire
        effect: Effect,
        #[command(flatten)]
        target: Target,
        /// Main colour; without it the effect uses its built-in colours
        #[arg(long)]
        color: Option<Rgb>,
        /// Second colour, for effects that use two
        #[arg(long, requires = "color")]
        color2: Option<Rgb>,
        /// low, medium or high
        #[arg(long, default_value = "medium")]
        speed: Speed,
        /// Percent, in steps of 10
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u8).range(0..=100))]
        brightness: u8,
    },
    /// Save a device's current lighting to a file
    Backup {
        file: PathBuf,
        #[arg(long, default_value = "motherboard")]
        device: String,
    },
    /// Load lighting from a backup file
    Restore {
        file: PathBuf,
        #[arg(long, default_value = "motherboard")]
        device: String,
    },
}

#[derive(Args)]
struct Target {
    /// Zones or devices to change (default: everything)
    targets: Vec<String>,
    /// Keep the setting after power-off (writes to the device's flash memory)
    #[arg(long)]
    save: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(path) = log_path(cli.log) {
        log::to(path);
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    log::line(format_args!("start: rgb {}", args.join(" ")));
    match run(cli.command.unwrap_or(Command::Tui)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::line(format_args!("error: {e}"));
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--log`, else `%RGB_LOG%`, else next to the temperature settings.
fn log_path(chosen: Option<PathBuf>) -> Option<PathBuf> {
    chosen
        .or_else(|| std::env::var_os("RGB_LOG").map(PathBuf::from))
        .or_else(|| {
            Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"rgb\rgb.log"))
        })
        .filter(|path| path.as_os_str() != "off")
}

fn run(command: Command) -> Result<()> {
    if let Command::Tui = command {
        let host = host::detect();
        let modules = modules::discover(&host);
        let check = host::summary(&host, &modules);
        return tui::run(modules, check);
    }
    let host = host::detect();
    let modules = modules::discover(&host);
    if let Command::List = command {
        println!("{}", host::summary(&host, &modules));
    }
    let devices = devices(modules)?;
    match command {
        Command::Tui => unreachable!("handled above"),
        Command::List => {
            for device in &devices {
                println!("{} ({})", device.id(), device.name());
                for zone in device.zones()? {
                    println!("  {:<10} {}", zone.id, zone.state);
                }
            }
            Ok(())
        }
        Command::Set {
            color,
            target,
            brightness,
        } => apply(
            &devices,
            &target,
            Lighting {
                brightness,
                ..Lighting::solid(color)
            },
        ),
        // Black is used instead of a hardware "disabled" mode, whose behaviour
        // differs between boards.
        Command::Off { target } => apply(&devices, &target, Lighting::solid(Rgb::BLACK)),
        Command::Effect {
            effect,
            target,
            color,
            color2,
            speed,
            brightness,
        } => {
            if effect == Effect::Static && color.is_none() {
                return Err(Error::Invalid("the static effect needs --color".into()));
            }
            apply(
                &devices,
                &target,
                Lighting {
                    effect,
                    color,
                    color2,
                    speed,
                    brightness,
                },
            )
        }
        Command::Backup { file, device } => {
            Ok(std::fs::write(file, find(&devices, &device)?.snapshot()?)?)
        }
        Command::Restore { file, device } => {
            find(&devices, &device)?.restore(&std::fs::read(file)?)
        }
    }
}

fn devices(modules: Vec<modules::Module>) -> Result<Vec<Box<dyn Device>>> {
    let mut devices = Vec::new();
    for module in modules {
        if let Some(e) = module.error {
            eprintln!("warning: {} backend: {e}", module.name);
        }
        devices.extend(module.devices);
    }
    if devices.is_empty() {
        return Err(Error::Unsupported("no supported RGB devices found".into()));
    }
    Ok(devices)
}

fn find<'a>(devices: &'a [Box<dyn Device>], id: &str) -> Result<&'a dyn Device> {
    devices
        .iter()
        .find(|d| d.id() == id)
        .map(|d| d.as_ref())
        .ok_or_else(|| Error::Invalid(format!("no device called '{id}'; see 'rgb list'")))
}

fn apply(devices: &[Box<dyn Device>], target: &Target, lighting: Lighting) -> Result<()> {
    let mut plan = Vec::new();
    for device in devices {
        plan.push((device, device.zones()?));
    }
    // Check every name before changing anything.
    for name in &target.targets {
        let known = plan
            .iter()
            .any(|(d, zones)| d.id() == name || zones.iter().any(|z| z.id == name));
        if !known {
            return Err(Error::Invalid(format!(
                "no zone or device called '{name}'; see 'rgb list'"
            )));
        }
    }
    for (device, zones) in plan {
        let whole = target.targets.is_empty() || target.targets.iter().any(|t| t == device.id());
        let changes: Vec<_> = zones
            .iter()
            .filter(|z| whole || target.targets.iter().any(|t| t == z.id))
            .map(|z| (z.id, lighting))
            .collect();
        if !changes.is_empty() {
            device.apply(&changes, target.save)?;
        }
    }
    Ok(())
}
