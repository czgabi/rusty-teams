//! Named looks: built-in presets and themes the user saved. A theme is the
//! own colours and contrast of one shade (dark or light), plus optionally the
//! corner roundness and icon size. Applying one sets it for its own shade.

use serde_json::{Map, Value};

use super::custom::{ColorField, ShadeOverrides, format_hex, luminance, mix};
use super::schemes::Shade;

/// Longest theme name, in characters.
pub const THEME_NAME_MAX: usize = 40;
/// Most saved themes kept; more in the stored list are dropped.
pub const SAVED_THEMES_MAX: usize = 50;
const BUILTIN_PREFIX: &str = "builtin:";
const SAVED_PREFIX: &str = "saved:";
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;

/// The few colours a preset is designed from; [`Preset::overrides`] derives
/// hovers, borders, tints and the rest so every preset keeps the same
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

/// A built-in theme. It cannot be deleted; saving an edited one makes a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    /// Dark or light: the shade the preset's colours are made for.
    pub shade: Shade,
    seeds: Seeds,
}

macro_rules! preset {
    ($id:literal, $shade:ident, [$bg:literal, $surface:literal, $raised:literal, $fg:literal, $muted:literal, $accent:literal, $accent_text:literal, $own:literal, $on_accent:literal]) => {
        Preset {
            id: $id,
            shade: Shade::$shade,
            seeds: Seeds {
                background: $bg,
                surface: $surface,
                raised: $raised,
                foreground: $fg,
                muted: $muted,
                accent: $accent,
                accent_text: $accent_text,
                bubble_own: $own,
                on_accent: $on_accent,
            },
        }
    };
}

/// Order: the five colours, the black one, the two light ones, the two
/// distinctive ones. Every one keeps body text at WCAG AA on its grounds
/// (tested below).
pub const PRESETS: [Preset; 10] = [
    // Warm near-black with a coral red; dark text on the accent, as the
    // red is too light for white text at AA.
    preset!(
        "crimson",
        Dark,
        [
            0x120c0d, 0x1a1314, 0x2a1d1f, 0xf7eeef, 0xb8a3a5, 0xe5484d, 0xff8a8f, 0x4d1c21,
            0x120c0d
        ]
    ),
    // Green-tinted greys with a leaf green.
    preset!(
        "forest",
        Dark,
        [
            0x0b110d, 0x111a14, 0x1c2a20, 0xedf5ef, 0x9fb5a5, 0x3fb950, 0x6fdd80, 0x173d22,
            0x0b110d
        ]
    ),
    // Navy greys with a clear blue.
    preset!(
        "ocean",
        Dark,
        [
            0x0b0f17, 0x111722, 0x1b2433, 0xedf2fa, 0x9eabbf, 0x3b82f6, 0x7cb0ff, 0x1a3157,
            0x0b0f17
        ]
    ),
    // Violet greys with a lavender purple.
    preset!(
        "amethyst",
        Dark,
        [
            0x100d17, 0x171322, 0x241e33, 0xf3effa, 0xaba1bf, 0x9d6bf0, 0xc3a1ff, 0x34245a,
            0x100d17
        ]
    ),
    // Brown-black with a saturated orange.
    preset!(
        "ember",
        Dark,
        [
            0x120e0a, 0x1a1510, 0x2a2119, 0xf8f1ea, 0xbbaa98, 0xf08c2e, 0xffad5c, 0x4a2c12,
            0x120e0a
        ]
    ),
    // True black for OLED screens, neutral greys and a soft periwinkle.
    preset!(
        "midnight",
        Dark,
        [
            0x000000, 0x0a0a0a, 0x161616, 0xf2f2f2, 0x9e9e9e, 0x6e8bff, 0x8fa6ff, 0x1b2240,
            0x000000
        ]
    ),
    // Clean white with cool greys and a blue accent.
    preset!(
        "paper",
        Light,
        [
            0xeceef1, 0xf6f7f9, 0xffffff, 0x16181c, 0x5b616b, 0x2563eb, 0x1d4ed8, 0xdce7fd,
            0xffffff
        ]
    ),
    // Warm paper: cream grounds, brown ink and a burnt sienna accent.
    preset!(
        "sepia",
        Light,
        [
            0xebe3d3, 0xf4eee2, 0xfbf8f1, 0x2b2118, 0x6b5a47, 0x9a5a1f, 0x8a4f19, 0xf0dcc0,
            0xffffff
        ]
    ),
    // Cool blue-grey slate with a sea-glass cyan.
    preset!(
        "slate",
        Dark,
        [
            0x13171d, 0x1a1f27, 0x252c37, 0xe8edf3, 0xa3adba, 0x4fb8c7, 0x7fd3df, 0x1f3c45,
            0x13171d
        ]
    ),
    // Pale blossom pink with a deep raspberry accent.
    preset!(
        "sakura",
        Light,
        [
            0xf3e6ea, 0xfaf1f4, 0xfffafb, 0x2a1a20, 0x6e5560, 0xc2416f, 0xa8345d, 0xf8d7e2,
            0xffffff
        ]
    ),
];

