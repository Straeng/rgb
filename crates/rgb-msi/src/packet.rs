//! The 185-byte "Mystic Light" configuration report (ID 0x52).
//!
//! The report holds every zone at once. We always start from the board's
//! current report and change only the bytes we understand.

use rgb_core::{Effect, Error, Lighting, Result, Rgb, Speed};

pub const LEN: usize = 185;
pub const REPORT_ID: u8 = 0x52;
const SAVE: usize = LEN - 1;

// Offsets within a zone block.
const EFFECT: usize = 0;
const COLOR: usize = 1;
/// Bits 0-1 speed, bits 2-6 brightness (0-10), bit 7 (onboard) syncs JRGB.
const LEVELS: usize = 4;
const COLOR2: usize = 5;
/// Bit 7 selects custom colours; in the onboard zone the low bits make other
/// zones follow it.
const FLAGS: usize = 8;

const CUSTOM_COLOR: u8 = 1 << 7;
const SYNC_ONBOARD: u8 = 1 << 0;

const ONBOARD: usize = 74;
/// The individual onboard LEDs, which basic effects have to set one by one.
const ONBOARD_LEDS: [usize; 6] = [84, 94, 104, 114, 124, 64];

pub struct ZoneDef {
    pub id: &'static str,
    offset: usize,
    /// Byte within the onboard zone, and bit, that makes this zone follow it.
    follow: Option<(usize, u8)>,
    /// Animations beyond the basic effects only work by following onboard.
    basic_only: bool,
}

/// Zones of the MPG Z690 CARBON WIFI (MS-7D30).
pub const ZONES_7D30: &[ZoneDef] = &[
    ZoneDef {
        id: "jrainbow1",
        offset: 31,
        follow: Some((FLAGS, 1 << 1)),
        basic_only: false,
    },
    ZoneDef {
        id: "jrainbow2",
        offset: 42,
        follow: Some((FLAGS, 1 << 2)),
        basic_only: false,
    },
    ZoneDef {
        id: "jcorsair",
        offset: 53,
        follow: Some((FLAGS, 1 << 3)),
        basic_only: false,
    },
    ZoneDef {
        id: "jrgb1",
        offset: 1,
        follow: Some((LEVELS, 1 << 7)),
        basic_only: true,
    },
    ZoneDef {
        id: "jpipe1",
        offset: 11,
        follow: Some((FLAGS, 1 << 4)),
        basic_only: true,
    },
    ZoneDef {
        id: "onboard",
        offset: ONBOARD,
        follow: None,
        basic_only: false,
    },
];

fn code(effect: Effect) -> u8 {
    match effect {
        Effect::Static => 1,
        Effect::Breathing => 2,
        Effect::Flashing => 3,
        Effect::DoubleFlashing => 4,
        Effect::Lightning => 5,
        Effect::Meteor => 7,
        Effect::ColorRing => 15,
        Effect::ColorWave => 23,
        Effect::RainbowWave => 26,
        Effect::Fire => 38,
    }
}

/// Effects every zone can run without following the onboard zone.
const BASIC: &[Effect] = &[
    Effect::Static,
    Effect::Breathing,
    Effect::Flashing,
    Effect::DoubleFlashing,
    Effect::Lightning,
];

fn is_basic(effect: Effect) -> bool {
    BASIC.contains(&effect)
}

impl ZoneDef {
    pub fn effects(&self) -> &'static [Effect] {
        if self.basic_only { BASIC } else { Effect::ALL }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Packet([u8; LEN]);

impl Packet {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let bytes: [u8; LEN] = bytes
            .try_into()
            .map_err(|_| Error::Protocol(format!("expected {LEN} bytes, got {}", bytes.len())))?;
        if bytes[0] != REPORT_ID {
            return Err(Error::Protocol(format!(
                "wrong report ID {:#04x}",
                bytes[0]
            )));
        }
        let mut packet = Packet(bytes);
        packet.set_save(false);
        Ok(packet)
    }

    pub fn bytes(&self) -> &[u8; LEN] {
        &self.0
    }

    pub fn set_save(&mut self, save: bool) {
        self.0[SAVE] = save as u8;
    }

