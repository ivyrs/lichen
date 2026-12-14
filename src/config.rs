//! `/etc/lichen/config.toml` (or `--config <path>`). GPUI-free.
//!
//! Every key is optional: a missing file, table or key means the default,
//! so lichen runs without any configuration. Unknown keys are errors, so a
//! typo is reported instead of silently ignored.

use crate::theme::{MONO_FONT, SANS_FONT, Theme};
use serde::Deserialize;
use std::fmt;
use std::path::{Path, PathBuf};
use std::{fs, io};

/// Where the system-wide config lives when `--config` is not given.
pub const DEFAULT_PATH: &str = "/etc/lichen/config.toml";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Login {
    /// Username filled in at start; the password prompt opens straight away.
    pub user: Option<String>,
    /// Session selected at start, by desktop entry id (`niri`) or name.
    pub session: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sessions {
    /// Directories holding `*.desktop` session entries, searched in order.
    /// Empty means `wayland-sessions` under each `$XDG_DATA_DIRS` entry.
    pub directories: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Generated fractal-noise clouds.
    Blobs,
    /// Generated flow lines.
    #[default]
    Flow,
    /// A random picture from `directory`.
    Photos,
    /// No wallpaper: the plain canvas colour.
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    /// The canvas and the accent.
    #[default]
    Duotone,
    /// The theme's whole dither ramp.
    Ramp,
}

/// The `[wallpaper]` table: bark's keys, minus `interval` (a greeter does
/// not live long enough to change wallpapers).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Wallpaper {
    pub source: Source,
    /// Where `photos` looks. The greeter cannot read anyone's home, so this
    /// should be a system directory.
    pub directory: Option<PathBuf>,
    /// Cell size in logical pixels.
    pub cell: u32,
    pub palette: Palette,
    /// Added to the field after contrast, `-1.0..=1.0`.
    pub brightness: f32,
    /// Multiplies the field's distance from mid-grey.
    pub contrast: f32,
    /// Roughly how many large features span the longer side.
    pub scale: f32,
    /// Cells per minute the generated wallpaper drifts; 0 keeps it still.
    pub drift: f32,
    /// Frames a second while drifting.
    pub steps: u32,
    /// How much the noise octaves drift apart, so shapes change as they move.
    pub morph: f32,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            source: Source::default(),
            directory: None,
            cell: 4,
            palette: Palette::default(),
            brightness: -0.45,
            contrast: 0.5,
            scale: 3.0,
            drift: 30.0,
            steps: 6,
            morph: 0.3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fonts {
    /// Headings and names.
    pub sans: String,
    /// Everything else, as in bark's bar.
    pub mono: String,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            sans: SANS_FONT.to_owned(),
            mono: MONO_FONT.to_owned(),
        }
    }
}

/// `strftime` formats, as understood by `jiff`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clock {
    pub time: String,
    pub date: String,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            time: "%H:%M".to_owned(),
            date: "%a %-d %b".to_owned(),
        }
    }
}

/// Commands behind the power buttons, run without a shell.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Power {
    pub reboot: Vec<String>,
    pub shutdown: Vec<String>,
}

