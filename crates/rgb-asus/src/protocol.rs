//! Messages of the ASUS "Aura" USB controller. Protocol facts come from
//! OpenRGB's source.
//!
//! The controller drives several channels: one or more for the lights on the
//! board and its 12 V RGB headers, and one for each addressable header.

use rgb_core::{Effect, Error, Lighting, Result, Rgb};

/// Length of every report, in both directions.
pub const LEN: usize = 65;
pub type Report = [u8; LEN];
pub const REPORT_ID: u8 = 0xEC;

pub const FIRMWARE: u8 = 0x82;
pub const FIRMWARE_REPLY: u8 = 0x02;
pub const CONFIG: u8 = 0xB0;
pub const CONFIG_REPLY: u8 = 0x30;
const SELECT_CHANNEL: u8 = 0x31;
const DESCRIBE_CHANNEL: u8 = 0xB1;
const EFFECT: u8 = 0x35;
const COLORS: u8 = 0x36;
const COMMIT: u8 = 0x3F;

const MAX_CHANNELS: u8 = 16;
/// Every effect number [`set`] uses.
const MODES: [u8; 5] = [1, 2, 3, 5, 6];
/// The colour message selects LEDs with a 16-bit mask.
const MAX_LEDS: usize = 16;
const MAX_HEADERS: usize = 8;

const ARGB_NAMES: [&str; MAX_HEADERS] = [
    "argb1", "argb2", "argb3", "argb4", "argb5", "argb6", "argb7", "argb8",
];

pub const EFFECTS: &[Effect] = &[
    Effect::Static,
    Effect::Breathing,
    Effect::Flashing,
    Effect::RainbowWave,
];

pub fn message(command: u8, args: &[u8]) -> Report {
    let mut report = [0; LEN];
    report[0] = REPORT_ID;
    report[1] = command;
    report[2..2 + args.len()].copy_from_slice(args);
    report
}

/// Selects the older addressable protocol, which every firmware understands.
pub fn gen1() -> Report {
    message(0x52, &[0x53, 0x00, 0x01])
}

pub fn commit() -> Report {
    message(COMMIT, &[0x55])
}

/// Whether a message only asks for information.
pub fn is_question(report: &Report) -> bool {
    let channel = report[2];
    [FIRMWARE, CONFIG, DESCRIBE_CHANNEL]
        .iter()
        .any(|c| *report == message(*c, &[]))
        || (channel < MAX_CHANNELS && *report == message(SELECT_CHANNEL, &[channel]))
}

/// Whether a message is a lighting change this program knows to be harmless:
/// a known effect or colour on LEDs the board has, or a save that was asked for.
/// The "shutdown effect" bytes must stay zero.
pub fn is_safe_change(report: &Report, channels: &[Channel], save: bool) -> bool {
    match report[1] {
        EFFECT => {
            let [channel, mode] = [report[2], report[5]];
            channels.iter().any(|c| c.effects.contains(&channel))
                && MODES.contains(&mode)
                && *report == message(EFFECT, &[channel, 0, 0, mode])
        }
        COLORS => {
            let mask = u16::from_be_bytes([report[2], report[3]]);
            let present = channels.iter().fold(0, |all, c| all | c.mask());
            mask != 0
                && mask & !present == 0
                && report[0] == REPORT_ID
                && report[4] == 0
                // Colour bytes only for the selected LEDs.
                && report.iter().enumerate().skip(5).all(|(at, byte)| {
                    let led = (at - 5) / 3;
                    *byte == 0 || (led < MAX_LEDS && mask & (1 << led) != 0)
                })
        }
        COMMIT => save && *report == commit(),
        _ => *report == gen1(),
    }
}

/// One part of the board that can be set on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub id: &'static str,
    /// Numbers used in the effect message. The board's own lights can be spread
    /// over several, and each has to be told the effect.
    effects: Vec<u8>,
    /// Position of the first LED in the colour message.
    start: usize,
    leds: usize,
}

impl Channel {
    /// Which LEDs of the colour message belong to this channel.
    fn mask(&self) -> u16 {
        (((1u32 << self.leds) - 1) << self.start) as u16
    }
}

