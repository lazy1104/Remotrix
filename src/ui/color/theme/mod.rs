//! Theme system: colour tokens, accent-based palette generation, and the
//! `iced::Theme` factory used by every page.
//!
//! All colours flow from a single accent string in `Settings.theme_color`;
//! [`build_iced`] derives a light and dark palette from it via
//! [`crate::ui::color::hct`]. Component styling rules live in the [`style`]
//! submodule.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use iced::futures::StreamExt;
use iced::theme::Palette;
use iced::{Color, Font, Theme};

use crate::ui::dims;

pub mod style;
pub mod system;
pub use system::*;

/// User-facing choice for the colour scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
    #[default]
    System,
}

/// Translucent black used as a scrim behind dialogs and dropdowns.
pub const OVERLAY: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.55,
};

/// Corner radius used by task cards and large surfaces.
pub const RADIUS_CARD: f32 = 8.0;
/// Corner radius for primary buttons.
pub const RADIUS_BUTTON: f32 = 6.0;
/// Corner radius for pill-shaped indicators (filter, tags, toast close).
pub const RADIUS_PILL: f32 = 40.0;
/// Corner radius for progress bars and toast progress.
pub const RADIUS_PROGRESS: f32 = 4.0;
/// Corner radius for the sidebar/active-pill nav highlight.
pub const RADIUS_NAV: f32 = 20.0;

/// Padding applied by [`input_layout`] to standalone text inputs.
pub const INPUT_PADDING: iced::Padding = iced::Padding::new(8.0);
/// Padding applied by [`grouped_input_layout`] to grouped inputs.
pub const INPUT_PADDING_GROUPED: iced::Padding = iced::Padding {
    top: 0.0,
    right: 10.0,
    bottom: 0.0,
    left: 10.0,
};

/// Apply the app-standard padding and font size to a standalone
/// `TextInput`.
pub fn input_layout<'a, Message: Clone>(
    input: iced::widget::TextInput<'a, Message>,
) -> iced::widget::TextInput<'a, Message> {
    input.padding(INPUT_PADDING).size(dims::FONT_MEDIUM)
}

/// Apply the app-standard padding and font size to a grouped
/// `TextInput` (a row inside a path picker / number stepper).
pub fn grouped_input_layout<'a, Message: Clone>(
    input: iced::widget::TextInput<'a, Message>,
) -> iced::widget::TextInput<'a, Message> {
    input.padding(INPUT_PADDING_GROUPED).size(dims::FONT_MEDIUM)
}

/// Apply the app-standard padding and font size to a `TextEditor`
/// (multi-line URL box).
///
/// `WordOrGlyph` is required because the default `Word` strategy never breaks
/// a single token that is wider than the widget, so long URLs / tracker
/// addresses would overflow horizontally instead of wrapping.
pub fn editor_layout<'a, H, Message>(
    editor: iced::widget::TextEditor<'a, H, Message>,
) -> iced::widget::TextEditor<'a, H, Message>
where
    H: iced::advanced::text::Highlighter,
{
    editor
        .padding(INPUT_PADDING)
        .size(dims::FONT_MEDIUM)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
}

/// Default accent colour (`#5865F2`) used for first-launch themes.
pub const DEFAULT_THEME_COLOR: Color = Color::from_rgb8(0x58, 0x65, 0xF2);

const MIN_SEP: f64 = 25.0;

/// Build an [`iced::Theme`] from an accent colour and a dark/light flag,
/// deriving background, text, primary, danger, success and warning tones
/// via the HCT ramps in [`crate::ui::color::hct`].
pub fn build_iced(color: Color, dark: bool) -> iced::Theme {
    let seed = super::hct::Hct::from_rgb(color);
    let h = seed.hue;
    let c = seed.chroma;

    let error_h = super::hct::push_hue_away(25.0, h, MIN_SEP);
    let success_h = super::hct::push_hue_away(140.0, h, MIN_SEP);
    let warning_h = super::hct::push_hue_away(60.0, h, MIN_SEP);

    let (bg, text, primary_tone, danger_tone, success_tone, warning_tone) = if dark {
        (10.0, 90.0, 80.0, 80.0, 65.0, 70.0)
    } else {
        (98.0, 10.0, 40.0, 40.0, 35.0, 45.0)
    };

    let palette = Palette {
        background: super::hct::ramp(h, c * 0.10, bg),
        text: super::hct::ramp(h, c * 0.10, text),
        primary: super::hct::ramp(h, c, primary_tone),
        danger: super::hct::ramp(error_h, 84.0, danger_tone),
        success: super::hct::ramp(success_h, 70.0, success_tone),
        warning: super::hct::ramp(warning_h, 80.0, warning_tone),
    };
    iced::Theme::custom("remotrix", palette)
}