impl Default for Power {
    fn default() -> Self {
        Self {
            reboot: vec!["systemctl".to_owned(), "reboot".to_owned()],
            shutdown: vec!["systemctl".to_owned(), "poweroff".to_owned()],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub login: Login,
    pub sessions: Sessions,
    pub wallpaper: Wallpaper,
    pub fonts: Fonts,
    pub clock: Clock,
    pub theme: Theme,
    pub power: Power,
}

/// Why a config could not be used.
#[derive(Debug)]
pub enum Error {
    Read(PathBuf, io::Error),
    Parse(PathBuf, String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(path, error) => write!(f, "reading {}: {error}", path.display()),
            Self::Parse(path, error) => write!(f, "in {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

/// Largest wallpaper cell, in logical pixels.
const MAX_CELL: u32 = 256;
/// Most frames a second a drifting wallpaper renders.
const MAX_STEPS: u32 = 30;
/// Largest `morph`, and fastest `drift` in cells a minute.
const MAX_MORPH: f32 = 2.0;
const MAX_DRIFT: f32 = 600.0;

/// Parses a config and pulls out-of-range values back into range, as bark
/// does. Clock formats that `jiff` cannot use are errors.
pub fn parse(text: &str) -> Result<Config, String> {
    let mut config: Config = toml::from_str(text).map_err(|error| error.to_string())?;

    let default = Wallpaper::default();
    // `clamp` passes NaN through, and infinity is no better a setting.
    let finite_or = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };
    let wallpaper = &mut config.wallpaper;
    wallpaper.cell = wallpaper.cell.clamp(1, MAX_CELL);
    wallpaper.steps = wallpaper.steps.clamp(1, MAX_STEPS);
    wallpaper.morph = finite_or(wallpaper.morph, default.morph).clamp(0.0, MAX_MORPH);
    wallpaper.drift = finite_or(wallpaper.drift, default.drift).clamp(0.0, MAX_DRIFT);
    wallpaper.brightness = finite_or(wallpaper.brightness, default.brightness).clamp(-1.0, 1.0);
    wallpaper.contrast = finite_or(wallpaper.contrast, default.contrast).max(0.0);
    wallpaper.scale = finite_or(wallpaper.scale, default.scale).max(0.01);

    for format in [&config.clock.time, &config.clock.date] {
        crate::clock::check(format).map_err(|error| format!("clock format {format:?}: {error}"))?;
    }
    Ok(config)
}

/// The config at `path`; the defaults when the file does not exist.
pub fn load(path: &Path) -> Result<Config, Error> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|error| Error::Parse(path.to_owned(), error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(Error::Read(path.to_owned(), error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_defaults() -> Result<(), String> {
        let config = parse("")?;
        assert_eq!(config, Config::default());
        assert_eq!(config.login, Login::default());
        assert_eq!(config.wallpaper.source, Source::Flow);
        assert_eq!(config.wallpaper.palette, Palette::Duotone);
        assert_eq!(config.wallpaper.cell, 4);
        assert!((config.wallpaper.brightness + 0.45).abs() < 1e-6);
        assert!((config.wallpaper.contrast - 0.5).abs() < 1e-6);
        assert!((config.wallpaper.drift - 30.0).abs() < 1e-6);
        assert_eq!(config.fonts.sans, "Aporetic Sans");
        assert_eq!(config.fonts.mono, "Aporetic Sans Mono");
        assert_eq!(config.clock.time, "%H:%M");
        assert_eq!(config.theme, Theme::default());
        assert_eq!(config.power.shutdown, ["systemctl", "poweroff"]);
        Ok(())
    }

    #[test]
    fn full_example() -> Result<(), String> {
        let config = parse(
            r##"
            [login]
            user = "ivy"
            session = "niri"

            [sessions]
            directories = ["/run/current-system/sw/share/wayland-sessions"]

            [wallpaper]
            source = "blobs"
            palette = "ramp"
            brightness = -0.3
            contrast = 0.7
            scale = 2.0
            drift = 12.0
            morph = 0.5
            cell = 3

            [fonts]
            sans = "Inter"
            mono = "Iosevka"

            [clock]
            time = "%I:%M %p"
            date = "%Y-%m-%d"

            [theme]
            accent = "#88c0d0"
            ramp = ["#000000", "#ffffff"]

            [power]
            reboot = ["loginctl", "reboot"]
            "##,
        )?;

        assert_eq!(config.login.user.as_deref(), Some("ivy"));
        assert_eq!(config.login.session.as_deref(), Some("niri"));
        assert_eq!(
            config.sessions.directories,
            [PathBuf::from(
                "/run/current-system/sw/share/wayland-sessions"
            )]
        );
        assert_eq!(config.wallpaper.source, Source::Blobs);
        assert_eq!(config.wallpaper.palette, Palette::Ramp);
        assert_eq!(config.wallpaper.cell, 3);
        assert!((config.wallpaper.morph - 0.5).abs() < 1e-6);
        assert_eq!(config.fonts.mono, "Iosevka");
        assert_eq!(config.clock.date, "%Y-%m-%d");
        assert_eq!(config.theme.accent, 0x0088_c0d0);
        assert_eq!(config.theme.canvas, Theme::default().canvas);
        assert_eq!(config.theme.ramp, [0, 0x00ff_ffff]);
        assert_eq!(config.power.reboot, ["loginctl", "reboot"]);
        assert_eq!(config.power.shutdown, Power::default().shutdown);
        Ok(())
    }

    #[test]
    fn out_of_range_wallpaper_values_are_clamped() -> Result<(), String> {
        let config = parse(
            "[wallpaper]\ncell = 0\nsteps = 99\nmorph = 5.0\ndrift = -3.0\nbrightness = 4.0\n",
        )?;
        assert_eq!(config.wallpaper.cell, 1);
        assert_eq!(config.wallpaper.steps, 30);
        assert!((config.wallpaper.morph - 2.0).abs() < 1e-6);
        assert!(config.wallpaper.drift.abs() < 1e-6);
        assert!((config.wallpaper.brightness - 1.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn non_finite_values_fall_back_to_defaults() -> Result<(), String> {
        let config = parse("[wallpaper]\ndrift = nan\nmorph = inf\ncontrast = nan\n")?;
        assert_eq!(config.wallpaper, Wallpaper::default());
        Ok(())
    }

    #[test]
    fn mistakes_are_errors() {
        assert!(parse("[login]\nusr = \"ivy\"\n").is_err_and(|e| e.contains("usr")));
        assert!(parse("[wallpaper]\nsource = \"video\"\n").is_err());
        assert!(parse("[wallpaper]\ninterval = 60\n").is_err());
        assert!(parse("[theme]\naccent = \"purple\"\n").is_err_and(|e| e.contains("purple")));
        assert!(parse("[theme]\nramp = [\"#000000\"]\n").is_err());
        assert!(parse("[clock]\ntime = \"%!\"\n").is_err());
    }

    #[test]
    fn missing_file_is_defaults() -> Result<(), Error> {
        let config = load(Path::new("/nonexistent/lichen/config.toml"))?;
        assert_eq!(config, Config::default());
        Ok(())
    }
}