impl Preset {
    pub fn by_id(id: &str) -> Option<&'static Preset> {
        PRESETS.iter().find(|preset| preset.id == id)
    }

    pub fn locale_key(&self) -> String {
        format!("settings.appearance.themes.preset.{}", self.id)
    }

    /// Every editable colour except the status colours, which keep the
    /// scheme's tuned values.
    pub fn overrides(&self) -> ShadeOverrides {
        let seeds = self.seeds;
        let dark = self.shade.is_dark();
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

/// A look the user saved under a name.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedTheme {
    pub name: String,
    /// Dark or light; never high contrast, which takes no own colours.
    pub shade: Shade,
    pub overrides: ShadeOverrides,
    pub corner_radius: Option<f32>,
    pub icon_size: Option<f32>,
}

/// Which theme was applied last, so editing it and saving updates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeRef {
    Builtin(&'static str),
    Saved(String),
}

impl ThemeRef {
    pub fn key(&self) -> String {
        match self {
            ThemeRef::Builtin(id) => format!("{BUILTIN_PREFIX}{id}"),
            ThemeRef::Saved(name) => format!("{SAVED_PREFIX}{name}"),
        }
    }

    /// `None` for an unknown preset or a saved theme that no longer exists.
    pub fn from_key(key: &str, saved: &[SavedTheme]) -> Option<ThemeRef> {
        if let Some(id) = key.strip_prefix(BUILTIN_PREFIX) {
            return Preset::by_id(id).map(|preset| ThemeRef::Builtin(preset.id));
        }
        let name = key.strip_prefix(SAVED_PREFIX)?;
        find_saved(saved, name).map(|theme| ThemeRef::Saved(theme.name.clone()))
    }

    /// The shade the theme is made for, `None` when it no longer exists.
    pub fn shade(&self, saved: &[SavedTheme]) -> Option<Shade> {
        match self {
            ThemeRef::Builtin(id) => Preset::by_id(id).map(|preset| preset.shade),
            ThemeRef::Saved(name) => find_saved(saved, name).map(|theme| theme.shade),
        }
    }
}

/// The theme chosen for dark and the one chosen for light, so following the
/// operating system can show one theme by day and another by night.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeSlots {
    pub dark: Option<ThemeRef>,
    pub light: Option<ThemeRef>,
}

impl ThemeSlots {
    /// `None` for high contrast, which takes no theme.
    pub fn get(&self, shade: Shade) -> Option<&ThemeRef> {
        match shade {
            Shade::Dark => self.dark.as_ref(),
            Shade::Light => self.light.as_ref(),
            Shade::HighContrast => None,
        }
    }

    pub fn slot_mut(&mut self, shade: Shade) -> Option<&mut Option<ThemeRef>> {
        match shade {
            Shade::Dark => Some(&mut self.dark),
            Shade::Light => Some(&mut self.light),
            Shade::HighContrast => None,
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

/// The saved theme called `name`, ignoring case, as names are unique that way.
pub fn find_saved<'a>(themes: &'a [SavedTheme], name: &str) -> Option<&'a SavedTheme> {
    themes
        .iter()
        .find(|theme| theme.name.to_lowercase() == name.to_lowercase())
}

fn shade_key(shade: Shade) -> Option<&'static str> {
    match shade {
        Shade::Dark => Some("dark"),
        Shade::Light => Some("light"),
        Shade::HighContrast => None,
    }
}

