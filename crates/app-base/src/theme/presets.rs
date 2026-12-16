//! Themes: the built-in ones and the user's own. A theme is a base colour
//! scheme with own colours for its dark and its light variant, plus corner
//! roundness and icon size. The variant on screen follows the Theme setting
//! (dark, light or the operating system); high contrast takes no theme.

use serde_json::{Map, Value};

use super::custom::{
    ColorField, Customization, ShadeOverrides, luminance, mix, overrides_from_value,
    overrides_to_value,
};
use super::schemes::{ColorScheme, RUSTY_TEAMS, Shade, TEAMS, default_scheme, scheme_by_id};

/// Longest theme name, in characters.
pub const THEME_NAME_MAX: usize = 40;
/// Most own themes the user can make.
pub const CUSTOM_THEMES_MAX: usize = 50;
/// Most own themes read from the stored list; more are dropped. One above
/// [`CUSTOM_THEMES_MAX`], so the migration can keep the look on screen even
/// when the list was full.
pub const STORED_THEMES_MAX: usize = CUSTOM_THEMES_MAX + 1;
const BUILTIN_PREFIX: &str = "builtin:";
/// Own themes were called saved themes; the stored key keeps that prefix.
const CUSTOM_PREFIX: &str = "saved:";
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;

/// The few colours a variant is designed from; [`Seeds::overrides`] derives
/// hovers, borders, tints and the rest so every theme keeps the same
/// structure as the built-in schemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seeds {
    background: u32,
    surface: u32,
    raised: u32,
    foreground: u32,
    muted: u32,
    accent: u32,
    accent_text: u32,
    bubble_own: u32,
    on_accent: u32,
}

macro_rules! seeds {
    ([$bg:literal, $surface:literal, $raised:literal, $fg:literal, $muted:literal, $accent:literal, $accent_text:literal, $own:literal, $on_accent:literal]) => {
        Some(Seeds {
            background: $bg,
            surface: $surface,
            raised: $raised,
            foreground: $fg,
            muted: $muted,
            accent: $accent,
            accent_text: $accent_text,
            bubble_own: $own,
            on_accent: $on_accent,
        })
    };
}

/// A theme that ships with the app. It cannot be changed or deleted;
/// duplicating it makes an own theme to change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuiltinTheme {
    pub id: &'static str,
    pub scheme: &'static ColorScheme,
    /// `None`: the variant is the scheme's own.
    dark: Option<Seeds>,
    light: Option<Seeds>,
}

/// The two schemes as they are, then the coloured themes. Every variant of a
/// coloured theme keeps text, accents and pressed buttons at WCAG AA (tested
/// below); the plain schemes are the unchanged default look.
pub const BUILTIN_THEMES: [BuiltinTheme; 5] = [
    BuiltinTheme {
        id: RUSTY_TEAMS.id,
        scheme: &RUSTY_TEAMS,
        dark: None,
        light: None,
    },
    BuiltinTheme {
        id: TEAMS.id,
        scheme: &TEAMS,
        dark: None,
        light: None,
    },
    // Warm near-black or blush white with a red accent. The dark red is too
    // light for white text at AA, so it carries dark text.
    BuiltinTheme {
        id: "crimson",
        scheme: &RUSTY_TEAMS,
        dark: seeds!([
            0x120c0d, 0x1a1314, 0x2a1d1f, 0xf7eeef, 0xb8a3a5, 0xe5484d, 0xff8a8f, 0x4d1c21,
            0x120c0d
        ]),
        light: seeds!([
            0xf3e9ea, 0xfaf4f4, 0xffffff, 0x1f1416, 0x6b5457, 0xc0262d, 0xb3242b, 0xfbe0e1,
            0xffffff
        ]),
    },
    // Green-tinted greys with a leaf green.
    BuiltinTheme {
        id: "forest",
        scheme: &RUSTY_TEAMS,
        dark: seeds!([
            0x0b110d, 0x111a14, 0x1c2a20, 0xedf5ef, 0x9fb5a5, 0x3fb950, 0x6fdd80, 0x173d22,
            0x0b110d
        ]),
        light: seeds!([
            0xe6eee8, 0xf2f7f3, 0xffffff, 0x142019, 0x52645a, 0x1f7a34, 0x1b6b2e, 0xd9efdd,
            0xffffff
        ]),
    },
    // Navy or cool grey grounds with a clear blue.
    BuiltinTheme {
        id: "ocean",
        scheme: &RUSTY_TEAMS,
        dark: seeds!([
            0x0b0f17, 0x111722, 0x1b2433, 0xedf2fa, 0x9eabbf, 0x3b82f6, 0x7cb0ff, 0x1a3157,
            0x0b0f17
        ]),
        light: seeds!([
            0xe7ecf3, 0xf3f6fa, 0xffffff, 0x111827, 0x55607a, 0x1d5fd6, 0x1a54bd, 0xdbe7fd,
            0xffffff
        ]),
    },
];

