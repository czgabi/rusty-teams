//! Own colours on top of a built-in scheme: which palette fields the user may
//! change, how overrides and the contrast step merge into a palette, and how
//! they are stored. High contrast never takes overrides.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::schemes::{Palette, Shade};

/// Text below this contrast against its ground fails WCAG AA for body text.
pub const MIN_TEXT_CONTRAST: f64 = 4.5;
pub const CONTRAST_MIN: i8 = -3;
pub const CONTRAST_MAX: i8 = 3;
/// Share of the way from a text or border colour to black or white per step.
const CONTRAST_STEP: f32 = 0.15;
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorGroup {
    Surfaces,
    Text,
    Accent,
    Messages,
    Status,
}

impl ColorGroup {
    pub const ALL: [ColorGroup; 5] = [
        ColorGroup::Surfaces,
        ColorGroup::Text,
        ColorGroup::Accent,
        ColorGroup::Messages,
        ColorGroup::Status,
    ];

    pub fn locale_key(self) -> &'static str {
        match self {
            ColorGroup::Surfaces => "settings.appearance.colors.group.surfaces",
            ColorGroup::Text => "settings.appearance.colors.group.text",
            ColorGroup::Accent => "settings.appearance.colors.group.accent",
            ColorGroup::Messages => "settings.appearance.colors.group.messages",
            ColorGroup::Status => "settings.appearance.colors.group.status",
        }
    }
}

macro_rules! color_fields {
    ($($group:ident => [$($variant:ident: $field:ident),+ $(,)?]),+ $(,)?) => {
        /// A palette colour the user can change. Translucent fills derive from
        /// these and are not listed.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum ColorField {
            $($($variant,)+)+
        }

        impl ColorField {
            pub const ALL: &'static [ColorField] = &[$($(ColorField::$variant,)+)+];

            /// Stable name in the saved file and the locale key suffix.
            pub fn key(self) -> &'static str {
                match self {
                    $($(ColorField::$variant => stringify!($field),)+)+
                }
            }

            pub fn group(self) -> ColorGroup {
                match self {
                    $($(ColorField::$variant => ColorGroup::$group,)+)+
                }
            }

            pub fn get(self, palette: &Palette) -> u32 {
                match self {
                    $($(ColorField::$variant => palette.$field,)+)+
                }
            }

            fn set(self, palette: &mut Palette, value: u32) {
                match self {
                    $($(ColorField::$variant => palette.$field = value,)+)+
                }
            }
        }
    };
}

color_fields! {
    Surfaces => [
        Background: background,
        Surface: surface,
        SurfaceRaised: surface_raised,
        RowHover: row_hover,
        Popup: popup,
        PopupHover: popup_hover,
        ReplySurface: reply_surface,
        Border: border,
        BorderStrong: border_strong,
    ],
    Text => [
        Foreground: foreground,
        TextStrong: text_strong,
        TextSoft: text_soft,
        TextMuted: text_muted,
        TextFaint: text_faint,
    ],
    Accent => [
        Accent: accent,
        AccentText: accent_text,
        AccentSoft: accent_soft,
        AccentStrong: accent_strong,
        OnAccent: on_accent,
    ],
    Messages => [
        BubbleOwn: bubble_own,
        BubbleOther: bubble_other,
        ReactionOnOwn: reaction_on_own,
        MentionBackground: mention_background,
        MentionBackgroundOwn: mention_background_own,
        OwnMeta: own_meta,
        OwnRead: own_read,
    ],
    Status => [
        Green: green,
        Red: red,
        Amber: amber,
    ],
}

impl ColorField {
    pub fn from_key(key: &str) -> Option<ColorField> {
        ColorField::ALL
            .iter()
            .copied()
            .find(|field| field.key() == key)
    }

    pub fn locale_key(self) -> String {
        format!("settings.appearance.colors.field.{}", self.key())
    }
}

/// The colours the contrast step moves away from the background.
const CONTRAST_FIELDS: [ColorField; 7] = [
    ColorField::Foreground,
    ColorField::TextStrong,
    ColorField::TextSoft,
    ColorField::TextMuted,
    ColorField::TextFaint,
    ColorField::Border,
    ColorField::BorderStrong,
];