fn shade_from_key(key: &str) -> Option<Shade> {
    match key {
        "dark" => Some(Shade::Dark),
        "light" => Some(Shade::Light),
        _ => None,
    }
}

pub fn themes_to_json(themes: &[SavedTheme]) -> String {
    let list: Vec<Value> = themes
        .iter()
        .filter_map(|theme| {
            let mut entry = Map::new();
            entry.insert("name".into(), Value::from(theme.name.clone()));
            entry.insert("shade".into(), Value::from(shade_key(theme.shade)?));
            let colors: Map<String, Value> = theme
                .overrides
                .colors
                .iter()
                .map(|(field, value)| (field.key().to_owned(), Value::from(format_hex(*value))))
                .collect();
            entry.insert("colors".into(), Value::Object(colors));
            entry.insert("contrast".into(), Value::from(theme.overrides.contrast));
            if let Some(scale) = theme.corner_radius {
                entry.insert("corner_radius".into(), Value::from(scale));
            }
            if let Some(scale) = theme.icon_size {
                entry.insert("icon_size".into(), Value::from(scale));
            }
            Some(Value::Object(entry))
        })
        .collect();
    Value::Array(list).to_string()
}

/// Reads the saved list. An entry with a bad name, a duplicate name or an
/// unknown shade is skipped; bad colours inside an entry are dropped; a
/// corrupt list gives none.
pub fn themes_from_json(text: &str) -> Vec<SavedTheme> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut themes: Vec<SavedTheme> = Vec::new();
    for entry in &list {
        if themes.len() == SAVED_THEMES_MAX {
            break;
        }
        let Some(theme) = theme_from_value(entry) else {
            continue;
        };
        if find_saved(&themes, &theme.name).is_none() {
            themes.push(theme);
        }
    }
    themes
}

