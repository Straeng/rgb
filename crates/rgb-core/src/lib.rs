//! Hardware-independent types and the traits every lighting backend implements.
//!
//! To support a new platform, create a crate that implements [`Backend`] and
//! [`Device`], then register the backend in `rgb-cli`.

pub mod log;

use std::{fmt, str::FromStr};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// The hardware answered with something we do not understand.
    Protocol(String),
    /// The request is valid but this device or zone cannot do it.
    Unsupported(String),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "device I/O failed: {e}"),
            Error::Protocol(m) => write!(f, "unexpected device response: {m}"),
            Error::Unsupported(m) | Error::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);

    pub const NAMED: &[(&str, Rgb)] = &[
        ("red", Rgb::new(255, 0, 0)),
        ("orange", Rgb::new(255, 100, 0)),
        ("yellow", Rgb::new(255, 255, 0)),
        ("green", Rgb::new(0, 255, 0)),
        ("cyan", Rgb::new(0, 255, 255)),
        ("blue", Rgb::new(0, 0, 255)),
        ("purple", Rgb::new(128, 0, 255)),
        ("pink", Rgb::new(255, 0, 128)),
        ("white", Rgb::new(255, 255, 255)),
        ("black", Rgb::BLACK),
    ];

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

impl FromStr for Rgb {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if let Some((_, color)) = Rgb::NAMED
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(s))
        {
            return Ok(*color);
        }
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() == 6
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
            && let Ok(v) = u32::from_str_radix(hex, 16)
        {
            return Ok(Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8));
        }
        Err(Error::Invalid(format!(
            "'{s}' is not a colour; use a name such as red, or hex such as ff6400"
        )))
    }
}

macro_rules! effects {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Effect { $($variant),+ }

        impl Effect {
            pub const ALL: &[Effect] = &[$(Effect::$variant),+];

            pub fn name(self) -> &'static str {
                match self { $(Effect::$variant => $name),+ }
            }
        }
    };
}

effects! {
    Static => "static",
    Breathing => "breathing",
    Flashing => "flashing",
    DoubleFlashing => "double-flashing",
    Lightning => "lightning",
    Meteor => "meteor",
    ColorRing => "color-ring",
    ColorWave => "color-wave",
    RainbowWave => "rainbow-wave",
    Fire => "fire",
}

impl FromStr for Effect {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Effect::ALL
            .iter()
            .copied()
            .find(|e| e.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let names: Vec<_> = Effect::ALL.iter().map(|e| e.name()).collect();
                Error::Invalid(format!(
                    "unknown effect '{s}'; available: {}",
                    names.join(", ")
                ))
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Low,
    Medium,
    High,
}

impl Speed {
    pub const ALL: &[Speed] = &[Speed::Low, Speed::Medium, Speed::High];

    pub fn name(self) -> &'static str {
        match self {
            Speed::Low => "low",
            Speed::Medium => "medium",
            Speed::High => "high",
        }
    }
}

impl FromStr for Speed {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Speed::ALL
            .iter()
            .copied()
            .find(|v| v.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| Error::Invalid(format!("unknown speed '{s}'; use low, medium or high")))
    }
}

/// The complete lighting request for one zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lighting {
    pub effect: Effect,
    /// `None` lets the device use the effect's built-in colours.
    pub color: Option<Rgb>,
    /// Secondary colour; defaults to `color`.
    pub color2: Option<Rgb>,
    pub speed: Speed,
    /// Percent, 0 to 100. Devices round to their own steps.
    pub brightness: u8,
}

impl Lighting {
    pub fn solid(color: Rgb) -> Self {
        Lighting {
            effect: Effect::Static,
            color: Some(color),
            color2: None,
            speed: Speed::Medium,
            brightness: 100,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Zone {
    /// Stable identifier used on the command line.
    pub id: &'static str,
    /// Human-readable summary of the zone's current state.
    pub state: String,
    /// The current settings, if they can be expressed as a [`Lighting`].
    pub lighting: Option<Lighting>,
    /// Effects this zone can show on its own.
    pub effects: &'static [Effect],
}

/// The PC the program is running on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Host {
    pub board_vendor: String,
    pub board: String,
}

/// Finds the devices of one hardware platform.
///
/// A backend must only open hardware it has been verified against, and must
/// check every message before sending it.
pub trait Backend {
    fn name(&self) -> &'static str;
    /// Must not change anything on the hardware.
    fn discover(&self, host: &Host) -> Result<Vec<Box<dyn Device>>>;
}

/// One controllable piece of hardware.
pub trait Device {
    /// Stable identifier used on the command line.
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    /// Effects available when the whole device is changed at once.
    fn effects(&self) -> &'static [Effect];
    fn zones(&self) -> Result<Vec<Zone>>;

    /// Applies all changes together and leaves every other zone alone.
    /// `save` writes to non-volatile memory, which wears out: only pass true
    /// when the user asked for it.
    fn apply(&self, changes: &[(&str, Lighting)], save: bool) -> Result<()>;

    /// Raw device state, suitable for [`Device::restore`].
    fn snapshot(&self) -> Result<Vec<u8>>;
    /// Restores a snapshot without saving it to non-volatile memory.
    fn restore(&self, snapshot: &[u8]) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!("red".parse::<Rgb>().unwrap(), Rgb::new(255, 0, 0));
        assert_eq!("#FF6400".parse::<Rgb>().unwrap(), Rgb::new(255, 100, 0));
        assert_eq!("0a0b0c".parse::<Rgb>().unwrap(), Rgb::new(10, 11, 12));
        for bad in ["", "#fff", "+12345", "nope", "ééé", "ff64000"] {
            assert!(bad.parse::<Rgb>().is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn effect_names_round_trip() {
        for e in Effect::ALL {
            assert_eq!(e.name().parse::<Effect>().unwrap(), *e);
        }
    }
}