/// What the user changed for one shade: only overridden colours are kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShadeOverrides {
    pub colors: BTreeMap<ColorField, u32>,
    pub contrast: i8,
}

impl ShadeOverrides {
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.contrast == 0
    }

    pub fn set_contrast(&mut self, contrast: i8) {
        self.contrast = contrast.clamp(CONTRAST_MIN, CONTRAST_MAX);
    }
}

/// Overrides for dark and light. High contrast is a fixed accessibility
/// palette and has none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Customization {
    pub dark: ShadeOverrides,
    pub light: ShadeOverrides,
}

impl Customization {
    pub fn shade(&self, shade: Shade) -> Option<&ShadeOverrides> {
        match shade {
            Shade::Dark => Some(&self.dark),
            Shade::Light => Some(&self.light),
            Shade::HighContrast => None,
        }
    }

    pub fn shade_mut(&mut self, shade: Shade) -> Option<&mut ShadeOverrides> {
        match shade {
            Shade::Dark => Some(&mut self.dark),
            Shade::Light => Some(&mut self.light),
            Shade::HighContrast => None,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::json!({
            "dark": overrides_to_value(&self.dark),
            "light": overrides_to_value(&self.light),
        })
        .to_string()
    }

    /// Reads what it can: unknown keys, bad colours and a corrupt file fall
    /// back to the built-in values instead of failing.
    pub fn from_json(text: &str) -> Customization {
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
            return Customization::default();
        };
        let shade = |key: &str| root.get(key).map(overrides_from_value).unwrap_or_default();
        Customization {
            dark: shade("dark"),
            light: shade("light"),
        }
    }
}

/// `{"colors": {"accent": "#rrggbb", ...}, "contrast": n}`.
pub(super) fn overrides_to_value(overrides: &ShadeOverrides) -> Value {
    let colors: Map<String, Value> = overrides
        .colors
        .iter()
        .map(|(field, value)| (field.key().to_owned(), Value::from(format_hex(*value))))
        .collect();
    serde_json::json!({ "colors": colors, "contrast": overrides.contrast })
}

/// Reads what it can of [`overrides_to_value`]: unknown fields and bad
/// colours are dropped, the contrast is clamped, anything else gives none.
pub(super) fn overrides_from_value(value: &Value) -> ShadeOverrides {
    let mut overrides = ShadeOverrides::default();
    let Value::Object(shade) = value else {
        return overrides;
    };
    if let Some(Value::Object(colors)) = shade.get("colors") {
        overrides.colors = colors
            .iter()
            .filter_map(|(key, value)| {
                Some((ColorField::from_key(key)?, parse_hex(value.as_str()?)?))
            })
            .collect();
    }
    if let Some(contrast) = shade.get("contrast").and_then(Value::as_i64) {
        overrides.set_contrast(contrast.clamp(-128, 127) as i8);
    }
    overrides
}

/// The palette the user sees: `base` with the overrides, then the contrast step.
pub fn resolve(base: &Palette, overrides: &ShadeOverrides) -> Palette {
    let mut palette = *base;
    for (field, value) in &overrides.colors {
        field.set(&mut palette, value & WHITE);
    }
    if let Some(accent) = overrides.colors.get(&ColorField::Accent) {
        palette.selection = with_alpha_of(*accent, base.selection);
        palette.drop_background = with_alpha_of(*accent, base.drop_background);
    }
    // Nested flyouts keep the scheme's step above the popup, so a new popup
    // colour carries into submenus instead of leaving them in the old colour.
    if let Some(popup) = overrides.colors.get(&ColorField::Popup) {
        palette.popup_nested = shift(*popup, base.popup, base.popup_nested);
        palette.popup_nested_hover = shift(*popup, base.popup, base.popup_nested_hover);
    }
    if overrides.contrast != 0 {
        let amount = f32::from(overrides.contrast) * CONTRAST_STEP;
        let target = if amount > 0. {
            if contrast_ratio(palette.background, WHITE)
                >= contrast_ratio(palette.background, BLACK)
            {
                WHITE
            } else {
                BLACK
            }
        } else {
            palette.background
        };
        for field in CONTRAST_FIELDS {
            let mixed = mix(field.get(&palette), target, amount.abs());
            field.set(&mut palette, mixed);
        }
    }
    palette
}