/// Format an [`iced::Color`] as `"#RRGGBBAA"`. Out-of-range components are
/// clamped before rounding.
pub fn color_to_hex(c: Color) -> String {
    let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02X}{:02X}{:02X}{:02X}",
        to(c.r),
        to(c.g),
        to(c.b),
        to(c.a)
    )
}

/// Parse a `"#RRGGBB"` (6 hex digits) or `"#RRGGBBAA"` (8 hex digits)
/// case-insensitive string into an [`iced::Color`]. Returns `None` for
/// any other shape; a 6-digit value gets `alpha = 1.0`.
pub fn color_from_hex(s: &str) -> Option<Color> {
    let h = s.trim().strip_prefix('#')?;
    if !h.is_ascii() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b, a) = match h.len() {
        6 => (
            u8::from_str_radix(&h[0..2], 16).ok()?,
            u8::from_str_radix(&h[2..4], 16).ok()?,
            u8::from_str_radix(&h[4..6], 16).ok()?,
            0xFF,
        ),
        8 => (
            u8::from_str_radix(&h[0..2], 16).ok()?,
            u8::from_str_radix(&h[2..4], 16).ok()?,
            u8::from_str_radix(&h[4..6], 16).ok()?,
            u8::from_str_radix(&h[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    Some(Color::from_rgba8(r, g, b, a as f32 / 255.0))
}

/// Parse `hex` as an accent color, falling back to
/// [`DEFAULT_THEME_COLOR`] on any parse error so a typo in settings can
/// never crash the UI.
pub fn accent_color(hex: &str) -> Color {
    color_from_hex(hex).unwrap_or(DEFAULT_THEME_COLOR)
}

/// Curated accent swatches exposed in the theme picker, paired with
/// their display name.
pub static CANDIDATE_COLORS: &[(Color, &str)] = &[
    (DEFAULT_THEME_COLOR, "Blue"),
    (Color::from_rgb8(0x63, 0x66, 0xF1), "Indigo"),
    (Color::from_rgb8(0xA8, 0x55, 0xF7), "Purple"),
    (Color::from_rgb8(0xEC, 0x48, 0x99), "Pink"),
    (Color::from_rgb8(0xEF, 0x44, 0x44), "Red"),
    (Color::from_rgb8(0xF9, 0x73, 0x16), "Orange"),
    (Color::from_rgb8(0xF5, 0x9E, 0x0B), "Amber"),
    (Color::from_rgb8(0x84, 0xCC, 0x16), "Lime"),
    (Color::from_rgb8(0x22, 0xC5, 0x5E), "Green"),
    (Color::from_rgb8(0x14, 0xB8, 0xA6), "Teal"),
    (Color::from_rgb8(0x0E, 0xA5, 0xE9), "Cyan"),
];

/// Borrow the [`CANDIDATE_COLORS`] table as `(Color, &str)` pairs for
/// widgets that want stable `'static` names.
pub fn candidate_colors() -> &'static [(Color, &'static str)] {
    CANDIDATE_COLORS
}

/// Primary accent colour of `t` (the active primary tone).
pub fn accent(t: &Theme) -> Color {
    t.extended_palette().primary.base.color
}

/// Success-tone colour of `t` (derived from green hue).
pub fn success(t: &Theme) -> Color {
    t.extended_palette().success.base.color
}

/// Warning-tone colour of `t` (amber/yellow hue).
pub fn warning(t: &Theme) -> Color {
    t.extended_palette().warning.base.color
}

/// Danger-tone colour of `t` (red hue, hue-pushed away from accent).
pub fn danger(t: &Theme) -> Color {
    t.extended_palette().danger.base.color
}

/// Alias for [`accent`] — the primary tone of the theme.
pub fn primary(t: &Theme) -> Color {
    t.extended_palette().primary.base.color
}

/// Weak (lower contrast) variant of the primary tone; used by progress
/// bars and chip backgrounds.
pub fn primary_weak(t: &Theme) -> Color {
    t.extended_palette().primary.weak.color
}

/// Colour for the per-task status bar: error/red, success/green,
/// primary-weak for paused and seeding, primary otherwise.
pub fn task_bar_color(t: &Theme, status: crate::task::TaskStatus, is_seeding: bool) -> Color {
    if is_seeding {
        return primary_weak(t);
    }
    match status {
        crate::task::TaskStatus::Paused => primary_weak(t),
        crate::task::TaskStatus::Error => danger(t),
        crate::task::TaskStatus::Completed => success(t),
        _ => primary(t),
    }
}

/// Text colour appropriate for rendering on the background base.
pub fn text_secondary(t: &Theme) -> Color {
    t.extended_palette().background.base.text
}

/// Lighter, lower-contrast variant of [`text_secondary`] used for
/// timestamps, metadata, and disabled labels.
pub fn text_weak(t: &Theme) -> Color {
    let bg = t.extended_palette().background.base.color;
    let txt = t.extended_palette().background.base.text;
    Color::from_rgba(
        txt.r * 0.4 + bg.r * 0.6,
        txt.g * 0.4 + bg.g * 0.6,
        txt.b * 0.4 + bg.b * 0.6,
        1.0,
    )
}

/// Hairline border colour derived from the background tones.
pub fn border_color(t: &Theme) -> Color {
    t.extended_palette().background.strong.color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_from_hex_rgb_6_digits() {
        let c = color_from_hex("#5865F2").unwrap();
        assert_eq!(c.r, 0x58 as f32 / 255.0);
        assert_eq!(c.g, 0x65 as f32 / 255.0);
        assert_eq!(c.b, 0xF2 as f32 / 255.0);
        assert_eq!(c.a, 1.0);
    }

    #[test]
    fn color_from_hex_rgba_8_digits() {
        let c = color_from_hex("#FF00AA80").unwrap();
        assert_eq!(c.r, 1.0);
        assert_eq!(c.g, 0.0);
        assert_eq!(c.b, 0xAA as f32 / 255.0);
        assert!((c.a - 0x80 as f32 / 255.0).abs() < f32::EPSILON);
    }

    #[test]
    fn color_from_hex_case_insensitive() {
        let a = color_from_hex("#ff00aa").unwrap();
        let b = color_from_hex("#FF00AA").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn color_from_hex_trims_whitespace() {
        let c = color_from_hex("  #ABCDEF  ").unwrap();
        assert_eq!(c.r, 0xAB as f32 / 255.0);
    }

    #[test]
    fn color_from_hex_rejects_invalid() {
        assert!(color_from_hex("5865F2").is_none());
        assert!(color_from_hex("#12345").is_none());
        assert!(color_from_hex("#1234567").is_none());
        assert!(color_from_hex("#GG0000").is_none());
    }

    #[test]
    fn color_to_hex_outputs_nine_chars() {
        let s = color_to_hex(Color::from_rgb8(0x58, 0x65, 0xF2));
        assert_eq!(s, "#5865F2FF");
    }

    #[test]
    fn color_round_trip_rgb() {
        let c = Color::from_rgb8(0x12, 0x34, 0x56);
        let s = color_to_hex(c);
        assert_eq!(color_from_hex(&s).unwrap(), c);
    }

    #[test]
    fn color_round_trip_rgba() {
        let c = Color::from_rgba8(0x12, 0x34, 0x56, 0.5);
        let s = color_to_hex(c);
        let parsed = color_from_hex(&s).unwrap();
        assert_eq!(parsed.r, c.r);
        assert_eq!(parsed.g, c.g);
        assert_eq!(parsed.b, c.b);
        assert!((parsed.a - c.a).abs() < 0.005);
    }
}