/// A built-in theme of earlier versions, made for one shade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetiredTheme {
    pub shade: Shade,
    seeds: Seeds,
    /// The remaining theme closest to it.
    pub next: &'static BuiltinTheme,
}

impl RetiredTheme {
    /// The colours it gave its shade.
    pub fn overrides(&self) -> ShadeOverrides {
        self.seeds.overrides(self.shade)
    }
}

/// Built-in themes of earlier versions: the id, the shade it was made for,
/// its seeds (to tell whether the user changed it) and the id of the
/// remaining theme closest to it.
const RETIRED_THEMES: [(&str, Shade, Option<Seeds>, &str); 7] = [
    (
        "amethyst",
        Shade::Dark,
        seeds!([
            0x100d17, 0x171322, 0x241e33, 0xf3effa, 0xaba1bf, 0x9d6bf0, 0xc3a1ff, 0x34245a,
            0x100d17
        ]),
        "ocean",
    ),
    (
        "ember",
        Shade::Dark,
        seeds!([
            0x120e0a, 0x1a1510, 0x2a2119, 0xf8f1ea, 0xbbaa98, 0xf08c2e, 0xffad5c, 0x4a2c12,
            0x120e0a
        ]),
        RUSTY_TEAMS.id,
    ),
    (
        "midnight",
        Shade::Dark,
        seeds!([
            0x000000, 0x0a0a0a, 0x161616, 0xf2f2f2, 0x9e9e9e, 0x6e8bff, 0x8fa6ff, 0x1b2240,
            0x000000
        ]),
        "ocean",
    ),
    (
        "slate",
        Shade::Dark,
        seeds!([
            0x13171d, 0x1a1f27, 0x252c37, 0xe8edf3, 0xa3adba, 0x4fb8c7, 0x7fd3df, 0x1f3c45,
            0x13171d
        ]),
        "ocean",
    ),
    (
        "paper",
        Shade::Light,
        seeds!([
            0xeceef1, 0xf6f7f9, 0xffffff, 0x16181c, 0x5b616b, 0x2563eb, 0x1d4ed8, 0xdce7fd,
            0xffffff
        ]),
        "ocean",
    ),
    (
        "sepia",
        Shade::Light,
        seeds!([
            0xebe3d3, 0xf4eee2, 0xfbf8f1, 0x2b2118, 0x6b5a47, 0x9a5a1f, 0x8a4f19, 0xf0dcc0,
            0xffffff
        ]),
        RUSTY_TEAMS.id,
    ),
    (
        "sakura",
        Shade::Light,
        seeds!([
            0xf3e6ea, 0xfaf1f4, 0xfffafb, 0x2a1a20, 0x6e5560, 0xc2416f, 0xa8345d, 0xf8d7e2,
            0xffffff
        ]),
        "crimson",
    ),
];