/// The weakest contrast of body text against the grounds it sits on.
pub fn text_contrast(palette: &Palette) -> f64 {
    [
        palette.background,
        palette.surface,
        palette.bubble_other,
        palette.bubble_own,
    ]
    .into_iter()
    .map(|ground| contrast_ratio(palette.foreground, ground))
    .fold(f64::INFINITY, f64::min)
}

fn with_alpha_of(rgb: u32, rgba: u32) -> u32 {
    ((rgb & WHITE) << 8) | (rgba & 0xff)
}

/// `value` moved per channel by the step from `from` to `to`.
fn shift(value: u32, from: u32, to: u32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |shifted, channel| {
        let part = |hex: u32| i32::try_from((hex >> channel) & 0xff).unwrap_or(0);
        let moved = (part(value) + part(to) - part(from)).clamp(0, 255) as u32;
        shifted | (moved << channel)
    })
}

/// `from` moved towards `to` by `amount` (0 to 1) per channel.
pub(super) fn mix(from: u32, to: u32, amount: f32) -> u32 {
    let amount = amount.clamp(0., 1.);
    [16, 8, 0].into_iter().fold(0, |mixed, shift| {
        let from = ((from >> shift) & 0xff) as f32;
        let to = ((to >> shift) & 0xff) as f32;
        let channel = (from + (to - from) * amount).round().clamp(0., 255.) as u32;
        mixed | (channel << shift)
    })
}

fn linear(hex: u32, shift: u32) -> f64 {
    let value = f64::from((hex >> shift) & 0xff) / 255.;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of an `0xrrggbb` colour.
pub fn luminance(hex: u32) -> f64 {
    0.2126 * linear(hex, 16) + 0.7152 * linear(hex, 8) + 0.0722 * linear(hex, 0)
}

/// WCAG contrast ratio, 1 to 21.
pub fn contrast_ratio(first: u32, second: u32) -> f64 {
    let (first, second) = (luminance(first), luminance(second));
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

/// `#rrggbb`, `rrggbb` or `#rgb`.
pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    if !digits.chars().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            Some([8, 4, 0].into_iter().fold(0, |full, shift| {
                let nibble = (short >> shift) & 0xf;
                (full << 8) | (nibble << 4) | nibble
            }))
        }
        _ => None,
    }
}