fn theme_from_value(entry: &Value) -> Option<SavedTheme> {
    let entry = entry.as_object()?;
    let name = clean_theme_name(entry.get("name")?.as_str()?)?;
    let shade = shade_from_key(entry.get("shade")?.as_str()?)?;
    let mut overrides = ShadeOverrides::default();
    if let Some(Value::Object(colors)) = entry.get("colors") {
        overrides.colors = colors
            .iter()
            .filter_map(|(key, value)| {
                Some((
                    ColorField::from_key(key)?,
                    super::custom::parse_hex(value.as_str()?)?,
                ))
            })
            .collect();
    }
    if let Some(contrast) = entry.get("contrast").and_then(Value::as_i64) {
        overrides.set_contrast(contrast.clamp(-128, 127) as i8);
    }
    let scale = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value >= 0.)
    };
    Some(SavedTheme {
        name,
        shade,
        overrides,
        corner_radius: scale("corner_radius"),
        icon_size: scale("icon_size"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::custom::{MIN_TEXT_CONTRAST, contrast_ratio, resolve, text_contrast};
    use crate::theme::schemes::{RUSTY_TEAMS, TEAMS};

    #[test]
    fn presets_have_unique_ids_and_the_promised_mix() {
        for (ix, preset) in PRESETS.iter().enumerate() {
            assert!(PRESETS[..ix].iter().all(|other| other.id != preset.id));
            assert_eq!(Preset::by_id(preset.id), Some(preset));
            assert_ne!(preset.shade, Shade::HighContrast);
        }
        let light = PRESETS
            .iter()
            .filter(|preset| !preset.shade.is_dark())
            .count();
        assert!(light >= 2, "two light presets at least");
        assert!(PRESETS.len() <= 10);
    }

    /// Every preset on both schemes: body text, muted and faint text, accent
    /// text, text on the accent (pressed too) and the time in own messages
    /// all reach WCAG AA.
    #[test]
    fn every_preset_reads_at_wcag_aa() {
        for scheme in [&RUSTY_TEAMS, &TEAMS] {
            for preset in &PRESETS {
                let palette = resolve(scheme.palette(preset.shade), &preset.overrides());
                let id = preset.id;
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
                        "accent text",
                        contrast_ratio(palette.accent_text, palette.background),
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
                        "faint on surface",
                        contrast_ratio(palette.text_faint, palette.surface),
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
            }
        }
    }

    #[test]
    fn presets_keep_status_colours_and_match_their_shade() {
        for preset in &PRESETS {
            let overrides = preset.overrides();
            assert!(!overrides.colors.contains_key(&ColorField::Green));
            assert!(!overrides.colors.contains_key(&ColorField::Red));
            let background = overrides.colors[&ColorField::Background];
            let foreground = overrides.colors[&ColorField::Foreground];
            assert_eq!(
                luminance(background) < luminance(foreground),
                preset.shade.is_dark(),
                "{}",
                preset.id
            );
        }
    }

    fn sample(name: &str) -> SavedTheme {
        let mut overrides = PRESETS[0].overrides();
        overrides.set_contrast(2);
        SavedTheme {
            name: name.to_owned(),
            shade: Shade::Dark,
            overrides,
            corner_radius: Some(1.5),
            icon_size: None,
        }
    }

    #[test]
    fn saved_themes_round_trip() {
        let mut light = sample("Light one");
        light.shade = Shade::Light;
        light.overrides = ShadeOverrides::default();
        light.icon_size = Some(1.3);
        let themes = vec![sample("Mine"), light];
        assert_eq!(themes_from_json(&themes_to_json(&themes)), themes);
    }

    #[test]
    fn bad_entries_are_skipped_and_the_rest_kept() {
        assert!(themes_from_json("").is_empty());
        assert!(themes_from_json("{\"name\":\"x\"}").is_empty());
        let text = r##"[
            {"name":"Good","shade":"dark","colors":{"accent":"#123456","nope":"#fff","surface":"#zzzzzz"},"contrast":99,"corner_radius":"x","icon_size":-1},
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
        let themes = themes_from_json(text);
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Good", "Spaced"]);
        assert_eq!(
            themes[0].overrides.colors.iter().collect::<Vec<_>>(),
            [(&ColorField::Accent, &0x123456)]
        );
        assert_eq!(themes[0].overrides.contrast, crate::theme::CONTRAST_MAX);
        assert_eq!((themes[0].corner_radius, themes[0].icon_size), (None, None));
    }

    #[test]
    fn the_list_is_capped() {
        let themes: Vec<_> = (0..SAVED_THEMES_MAX + 5)
            .map(|ix| sample(&format!("Theme {ix}")))
            .collect();
        assert_eq!(
            themes_from_json(&themes_to_json(&themes)).len(),
            SAVED_THEMES_MAX
        );
    }

    #[test]
    fn names_are_cleaned_and_compared_without_case() {
        assert_eq!(clean_theme_name("  Night  ").as_deref(), Some("Night"));
        assert_eq!(clean_theme_name(" "), None);
        assert_eq!(clean_theme_name("a\nb"), None);
        assert!(clean_theme_name(&"x".repeat(THEME_NAME_MAX)).is_some());
        assert!(clean_theme_name(&"x".repeat(THEME_NAME_MAX + 1)).is_none());
        let themes = vec![sample("Night")];
        assert!(find_saved(&themes, "NIGHT").is_some());
    }

    #[test]
    fn theme_refs_resolve_only_to_existing_themes() {
        let themes = vec![sample("Night")];
        for theme in [
            ThemeRef::Builtin("ocean"),
            ThemeRef::Saved("Night".to_owned()),
        ] {
            assert_eq!(ThemeRef::from_key(&theme.key(), &themes), Some(theme));
        }
        assert_eq!(ThemeRef::from_key("builtin:nope", &themes), None);
        assert_eq!(ThemeRef::from_key("saved:Gone", &themes), None);
        assert_eq!(ThemeRef::from_key("ocean", &themes), None);
        assert_eq!(
            ThemeRef::Builtin("paper").shade(&themes),
            Some(Shade::Light)
        );
        assert_eq!(
            ThemeRef::Saved("night".to_owned()).shade(&themes),
            Some(Shade::Dark)
        );
        assert_eq!(ThemeRef::Saved("Gone".to_owned()).shade(&themes), None);
    }
}