/// A retired built-in theme by its id.
pub fn retired_theme(id: &str) -> Option<RetiredTheme> {
    let (_, shade, seeds, next) = RETIRED_THEMES.iter().find(|(retired, ..)| *retired == id)?;
    Some(RetiredTheme {
        shade: *shade,
        seeds: (*seeds)?,
        next: BuiltinTheme::by_id(next)?,
    })
}

impl Seeds {
    /// Every editable colour except the status colours, which keep the
    /// scheme's tuned values.
    fn overrides(self, shade: Shade) -> ShadeOverrides {
        let seeds = self;
        let dark = shade.is_dark();
        let (fg, surface, raised) = (seeds.foreground, seeds.surface, seeds.raised);
        let accent_soft = if dark {
            mix(seeds.accent_text, WHITE, 0.45)
        } else {
            mix(seeds.accent, BLACK, 0.3)
        };
        // The pressed accent moves away from the text on it, so a button
        // with dark text gets lighter when pressed instead of losing contrast.
        let accent_strong = if luminance(seeds.on_accent) < luminance(seeds.accent) {
            mix(seeds.accent, WHITE, 0.15)
        } else {
            mix(seeds.accent, BLACK, 0.2)
        };
        let colors = [
            (ColorField::Background, seeds.background),
            (ColorField::Surface, surface),
            (ColorField::SurfaceRaised, raised),
            (ColorField::RowHover, mix(surface, raised, 0.5)),
            (
                ColorField::Popup,
                if dark { mix(raised, fg, 0.05) } else { raised },
            ),
            (
                ColorField::PopupHover,
                mix(raised, fg, if dark { 0.11 } else { 0.05 }),
            ),
            (ColorField::ReplySurface, mix(surface, raised, 0.3)),
            (
                ColorField::Border,
                mix(surface, fg, if dark { 0.07 } else { 0.09 }),
            ),
            (
                ColorField::BorderStrong,
                mix(surface, fg, if dark { 0.18 } else { 0.17 }),
            ),
            (ColorField::Foreground, fg),
            (ColorField::TextStrong, mix(fg, surface, 0.06)),
            (ColorField::TextSoft, mix(fg, surface, 0.13)),
            (ColorField::TextMuted, seeds.muted),
            // Light grounds leave less room, so faint text stays closer to
            // muted to keep AA on the panels.
            (
                ColorField::TextFaint,
                mix(seeds.muted, surface, if dark { 0.12 } else { 0.06 }),
            ),
            (ColorField::Accent, seeds.accent),
            (ColorField::AccentText, seeds.accent_text),
            (ColorField::AccentSoft, accent_soft),
            (ColorField::AccentStrong, accent_strong),
            (ColorField::OnAccent, seeds.on_accent),
            (ColorField::BubbleOwn, seeds.bubble_own),
            (ColorField::BubbleOther, raised),
            (
                ColorField::ReactionOnOwn,
                mix(seeds.bubble_own, seeds.accent, 0.3),
            ),
            (
                ColorField::MentionBackground,
                mix(raised, seeds.accent, 0.14),
            ),
            (
                ColorField::MentionBackgroundOwn,
                if dark {
                    mix(seeds.bubble_own, BLACK, 0.3)
                } else {
                    mix(seeds.bubble_own, seeds.accent, 0.22)
                },
            ),
            (ColorField::OwnMeta, mix(fg, seeds.bubble_own, 0.28)),
            (
                ColorField::OwnRead,
                if dark { accent_soft } else { seeds.accent_text },
            ),
        ];
        ShadeOverrides {
            colors: colors.into_iter().collect(),
            contrast: 0,
        }
    }
}