pub fn format_hex(value: u32) -> String {
    format!("#{:06x}", value & WHITE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::schemes::{HIGH_CONTRAST, RUSTY_TEAMS, TEAMS};

    #[test]
    fn field_keys_are_unique_and_round_trip() {
        for field in ColorField::ALL {
            assert_eq!(ColorField::from_key(field.key()), Some(*field));
        }
        assert_eq!(ColorField::from_key("avatar_palette"), None);
        assert!(
            ColorGroup::ALL
                .iter()
                .all(|group| ColorField::ALL.iter().any(|field| field.group() == *group))
        );
    }

    #[test]
    fn no_overrides_leave_the_scheme_untouched() {
        assert_eq!(
            resolve(&RUSTY_TEAMS.dark, &ShadeOverrides::default()),
            RUSTY_TEAMS.dark
        );
    }

    #[test]
    fn only_overridden_fields_change_and_the_accent_carries_into_selection() {
        let mut overrides = ShadeOverrides::default();
        overrides.colors.insert(ColorField::Accent, 0x123456);
        overrides.colors.insert(ColorField::Background, 0x010203);
        let palette = resolve(&TEAMS.dark, &overrides);
        assert_eq!(palette.accent, 0x123456);
        assert_eq!(palette.background, 0x010203);
        assert_eq!(palette.selection, 0x12345666);
        assert_eq!(palette.drop_background, 0x12345614);
        assert_eq!(palette.foreground, TEAMS.dark.foreground);
        assert_eq!(palette.surface, TEAMS.dark.surface);
        assert_eq!(palette.popup_nested, TEAMS.dark.popup_nested);
    }

    #[test]
    fn nested_flyouts_keep_their_step_above_a_new_popup() {
        let mut overrides = ShadeOverrides::default();
        overrides.colors.insert(ColorField::Popup, 0x202020);
        let palette = resolve(&RUSTY_TEAMS.dark, &overrides);
        // The scheme steps 0x2c2c2f -> 0x3a3a3e -> 0x47474c.
        assert_eq!(palette.popup_nested, 0x2e2e2f);
        assert_eq!(palette.popup_nested_hover, 0x3b3b3d);
        overrides.colors.insert(ColorField::Popup, 0xfafafa);
        let palette = resolve(&RUSTY_TEAMS.dark, &overrides);
        assert_eq!(palette.popup_nested_hover, 0xffffff);
    }

    #[test]
    fn contrast_moves_text_and_borders_away_from_the_background() {
        for base in [&RUSTY_TEAMS.dark, &RUSTY_TEAMS.light, &TEAMS.light] {
            let more = resolve(
                base,
                &ShadeOverrides {
                    contrast: 2,
                    ..Default::default()
                },
            );
            let less = resolve(
                base,
                &ShadeOverrides {
                    contrast: -2,
                    ..Default::default()
                },
            );
            for field in CONTRAST_FIELDS {
                let ratio = |palette: &Palette| contrast_ratio(field.get(palette), base.background);
                assert!(ratio(&more) >= ratio(base), "{field:?} {:?}", base.shade);
                assert!(ratio(&less) <= ratio(base), "{field:?} {:?}", base.shade);
            }
            assert_eq!(more.background, base.background);
            assert_eq!(more.accent, base.accent);
        }
    }

    #[test]
    fn contrast_ratio_matches_wcag() {
        assert!((contrast_ratio(0xffffff, 0x000000) - 21.).abs() < 1e-9);
        assert!((contrast_ratio(0x777777, 0x777777) - 1.).abs() < 1e-9);
        let grey_on_white = contrast_ratio(0x767676, 0xffffff);
        assert!((grey_on_white - 4.54).abs() < 0.01, "{grey_on_white}");
        assert!(text_contrast(&RUSTY_TEAMS.dark) >= MIN_TEXT_CONTRAST);
        let mut unreadable = RUSTY_TEAMS.dark;
        unreadable.foreground = 0x333333;
        assert!(text_contrast(&unreadable) < MIN_TEXT_CONTRAST);
        let mut own_bubble = RUSTY_TEAMS.dark;
        own_bubble.bubble_own = 0xf0f0f0;
        assert!(text_contrast(&own_bubble) < MIN_TEXT_CONTRAST);
    }

    #[test]
    fn hex_parsing_accepts_short_and_long_forms_only() {
        assert_eq!(parse_hex("#ce6a3b"), Some(0xce6a3b));
        assert_eq!(parse_hex(" CE6A3B "), Some(0xce6a3b));
        assert_eq!(parse_hex("#abc"), Some(0xaabbcc));
        assert_eq!(parse_hex("#abcd"), None);
        assert_eq!(parse_hex("#+12345"), None);
        assert_eq!(parse_hex("zzzzzz"), None);
        assert_eq!(format_hex(0xce6a3b), "#ce6a3b");
    }

    #[test]
    fn customization_round_trips_through_json() {
        let mut custom = Customization::default();
        custom.dark.colors.insert(ColorField::BubbleOwn, 0x224466);
        custom.dark.set_contrast(2);
        custom.light.colors.insert(ColorField::Foreground, 0x101010);
        assert_eq!(Customization::from_json(&custom.to_json()), custom);
    }

    #[test]
    fn corrupt_or_foreign_json_falls_back_to_defaults() {
        assert_eq!(Customization::from_json(""), Customization::default());
        assert_eq!(
            Customization::from_json("{not json"),
            Customization::default()
        );
        assert_eq!(Customization::from_json("[1,2]"), Customization::default());
        let partial = Customization::from_json(
            r##"{"dark":{"colors":{"accent":"#zzzzzz","nope":"#ffffff","surface":"#102030"},"contrast":99},"light":7}"##,
        );
        assert_eq!(
            partial.dark.colors,
            BTreeMap::from([(ColorField::Surface, 0x102030)])
        );
        assert_eq!(partial.dark.contrast, CONTRAST_MAX);
        assert!(partial.light.is_empty());
    }

    #[test]
    fn high_contrast_has_no_overrides() {
        let custom = Customization::default();
        assert!(custom.shade(Shade::HighContrast).is_none());
        assert_eq!(HIGH_CONTRAST.shade, Shade::HighContrast);
    }
}
