//! Solai Dusk, bark's dark palette, as a configurable theme.
//!
//! Colours are `0xRRGGBB` values for `gpui::rgb`. The defaults are bark's
//! `theme.rs` constants, so an unconfigured lichen matches the shell.

use serde::{Deserialize, Deserializer, de};

pub const CANVAS: u32 = 0x0014_1316;
pub const PANEL: u32 = 0x0025_2427;
pub const RAISED: u32 = 0x0037_3639;
/// Quiet hairline for internal rules and dividers (~12% contrast on canvas).
pub const HAIRLINE: u32 = 0x002c_2b2f;
pub const BORDER: u32 = 0x004a_494c;
pub const STRONG: u32 = 0x0088_878a;
pub const TEXT: u32 = 0x00cb_cace;
pub const EMPHASIS: u32 = 0x00e3_e2e6;
pub const MUTED: u32 = 0x009e_9da0;
pub const ACCENT: u32 = 0x00a1_94d8;
pub const HIGHLIGHT: u32 = 0x00e7_daff;
pub const DANGER: u32 = 0x00ff_9285;

/// Levels used by ordered dithering, darkest first: the canvas, three
/// accent-tinted steps, the accent, and its highlight.
pub const DITHER_RAMP: [u32; 6] = [
    0x0014_1316,
    0x0025_222d,
    0x0048_4359,
    0x005a_5477,
    0x00a1_94d8,
    0x00e7_daff,
];

pub const SANS_FONT: &str = "Aporetic Sans";
pub const MONO_FONT: &str = "Aporetic Sans Mono";

/// The `[theme]` table: every colour the greeter draws with. Each key is
/// optional and takes a `"#rrggbb"` string.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    #[serde(deserialize_with = "colour")]
    pub canvas: u32,
    #[serde(deserialize_with = "colour")]
    pub panel: u32,
    #[serde(deserialize_with = "colour")]
    pub raised: u32,
    #[serde(deserialize_with = "colour")]
    pub hairline: u32,
    #[serde(deserialize_with = "colour")]
    pub border: u32,
    #[serde(deserialize_with = "colour")]
    pub strong: u32,
    #[serde(deserialize_with = "colour")]
    pub text: u32,
    #[serde(deserialize_with = "colour")]
    pub emphasis: u32,
    #[serde(deserialize_with = "colour")]
    pub muted: u32,
    #[serde(deserialize_with = "colour")]
    pub accent: u32,
    #[serde(deserialize_with = "colour")]
    pub highlight: u32,
    #[serde(deserialize_with = "colour")]
    pub danger: u32,
    /// The dither ramp used by the `ramp` wallpaper palette, darkest first.
    #[serde(deserialize_with = "ramp")]
    pub ramp: Vec<u32>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            canvas: CANVAS,
            panel: PANEL,
            raised: RAISED,
            hairline: HAIRLINE,
            border: BORDER,
            strong: STRONG,
            text: TEXT,
            emphasis: EMPHASIS,
            muted: MUTED,
            accent: ACCENT,
            highlight: HIGHLIGHT,
            danger: DANGER,
            ramp: DITHER_RAMP.to_vec(),
        }
    }
}

/// Parses `#rrggbb` (the `#` is optional) into `0xRRGGBB`.
pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

fn colour<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse_hex(&text).ok_or_else(|| de::Error::custom(format!("{text:?} is not a #rrggbb colour")))
}

fn ramp<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u32>, D::Error> {
    let texts = Vec::<String>::deserialize(deserializer)?;
    if texts.len() < 2 {
        return Err(de::Error::custom("a ramp needs at least two colours"));
    }
    texts
        .iter()
        .map(|text| {
            parse_hex(text)
                .ok_or_else(|| de::Error::custom(format!("{text:?} is not a #rrggbb colour")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colours() {
        assert_eq!(parse_hex("#a194d8"), Some(ACCENT));
        assert_eq!(parse_hex("A194D8"), Some(ACCENT));
        assert_eq!(parse_hex("#a194d"), None);
        assert_eq!(parse_hex("#a194dz"), None);
        assert_eq!(parse_hex("#+194d8"), None);
    }

    #[test]
    fn default_is_solai_dusk() {
        let theme = Theme::default();
        assert_eq!(theme.canvas, 0x0014_1316);
        assert_eq!(theme.accent, 0x00a1_94d8);
        assert_eq!(theme.danger, 0x00ff_9285);
        assert_eq!(theme.ramp.first(), Some(&theme.canvas));
        assert_eq!(theme.ramp.last(), Some(&theme.highlight));
    }
}
