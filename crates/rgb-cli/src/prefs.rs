//! What the user chose for each temperature sensor, kept between runs.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rgb_core::{Error, Result, Rgb};

/// Three levels: below `limits[0]`, below `limits[1]`, and everything above.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub limits: [i16; 2],
    pub colors: [Rgb; 3],
}

impl Default for Levels {
    fn default() -> Self {
        Levels {
            limits: [40, 60],
            colors: [
                Rgb::new(0, 255, 0),
                Rgb::new(255, 255, 0),
                Rgb::new(255, 0, 0),
            ],
        }
    }
}

impl Levels {
    pub fn color(&self, celsius: f32) -> Rgb {
        let level = self
            .limits
            .iter()
            .filter(|l| celsius >= f32::from(**l))
            .count();
        self.colors[level]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pref {
    pub hidden: bool,
    pub levels: Levels,
}

/// One line per sensor that differs from the defaults, tab-separated:
/// `shown|hidden  limit limit  colour colour colour  sensor id`
#[derive(Default)]
pub struct Prefs {
    /// `None` keeps everything in memory only.
    path: Option<PathBuf>,
    sensors: BTreeMap<String, Pref>,
}

impl Prefs {
    /// Uses `%RGB_CONFIG%` if set, else `%APPDATA%\rgb\temperatures.txt`.
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("RGB_CONFIG")
            .map(PathBuf::from)
            .or_else(|| {
                Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"rgb\temperatures.txt"))
            })
    }

    /// A missing file means defaults. An unreadable one is an error, so that it
    /// is not overwritten by accident.
    pub fn load(path: PathBuf) -> Result<Self> {
        let text = match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            other => other?,
        };
        let mut sensors = BTreeMap::new();
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.is_empty()) {
            let (id, pref) = parse(line).ok_or_else(|| {
                Error::Invalid(format!("{} line {} is not valid", path.display(), n + 1))
            })?;
            sensors.insert(id, pref);
        }
        Ok(Prefs {
            path: Some(path),
            sensors,
        })
    }

    pub fn get(&self, id: &str) -> Pref {
        self.sensors.get(id).copied().unwrap_or_default()
    }

    /// Changes one sensor and writes the file.
    pub fn set(&mut self, id: &str, pref: Pref) -> Result<()> {
        if pref == Pref::default() {
            self.sensors.remove(id);
        } else {
            self.sensors.insert(id.into(), pref);
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text: String = self.sensors.iter().map(|(id, p)| line(id, p)).collect();
        Ok(std::fs::write(path, text)?)
    }
}

fn line(id: &str, pref: &Pref) -> String {
    let shown = if pref.hidden { "hidden" } else { "shown" };
    let Levels {
        limits: [a, b],
        colors: [x, y, z],
    } = pref.levels;
    format!("{shown}\t{a}\t{b}\t{x}\t{y}\t{z}\t{id}\n")
}

fn parse(line: &str) -> Option<(String, Pref)> {
    let mut parts = line.splitn(7, '\t');
    let mut next = || parts.next();
    let hidden = match next()? {
        "hidden" => true,
        "shown" => false,
        _ => return None,
    };
    let limits = [next()?.parse().ok()?, next()?.parse().ok()?];
    let colors = [
        next()?.parse().ok()?,
        next()?.parse().ok()?,
        next()?.parse().ok()?,
    ];
    let levels = Levels { limits, colors };
    Some((next()?.into(), Pref { hidden, levels }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_levels_are_green_yellow_red() {
        let at = |t| color_name(Levels::default().color(t));
        assert_eq!([at(-5.0), at(39.9)], ["green"; 2]);
        assert_eq!([at(40.0), at(59.9)], ["yellow"; 2]);
        assert_eq!([at(60.0), at(110.0)], ["red"; 2]);
    }

    fn color_name(c: Rgb) -> &'static str {
        Rgb::NAMED.iter().find(|(_, n)| *n == c).unwrap().0
    }

    #[test]
    fn choices_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("rgb-prefs-{}", std::process::id()));
        let path = dir.join("sub").join("t.txt");
        let mut prefs = Prefs::load(path.clone()).unwrap();
        let custom = Pref {
            hidden: true,
            levels: Levels {
                limits: [-5, 85],
                ..Default::default()
            },
        };
        prefs.set("disk/A b/1", custom).unwrap();
        prefs.set("gpu", custom).unwrap();
        prefs.set("gpu", Pref::default()).unwrap();

        let again = Prefs::load(path.clone()).unwrap();
        assert_eq!(again.get("disk/A b/1"), custom);
        assert_eq!(again.get("gpu"), Pref::default());
        assert_eq!(again.sensors.len(), 1);

        std::fs::write(&path, "nonsense\n").unwrap();
        assert!(Prefs::load(path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