impl BuiltinTheme {
    pub fn by_id(id: &str) -> Option<&'static BuiltinTheme> {
        BUILTIN_THEMES.iter().find(|theme| theme.id == id)
    }

    /// The theme that is a scheme as it is.
    pub fn of_scheme(scheme: &ColorScheme) -> &'static BuiltinTheme {
        BuiltinTheme::by_id(scheme.id).unwrap_or(&BUILTIN_THEMES[0])
    }

    /// The scheme's own product name for the plain schemes, which are not
    /// translated; `None` for a theme named by [`BuiltinTheme::locale_key`].
    pub fn brand_name(&self) -> Option<&'static str> {
        (self.dark.is_none() && self.light.is_none()).then_some(self.scheme.name)
    }

    pub fn locale_key(&self) -> String {
        format!("settings.appearance.themes.preset.{}", self.id)
    }

    pub fn colors(&self) -> Customization {
        Customization {
            dark: self
                .dark
                .map(|seeds| seeds.overrides(Shade::Dark))
                .unwrap_or_default(),
            light: self
                .light
                .map(|seeds| seeds.overrides(Shade::Light))
                .unwrap_or_default(),
        }
    }

    pub fn look(&self) -> Look {
        Look {
            scheme: self.scheme,
            colors: self.colors(),
            corner_radius: 1.,
            icon_size: 1.,
        }
    }
}

/// Everything a theme sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub scheme: &'static ColorScheme,
    pub colors: Customization,
    pub corner_radius: f32,
    pub icon_size: f32,
}

/// A theme the user made, usually by duplicating another one.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomTheme {
    pub name: String,
    pub scheme: &'static ColorScheme,
    pub colors: Customization,
    pub corner_radius: f32,
    pub icon_size: f32,
}

impl CustomTheme {
    pub fn new(name: String, look: Look) -> CustomTheme {
        CustomTheme {
            name,
            scheme: look.scheme,
            colors: look.colors,
            corner_radius: look.corner_radius,
            icon_size: look.icon_size,
        }
    }

    pub fn look(&self) -> Look {
        Look {
            scheme: self.scheme,
            colors: self.colors.clone(),
            corner_radius: self.corner_radius,
            icon_size: self.icon_size,
        }
    }
}

/// The theme the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeRef {
    Builtin(&'static str),
    Custom(String),
}

impl Default for ThemeRef {
    fn default() -> Self {
        ThemeRef::Builtin(default_scheme().id)
    }
}

impl ThemeRef {
    pub fn key(&self) -> String {
        match self {
            ThemeRef::Builtin(id) => format!("{BUILTIN_PREFIX}{id}"),
            ThemeRef::Custom(name) => format!("{CUSTOM_PREFIX}{name}"),
        }
    }

    /// `None` for an unknown built-in theme or an own theme that no longer
    /// exists. A retired built-in theme gives the one that replaces it.
    pub fn from_key(key: &str, custom: &[CustomTheme]) -> Option<ThemeRef> {
        if let Some(id) = key.strip_prefix(BUILTIN_PREFIX) {
            return BuiltinTheme::by_id(id)
                .or_else(|| retired_theme(id).map(|retired| retired.next))
                .map(|theme| ThemeRef::Builtin(theme.id));
        }
        let name = key.strip_prefix(CUSTOM_PREFIX)?;
        find_custom(custom, name).map(|theme| ThemeRef::Custom(theme.name.clone()))
    }

    /// `None` when the theme no longer exists.
    pub fn look(&self, custom: &[CustomTheme]) -> Option<Look> {
        match self {
            ThemeRef::Builtin(id) => BuiltinTheme::by_id(id).map(BuiltinTheme::look),
            ThemeRef::Custom(name) => find_custom(custom, name).map(CustomTheme::look),
        }
    }
}

/// A trimmed name of 1 to [`THEME_NAME_MAX`] characters without control
/// characters, or `None`.
pub fn clean_theme_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let valid = !name.is_empty()
        && name.chars().count() <= THEME_NAME_MAX
        && !name.chars().any(char::is_control);
    valid.then(|| name.to_owned())
}

/// The own theme called `name`, ignoring case, as names are unique that way.
pub fn find_custom<'a>(themes: &'a [CustomTheme], name: &str) -> Option<&'a CustomTheme> {
    let name = name.to_lowercase();
    themes
        .iter()
        .find(|theme| theme.name.to_lowercase() == name)
}