    /// Refuses a new report that differs from this one anywhere but in the
    /// lighting of known zones, such as from a damaged or edited backup.
    pub fn check_change(&self, new: &Packet, zones: &[ZoneDef]) -> Result<()> {
        let blocks = || zones.iter().map(|z| z.offset).chain(ONBOARD_LEDS);
        for at in 0..SAVE {
            let mut changed = self.0[at] ^ new.0[at];
            // The board sets this bit by itself after a write.
            if at == 62 {
                changed &= !(1 << 2);
            }
            if changed != 0 && !blocks().any(|start| (start..=start + FLAGS).contains(&at)) {
                return Err(Error::Unsupported(format!(
                    "refused to change byte {at}, which is not a known lighting setting"
                )));
            }
        }
        Ok(())
    }

    pub fn apply(&mut self, zones: &[ZoneDef], changes: &[(&str, Lighting)]) -> Result<()> {
        let onboard_effect = changes
            .iter()
            .find(|(id, _)| *id == "onboard")
            .map(|(_, l)| l.effect);

        for (id, lighting) in changes {
            let zone = zones
                .iter()
                .find(|z| z.id == *id)
                .ok_or_else(|| Error::Invalid(format!("unknown zone '{id}'")))?;
            let follows = zone.basic_only && !is_basic(lighting.effect);
            if follows && onboard_effect != Some(lighting.effect) {
                return Err(Error::Unsupported(format!(
                    "{id} can only show '{}' together with the onboard zone; add 'onboard'",
                    lighting.effect.name()
                )));
            }
            if let Some((byte, bit)) = zone.follow {
                let b = &mut self.0[ONBOARD + byte];
                *b = if follows { *b | bit } else { *b & !bit };
            }
            self.write_zone(zone.offset, lighting);
            if zone.offset == ONBOARD {
                self.0[ONBOARD + FLAGS] |= SYNC_ONBOARD;
                if is_basic(lighting.effect) {
                    for led in ONBOARD_LEDS {
                        self.write_zone(led, lighting);
                    }
                }
            }
        }
        Ok(())
    }

    fn write_zone(&mut self, offset: usize, l: &Lighting) {
        let z = &mut self.0[offset..offset + FLAGS + 1];
        z[EFFECT] = code(l.effect);
        let speed = match l.speed {
            Speed::Low => 0,
            Speed::Medium => 1,
            Speed::High => 2,
        };
        let brightness = l.brightness.min(100).div_ceil(10);
        z[LEVELS] = (z[LEVELS] & 0x80) | (brightness << 2) | speed;
        if let Some(c) = l.color {
            let c2 = l.color2.unwrap_or(c);
            z[COLOR..COLOR + 3].copy_from_slice(&[c.r, c.g, c.b]);
            z[COLOR2..COLOR2 + 3].copy_from_slice(&[c2.r, c2.g, c2.b]);
            z[FLAGS] |= CUSTOM_COLOR;
        } else {
            z[FLAGS] &= !CUSTOM_COLOR;
        }
    }

    /// The settings the zone is showing, or `None` for an effect we have no
    /// name for.
    pub fn lighting(&self, zone: &ZoneDef) -> Option<Lighting> {
        let offset = if self.follows_onboard(zone) {
            ONBOARD
        } else {
            zone.offset
        };
        let z = &self.0[offset..];
        let effect = Effect::ALL
            .iter()
            .copied()
            .find(|e| code(*e) == z[EFFECT])?;
        let color = |at: usize| Rgb::new(z[at], z[at + 1], z[at + 2]);
        let custom = effect == Effect::Static || z[FLAGS] & CUSTOM_COLOR != 0;
        Some(Lighting {
            effect,
            color: custom.then(|| color(COLOR)),
            color2: (custom && color(COLOR2) != color(COLOR)).then(|| color(COLOR2)),
            speed: match z[LEVELS] & 3 {
                0 => Speed::Low,
                1 => Speed::Medium,
                _ => Speed::High,
            },
            brightness: (((z[LEVELS] >> 2) & 0x1f) * 10).min(100),
        })
    }

    fn follows_onboard(&self, zone: &ZoneDef) -> bool {
        zone.follow
            .is_some_and(|(byte, bit)| self.0[ONBOARD + byte] & bit != 0)
    }

    pub fn describe(&self, zone: &ZoneDef) -> String {
        if self.follows_onboard(zone) {
            return "follows onboard".into();
        }
        let Some(l) = self.lighting(zone) else {
            return format!("effect {}", self.0[zone.offset + EFFECT]);
        };
        let colors = match (l.color, l.color2) {
            (Some(a), Some(b)) if l.effect != Effect::Static => format!("{a} {b}"),
            (Some(a), _) => a.to_string(),
            (None, _) => "built-in colours".into(),
        };
        format!("{}, {colors}, {}%", l.effect.name(), l.brightness)
    }
}