/// Effect channels and their types, as the controller describes them.
pub fn channel_info(
    mut ask: impl FnMut(&Report, &Report) -> Result<Option<Report>>,
) -> Result<Vec<(u8, u8)>> {
    let mut found = Vec::new();
    for channel in 0..MAX_CHANNELS {
        let select = message(SELECT_CHANNEL, &[channel]);
        let Some(reply) = ask(&select, &message(DESCRIBE_CHANNEL, &[]))? else {
            break;
        };
        // A type of 0 marks the end of the list.
        if reply[1] != SELECT_CHANNEL || reply[2] != channel || reply[3] == 0 {
            break;
        }
        found.push((channel, reply[3]));
    }
    Ok(found)
}

/// Works out the channels from the configuration reply and, if the controller
/// gives it, the channel information.
pub fn channels(firmware: &str, config: &Report, info: &[(u8, u8)]) -> Result<Vec<Channel>> {
    let table = &config[4..];
    let headers = usize::from(table[0x02]);
    let board_leds = usize::from(table[0x1B]);
    if headers > MAX_HEADERS || board_leds + headers > MAX_LEDS {
        return Err(Error::Protocol(format!(
            "implausible layout: {board_leds} board LEDs, {headers} addressable headers"
        )));
    }

    // The high half of a type says what the channel drives, the low half which
    // addressable header it is.
    let fixed: Vec<u8> = info
        .iter()
        .filter(|(_, t)| t & 0xF0 == 0x10)
        .map(|(c, _)| *c)
        .collect();
    let argb: Option<Vec<u8>> = (0..headers)
        .map(|n| {
            info.iter()
                .find(|(_, t)| t & 0xF0 == 0x20 && usize::from(t & 0x0F) == n)
                .map(|(c, _)| *c)
        })
        .collect();
    let reported = argb.filter(|_| !info.is_empty() && (board_leds == 0 || !fixed.is_empty()));

    let (board, argb) = match reported {
        Some(argb) => (fixed, argb),
        // Without it: these firmwares number the addressable headers from 0,
        // all others number the board's own lights first.
        None if firmware.starts_with("AULA3-AR32") => {
            (vec![headers as u8], (0..headers as u8).collect())
        }
        None => {
            let first = u8::from(board_leds > 0);
            (vec![0], (first..first + headers as u8).collect())
        }
    };

    let mut all = Vec::new();
    if board_leds > 0 {
        all.push(Channel {
            id: "onboard",
            effects: board,
            start: 0,
            leds: board_leds,
        });
    }
    all.extend(argb.into_iter().enumerate().map(|(n, effect)| Channel {
        id: ARGB_NAMES[n],
        effects: vec![effect],
        start: board_leds + n,
        leds: 1,
    }));
    Ok(all)
}

/// The messages that put `lighting` on one channel.
///
/// The controller has no speed setting, and no second colour. Brightness is
/// applied by dimming the colour, so it needs one.
pub fn set(channel: &Channel, lighting: &Lighting) -> Result<Vec<Report>> {
    let name = lighting.effect.name();
    let (mode, color) = match (lighting.effect, lighting.color) {
        (Effect::Static, Some(c)) => (1, Some(c)),
        (Effect::Breathing, Some(c)) => (2, Some(c)),
        (Effect::Flashing, Some(c)) => (3, Some(c)),
        // Breathing through all colours.
        (Effect::Breathing, None) => (6, None),
        (Effect::RainbowWave, _) => (5, None),
        (Effect::Static | Effect::Flashing, None) => {
            return Err(Error::Unsupported(format!("{name} needs a colour here")));
        }
        _ => {
            return Err(Error::Unsupported(format!(
                "this board cannot show '{name}'; use static, breathing, flashing or rainbow-wave"
            )));
        }
    };
    let mut reports: Vec<Report> = channel
        .effects
        .iter()
        .map(|effect| message(EFFECT, &[*effect, 0, 0, mode]))
        .collect();
    let Some(color) = color else {
        if lighting.brightness < 100 {
            return Err(Error::Unsupported(
                "this board cannot dim its built-in colours; use brightness 100".into(),
            ));
        }
        return Ok(reports);
    };

    let Rgb { r, g, b } = color;
    let percent = u16::from(lighting.brightness.min(100));
    let rgb = [r, g, b].map(|v| (u16::from(v) * percent / 100) as u8);
    let [high, low] = channel.mask().to_be_bytes();
    let mut colors = message(COLORS, &[high, low, 0]);
    for led in channel.start..channel.start + channel.leds {
        colors[5 + 3 * led..8 + 3 * led].copy_from_slice(&rgb);
    }
    reports.push(colors);
    Ok(reports)
}