/// `base`, or `base 2`, `base 3` and so on: the first that is no own theme's
/// name and not `taken`, cut to [`THEME_NAME_MAX`] characters.
pub fn unique_theme_name(
    base: &str,
    themes: &[CustomTheme],
    taken: impl Fn(&str) -> bool,
) -> String {
    let cut = |text: &str, room: usize| teams_core::first_chars(text, room).to_owned();
    let free = |name: &str| find_custom(themes, name).is_none() && !taken(name);
    let first = cut(base.trim(), THEME_NAME_MAX);
    if free(&first) {
        return first;
    }
    // Bounded: the list holds at most STORED_THEMES_MAX names, so one of
    // these is free unless `taken` refuses every name.
    (2..STORED_THEMES_MAX + 10)
        .map(|number| {
            let suffix = format!(" {number}");
            let room = THEME_NAME_MAX.saturating_sub(suffix.chars().count());
            format!("{}{suffix}", cut(base.trim(), room).trim_end())
        })
        .find(|name| free(name))
        .unwrap_or(first)
}

pub fn themes_to_json(themes: &[CustomTheme]) -> String {
    let list: Vec<Value> = themes
        .iter()
        .map(|theme| {
            let mut entry = Map::new();
            entry.insert("name".into(), Value::from(theme.name.clone()));
            entry.insert("scheme".into(), Value::from(theme.scheme.id));
            entry.insert("dark".into(), overrides_to_value(&theme.colors.dark));
            entry.insert("light".into(), overrides_to_value(&theme.colors.light));
            entry.insert("corner_radius".into(), Value::from(theme.corner_radius));
            entry.insert("icon_size".into(), Value::from(theme.icon_size));
            Value::Object(entry)
        })
        .collect();
    Value::Array(list).to_string()
}

/// Reads the stored list. An entry with a bad or duplicate name, or without
/// colours for any variant, is skipped; bad colours inside an entry are
/// dropped; a corrupt list gives none. A theme of earlier versions held one
/// shade: that becomes its variant and the other one is `fallback`'s scheme
/// as it is. Missing scheme, roundness or icon size come from `fallback`.
pub fn themes_from_json(text: &str, fallback: &Look) -> Vec<CustomTheme> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut themes: Vec<CustomTheme> = Vec::new();
    for entry in &list {
        if themes.len() == STORED_THEMES_MAX {
            break;
        }
        let Some(theme) = theme_from_value(entry, fallback) else {
            continue;
        };
        if find_custom(&themes, &theme.name).is_none() {
            themes.push(theme);
        }
    }
    themes
}

fn theme_from_value(entry: &Value, fallback: &Look) -> Option<CustomTheme> {
    let entry = entry.as_object()?;
    let name = clean_theme_name(entry.get("name")?.as_str()?)?;
    let variant = |key: &str| entry.get(key).filter(|value| value.is_object());
    let colors = match (variant("dark"), variant("light")) {
        (None, None) => {
            // One shade, its colours at the top level.
            let overrides = overrides_from_value(&Value::Object(entry.clone()));
            match entry.get("shade")?.as_str()? {
                "dark" => Customization {
                    dark: overrides,
                    ..Default::default()
                },
                "light" => Customization {
                    light: overrides,
                    ..Default::default()
                },
                _ => return None,
            }
        }
        (dark, light) => Customization {
            dark: dark.map(overrides_from_value).unwrap_or_default(),
            light: light.map(overrides_from_value).unwrap_or_default(),
        },
    };
    let scale = |key: &str, fallback: f32| {
        entry
            .get(key)
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value >= 0.)
            .unwrap_or(fallback)
    };
    Some(CustomTheme {
        name,
        scheme: entry
            .get("scheme")
            .and_then(Value::as_str)
            .and_then(scheme_by_id)
            .unwrap_or(fallback.scheme),
        colors,
        corner_radius: scale("corner_radius", fallback.corner_radius),
        icon_size: scale("icon_size", fallback.icon_size),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::custom::{MIN_TEXT_CONTRAST, contrast_ratio, resolve, text_contrast};

    fn default_look() -> Look {
        BUILTIN_THEMES[0].look()
    }

    #[test]
    fn builtin_themes_are_the_two_schemes_then_three_colours() {
        let ids: Vec<_> = BUILTIN_THEMES.iter().map(|theme| theme.id).collect();
        assert_eq!(ids, ["rusty-teams", "teams", "crimson", "forest", "ocean"]);
        for (ix, theme) in BUILTIN_THEMES.iter().enumerate() {
            assert_eq!(BuiltinTheme::by_id(theme.id), Some(theme));
            assert_eq!(theme.brand_name().is_some(), ix < 2, "{}", theme.id);
            if ix >= 2 {
                assert!(!theme.colors().dark.is_empty() && !theme.colors().light.is_empty());
            }
        }
        // The plain schemes are the default look, unchanged.
        assert_eq!(BUILTIN_THEMES[0].colors(), Customization::default());
        assert_eq!(BUILTIN_THEMES[0].scheme.id, default_scheme().id);
        assert_eq!(ThemeRef::default(), ThemeRef::Builtin("rusty-teams"));
    }

    /// Every variant of every built-in theme on its scheme: body text, muted
    /// and faint text on panel and window, accent text, text on the accent
    /// (pressed too), the time in own messages and mentions reach WCAG AA.
    /// The two plain schemes are the unchanged default look and are checked
    /// in schemes.rs; their faint text and pressed accent predate this rule.
    #[test]
    fn every_variant_reads_at_wcag_aa() {
        for theme in BUILTIN_THEMES
            .iter()
            .filter(|theme| theme.brand_name().is_none())
        {
            for shade in [Shade::Dark, Shade::Light] {
                let colors = theme.colors();
                let overrides = colors.shade(shade).expect("dark or light");
                let palette = resolve(theme.scheme.palette(shade), overrides);
                let id = format!("{} {shade:?}", theme.id);
                let pairs = [
                    ("text", text_contrast(&palette)),
                    (
                        "muted on surface",
                        contrast_ratio(palette.text_muted, palette.surface),
                    ),
                    (
                        "muted on background",
                        contrast_ratio(palette.text_muted, palette.background),
                    ),
                    (
                        "faint on surface",
                        contrast_ratio(palette.text_faint, palette.surface),
                    ),
                    (
                        "faint on background",
                        contrast_ratio(palette.text_faint, palette.background),
                    ),
                    (
                        "accent text",
                        contrast_ratio(palette.accent_text, palette.background),
                    ),
                    (
                        "accent text on surface",
                        contrast_ratio(palette.accent_text, palette.surface),
                    ),
                    (
                        "on accent",
                        contrast_ratio(palette.on_accent, palette.accent),
                    ),
                    (
                        "on pressed accent",
                        contrast_ratio(palette.on_accent, palette.accent_strong),
                    ),
                    (
                        "own meta",
                        contrast_ratio(palette.own_meta, palette.bubble_own),
                    ),
                    (
                        "mention",
                        contrast_ratio(palette.foreground, palette.mention_background),
                    ),
                ];
                for (what, ratio) in pairs {
                    assert!(ratio >= MIN_TEXT_CONTRAST, "{id}: {what} is {ratio:.2}");
                }
                // Every text colour on every ground it sits on, as
                // schemes.rs checks the schemes; faint text stays off the
                // message bubbles.
                let grounds = [
                    ("background", palette.background),
                    ("surface", palette.surface),
                    ("reply surface", palette.reply_surface),
                    ("row hover", palette.row_hover),
                    ("raised", palette.surface_raised),
                    ("popup", palette.popup),
                    ("bubble", palette.bubble_other),
                    ("own bubble", palette.bubble_own),
                ];
                let texts = [
                    ("text", palette.foreground),
                    ("soft text", palette.text_soft),
                    ("muted text", palette.text_muted),
                    ("faint text", palette.text_faint),
                    ("accent text", palette.accent_text),
                ];
                for (text_name, text) in texts {
                    for (ground_name, ground) in grounds {
                        if text_name == "faint text" && ground_name.ends_with("bubble") {
                            continue;
                        }
                        let ratio = contrast_ratio(text, ground);
                        assert!(
                            ratio >= MIN_TEXT_CONTRAST,
                            "{id}: {text_name} on {ground_name} is {ratio:.2}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn variants_keep_status_colours_and_match_their_shade() {
        for theme in BUILTIN_THEMES
            .iter()
            .filter(|theme| theme.brand_name().is_none())
        {
            let colors = theme.colors();
            for shade in [Shade::Dark, Shade::Light] {
                let overrides = colors.shade(shade).expect("dark or light");
                assert!(!overrides.colors.contains_key(&ColorField::Green));
                assert!(!overrides.colors.contains_key(&ColorField::Red));
                let background = overrides.colors[&ColorField::Background];
                let foreground = overrides.colors[&ColorField::Foreground];
                assert_eq!(
                    luminance(background) < luminance(foreground),
                    shade.is_dark(),
                    "{} {shade:?}",
                    theme.id
                );
            }
        }
    }

    #[test]
    fn retired_themes_map_to_a_remaining_one() {
        for (id, ..) in RETIRED_THEMES {
            assert!(BuiltinTheme::by_id(id).is_none(), "{id}");
            let next = retired_theme(id).expect(id).next;
            assert_eq!(
                ThemeRef::from_key(&format!("builtin:{id}"), &[]),
                Some(ThemeRef::Builtin(next.id))
            );
        }
        let paper = retired_theme("paper").expect("paper");
        assert_eq!(paper.shade, Shade::Light);
        assert_eq!(paper.overrides().colors[&ColorField::Accent], 0x2563eb);
        assert_eq!(retired_theme("crimson"), None);
    }

    fn sample(name: &str) -> CustomTheme {
        let mut colors = BUILTIN_THEMES[2].colors();
        colors.dark.set_contrast(2);
        CustomTheme {
            name: name.to_owned(),
            scheme: &TEAMS,
            colors,
            corner_radius: 1.5,
            icon_size: 1.,
        }
    }

    #[test]
    fn custom_themes_round_trip() {
        let mut plain = sample("Plain");
        plain.colors = Customization::default();
        plain.icon_size = 1.3;
        let themes = vec![sample("Mine"), plain];
        assert_eq!(
            themes_from_json(&themes_to_json(&themes), &default_look()),
            themes
        );
    }

    #[test]
    fn a_single_shade_theme_of_earlier_versions_gets_both_variants() {
        let fallback = Look {
            scheme: &TEAMS,
            corner_radius: 2.,
            ..default_look()
        };
        let text = r##"[{"name":"Night","shade":"dark","colors":{"accent":"#123456"},"contrast":1,"icon_size":1.15}]"##;
        let themes = themes_from_json(text, &fallback);
        assert_eq!(themes.len(), 1);
        let night = &themes[0];
        assert_eq!(night.colors.dark.colors[&ColorField::Accent], 0x123456);
        assert_eq!(night.colors.dark.contrast, 1);
        assert!(night.colors.light.is_empty());
        assert_eq!(night.scheme.id, "teams");
        assert_eq!((night.corner_radius, night.icon_size), (2., 1.15));
    }

    #[test]
    fn bad_entries_are_skipped_and_the_rest_kept() {
        let fallback = default_look();
        assert!(themes_from_json("", &fallback).is_empty());
        assert!(themes_from_json("{\"name\":\"x\"}", &fallback).is_empty());
        let text = r##"[
            {"name":"Good","scheme":"nope","dark":{"colors":{"accent":"#123456","nope":"#fff","surface":"#zzzzzz"},"contrast":99},"light":7,"corner_radius":"x","icon_size":-1},
            {"name":"","shade":"dark"},
            {"name":"   ","shade":"light"},
            {"name":"No shade"},
            {"name":"Contrast","shade":"contrast"},
            {"name":"good","shade":"light"},
            {"name":"Bell\u0007","shade":"light"},
            {"name":"This name is far too long to be a theme name at all","shade":"dark"},
            7,
            {"name":"  Spaced  ","shade":"light"}
        ]"##;
        let themes = themes_from_json(text, &fallback);
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Good", "Spaced"]);
        assert_eq!(
            themes[0].colors.dark.colors.iter().collect::<Vec<_>>(),
            [(&ColorField::Accent, &0x123456)]
        );
        assert_eq!(themes[0].colors.dark.contrast, crate::theme::CONTRAST_MAX);
        assert!(themes[0].colors.light.is_empty());
        assert_eq!(themes[0].scheme.id, "rusty-teams");
        assert_eq!((themes[0].corner_radius, themes[0].icon_size), (1., 1.));
    }

    #[test]
    fn the_list_is_capped() {
        let themes: Vec<_> = (0..CUSTOM_THEMES_MAX + 5)
            .map(|ix| sample(&format!("Theme {ix}")))
            .collect();
        assert_eq!(
            themes_from_json(&themes_to_json(&themes), &default_look()).len(),
            STORED_THEMES_MAX
        );
    }

    #[test]
    fn names_are_cleaned_compared_without_case_and_made_unique() {
        assert_eq!(clean_theme_name("  Night  ").as_deref(), Some("Night"));
        assert_eq!(clean_theme_name(" "), None);
        assert_eq!(clean_theme_name("a\nb"), None);
        assert!(clean_theme_name(&"x".repeat(THEME_NAME_MAX)).is_some());
        assert!(clean_theme_name(&"x".repeat(THEME_NAME_MAX + 1)).is_none());
        let themes = vec![sample("Night"), sample("Night 2")];
        assert!(find_custom(&themes, "NIGHT").is_some());
        assert_eq!(unique_theme_name("Day", &themes, |_| false), "Day");
        assert_eq!(unique_theme_name("night", &themes, |_| false), "night 3");
        assert_eq!(
            unique_theme_name("Ocean", &themes, |name| name == "Ocean"),
            "Ocean 2"
        );
        let long = unique_theme_name(&"x".repeat(60), &[], |name| {
            name == "x".repeat(THEME_NAME_MAX)
        });
        assert_eq!(long.chars().count(), THEME_NAME_MAX);
        assert!(long.ends_with(" 2"));
        let face = "\u{1f469}\u{200d}\u{1f4bb}";
        let base = "x".repeat(THEME_NAME_MAX - 1);
        assert_eq!(
            unique_theme_name(&format!("{base}{face}"), &[], |_| false),
            base
        );
    }

    #[test]
    fn theme_refs_resolve_only_to_existing_themes() {
        let themes = vec![sample("Night")];
        for theme in [
            ThemeRef::Builtin("ocean"),
            ThemeRef::Custom("Night".to_owned()),
        ] {
            assert_eq!(ThemeRef::from_key(&theme.key(), &themes), Some(theme));
        }
        assert_eq!(
            ThemeRef::from_key("saved:night", &themes),
            Some(ThemeRef::Custom("Night".to_owned()))
        );
        assert_eq!(ThemeRef::from_key("builtin:nope", &themes), None);
        assert_eq!(ThemeRef::from_key("saved:Gone", &themes), None);
        assert_eq!(ThemeRef::from_key("ocean", &themes), None);
        assert_eq!(ThemeRef::Custom("Gone".to_owned()).look(&themes), None);
        assert_eq!(
            ThemeRef::Custom("night".to_owned())
                .look(&themes)
                .map(|look| look.corner_radius),
            Some(1.5)
        );
        assert_eq!(
            ThemeRef::Builtin("teams")
                .look(&themes)
                .map(|look| look.scheme.id),
            Some("teams")
        );
    }
}
