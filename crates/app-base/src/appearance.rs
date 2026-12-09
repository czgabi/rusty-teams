use store::Store;

use crate::theme::{
    self, BuiltinTheme, ColorScheme, CustomTheme, Customization, Look, Shade, ThemeRef,
};
use crate::ui_locale;

const META_KEY: &str = "appearance.settings";
/// Own themes, a JSON list.
const THEMES_META_KEY: &str = "appearance.themes";
/// The chosen theme, see [`ThemeRef::key`].
const THEME_META_KEY: &str = "appearance.theme";
/// Earlier versions: own colours on screen, the theme chosen for dark and for
/// light, and before that one selection. Read once to choose the theme.
const LEGACY_COLORS_META_KEY: &str = "appearance.colors";
const LEGACY_DARK_THEME_META_KEY: &str = "appearance.theme_dark";
const LEGACY_LIGHT_THEME_META_KEY: &str = "appearance.theme_light";
const LEGACY_SELECTED_THEME_META_KEY: &str = "appearance.theme_selected";
const MIGRATED_NAME_KEY: &str = "settings.appearance.themes.migrated_name";
/// The panel every colour picker opens with.
const PICKER_TAB_META_KEY: &str = "appearance.color_picker_tab";
const CORNER_RADIUS_KEY: &str = "corner_radius";
const ICON_SIZE_KEY: &str = "icon_size";
const COLOR_SCHEME_KEY: &str = "color_scheme";
const APP_ICON_KEY: &str = "app_icon";
const THEME_KEY: &str = "theme";
const ZOOM_KEY: &str = "zoom";
pub const ZOOM_STEPS: [f32; 14] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3., 4.,
];
pub const DEFAULT_ZOOM: f32 = 1.;
/// Corner roundness from sharp to twice the designed radius.
pub const CORNER_RADIUS_STEPS: [f32; 5] = [0., 0.5, 1., 1.5, 2.];
pub const ICON_SIZE_STEPS: [f32; 3] = [1., 1.15, 1.3];
const RUSTY_TEAMS_ICON_PNG: &[u8] = include_bytes!("../../app/assets/icon/teams-fast-256.png");
const MICROSOFT_TEAMS_ICON_PNG: &[u8] =
    include_bytes!("../../app/assets/icon/microsoft-teams-256.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppIcon {
    #[default]
    RustyTeams,
    MicrosoftTeams,
}

impl AppIcon {
    pub const ALL: [AppIcon; 2] = [AppIcon::RustyTeams, AppIcon::MicrosoftTeams];

    pub fn key(self) -> &'static str {
        match self {
            AppIcon::RustyTeams => "rusty-teams",
            AppIcon::MicrosoftTeams => "microsoft-teams",
        }
    }

    pub fn from_key(key: &str) -> Option<AppIcon> {
        AppIcon::ALL.into_iter().find(|icon| icon.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            AppIcon::RustyTeams => "Rusty Teams",
            AppIcon::MicrosoftTeams => "Microsoft Teams",
        }
    }

    pub fn png(self) -> &'static [u8] {
        match self {
            AppIcon::RustyTeams => RUSTY_TEAMS_ICON_PNG,
            AppIcon::MicrosoftTeams => MICROSOFT_TEAMS_ICON_PNG,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    FollowOperatingSystem,
    Light,
    #[default]
    Dark,
    HighContrast,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 4] = [
        ThemeChoice::FollowOperatingSystem,
        ThemeChoice::Light,
        ThemeChoice::Dark,
        ThemeChoice::HighContrast,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ThemeChoice::FollowOperatingSystem => "followOsTheme",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::HighContrast => "contrast",
        }
    }

    pub fn from_key(key: &str) -> Option<ThemeChoice> {
        ThemeChoice::ALL
            .into_iter()
            .find(|choice| choice.key() == key)
    }

    pub fn shade(self, system: SystemTheme) -> Shade {
        match self {
            ThemeChoice::Light => Shade::Light,
            ThemeChoice::Dark => Shade::Dark,
            ThemeChoice::HighContrast => Shade::HighContrast,
            ThemeChoice::FollowOperatingSystem if system.high_contrast => Shade::HighContrast,
            ThemeChoice::FollowOperatingSystem if system.dark => Shade::Dark,
            ThemeChoice::FollowOperatingSystem => Shade::Light,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemTheme {
    pub dark: bool,
    pub high_contrast: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppearanceSettings {
    pub color_scheme: &'static ColorScheme,
    pub app_icon: AppIcon,
    pub theme: ThemeChoice,
    pub zoom: f32,
    pub corner_radius: f32,
    pub icon_size: f32,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        AppearanceSettings {
            color_scheme: theme::default_scheme(),
            app_icon: AppIcon::default(),
            theme: ThemeChoice::default(),
            zoom: DEFAULT_ZOOM,
            corner_radius: 1.,
            icon_size: 1.,
        }
    }
}

/// The step closest to `value`; `fallback` for NaN or infinity, which would
/// otherwise pick the first step.
fn nearest_step(steps: &[f32], value: f32, fallback: f32) -> f32 {
    if !value.is_finite() {
        return fallback;
    }
    steps
        .iter()
        .copied()
        .min_by(|first, second| (first - value).abs().total_cmp(&(second - value).abs()))
        .unwrap_or(fallback)
}

fn step_index(steps: &[f32], value: f32) -> Option<usize> {
    steps
        .iter()
        .position(|step| (step - value).abs() < f32::EPSILON)
}

/// Locale key of a corner roundness step.
pub fn corner_radius_label_key(scale: f32) -> &'static str {
    match step_index(&CORNER_RADIUS_STEPS, scale) {
        Some(0) => "settings.appearance.corner_radius.sharp",
        Some(1) => "settings.appearance.corner_radius.subtle",
        Some(3) => "settings.appearance.corner_radius.rounder",
        Some(4) => "settings.appearance.corner_radius.round",
        _ => "settings.appearance.corner_radius.default",
    }
}

/// Locale key of an icon size step.
pub fn icon_size_label_key(scale: f32) -> &'static str {
    match step_index(&ICON_SIZE_STEPS, scale) {
        Some(1) => "settings.appearance.icon_size.large",
        Some(2) => "settings.appearance.icon_size.larger",
        _ => "settings.appearance.icon_size.default",
    }
}

pub fn nearest_zoom_step(zoom: f32) -> f32 {
    nearest_step(&ZOOM_STEPS, zoom, DEFAULT_ZOOM)
}

pub fn zoom_in(zoom: f32) -> f32 {
    ZOOM_STEPS
        .into_iter()
        .find(|step| *step > zoom + f32::EPSILON)
        .unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1])
}

pub fn zoom_out(zoom: f32) -> f32 {
    ZOOM_STEPS
        .into_iter()
        .rev()
        .find(|step| *step < zoom - f32::EPSILON)
        .unwrap_or(ZOOM_STEPS[0])
}

pub fn zoom_percent(zoom: f32) -> u32 {
    (zoom * 100. - 0.001).ceil().max(0.) as u32
}

#[cfg(windows)]
pub fn system_high_contrast() -> bool {
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut info = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cbSize,
            Some(std::ptr::from_mut(&mut info).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && info.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0
}

#[cfg(not(windows))]
pub fn system_high_contrast() -> bool {
    false
}

pub fn load(store: &Store) -> AppearanceSettings {
    store
        .meta(META_KEY)
        .ok()
        .flatten()
        .map(|text| parse(&text))
        .unwrap_or_default()
}

pub fn save(store: &Store, settings: &AppearanceSettings) {
    let _ = store.set_meta(META_KEY, &serialize(settings));
}

/// Own themes and the chosen one.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeState {
    pub themes: Vec<CustomTheme>,
    pub selected: ThemeRef,
}

/// What a stored theme without its own scheme, roundness or icon size takes.
fn fallback_look(settings: &AppearanceSettings) -> Look {
    Look {
        scheme: settings.color_scheme,
        colors: Customization::default(),
        corner_radius: settings.corner_radius,
        icon_size: settings.icon_size,
    }
}

fn meta(store: &Store, key: &str) -> Option<String> {
    store
        .meta(key)
        .ok()
        .flatten()
        .filter(|text| !text.is_empty())
}

/// Own themes, validated: bad entries are skipped and roundness and icon size
/// snap to their steps.
fn load_themes(store: &Store, fallback: &Look) -> Vec<CustomTheme> {
    let mut themes = meta(store, THEMES_META_KEY)
        .map(|text| theme::themes_from_json(&text, fallback))
        .unwrap_or_default();
    for theme in &mut themes {
        theme.corner_radius = nearest_step(&CORNER_RADIUS_STEPS, theme.corner_radius, 1.);
        theme.icon_size = nearest_step(&ICON_SIZE_STEPS, theme.icon_size, 1.);
    }
    themes
}

/// `false` when the settings DB refused the write.
pub fn save_themes(store: &Store, themes: &[CustomTheme]) -> bool {
    store
        .set_meta(THEMES_META_KEY, &theme::themes_to_json(themes))
        .is_ok()
}

/// `false` when the settings DB refused the write.
pub fn save_selected_theme(store: &Store, selected: &ThemeRef) -> bool {
    store.set_meta(THEME_META_KEY, &selected.key()).is_ok()
}

/// Own themes and the chosen theme. The first start after the themes became
/// cards chooses from what earlier versions stored, see [`migrate`], and
/// saves the result; `shown` is the shade on screen, whose theme wins. An own
/// theme named like a built-in one (in any language) gets a number.
pub fn load_theme_state(store: &Store, settings: &AppearanceSettings, shown: Shade) -> ThemeState {
    let mut themes = load_themes(store, &fallback_look(settings));
    let renamed = rename_builtin_names(&mut themes);
    if let Some(key) = meta(store, THEME_META_KEY) {
        let key = renamed
            .iter()
            .find(|(old, _)| ThemeRef::Custom(old.clone()).key() == key)
            .map_or(key, |(_, new)| ThemeRef::Custom(new.clone()).key());
        let selected = ThemeRef::from_key(&key, &themes).unwrap_or_else(|| {
            ThemeRef::Builtin(BuiltinTheme::of_scheme(settings.color_scheme).id)
        });
        if !renamed.is_empty() {
            save_themes(store, &themes);
            save_selected_theme(store, &selected);
        }
        return ThemeState { themes, selected };
    }
    let selected = migrate(store, settings, shown, &mut themes, &renamed);
    // The stored look of earlier versions goes only once the new one is kept.
    if save_themes(store, &themes) && save_selected_theme(store, &selected) {
        for key in [
            LEGACY_COLORS_META_KEY,
            LEGACY_DARK_THEME_META_KEY,
            LEGACY_LIGHT_THEME_META_KEY,
            LEGACY_SELECTED_THEME_META_KEY,
        ] {
            let _ = store.set_meta(key, "");
        }
    }
    ThemeState { themes, selected }
}

/// Gives every own theme named like a built-in one the first free
/// `<name> 2`, `<name> 3`; returns the old and new names.
fn rename_builtin_names(themes: &mut [CustomTheme]) -> Vec<(String, String)> {
    let mut renamed = Vec::new();
    for ix in 0..themes.len() {
        if !is_builtin_theme_name(&themes[ix].name) {
            continue;
        }
        let old = themes[ix].name.clone();
        let new = theme::unique_theme_name(&old, themes, is_builtin_theme_name);
        themes[ix].name.clone_from(&new);
        renamed.push((old, new));
    }
    renamed
}

/// Chooses the theme from what earlier versions stored, so the look on screen
/// stays: the theme chosen for the shown shade, then the other shade's, then
/// the one selection of older versions, each only when it gives the stored
/// scheme, colours of every shade the user coloured, roundness and icon size.
/// A retired built-in theme the user did not change becomes the one closest
/// to it. With none of those, the plain scheme when nothing was changed,
/// otherwise a new own theme that keeps the stored look.
fn migrate(
    store: &Store,
    settings: &AppearanceSettings,
    shown: Shade,
    themes: &mut Vec<CustomTheme>,
    renamed: &[(String, String)],
) -> ThemeRef {
    let live = Look {
        colors: meta(store, LEGACY_COLORS_META_KEY)
            .map(|text| Customization::from_json(&text))
            .unwrap_or_default(),
        ..fallback_look(settings)
    };
    let slots = if shown == Shade::Light {
        [LEGACY_LIGHT_THEME_META_KEY, LEGACY_DARK_THEME_META_KEY]
    } else {
        [LEGACY_DARK_THEME_META_KEY, LEGACY_LIGHT_THEME_META_KEY]
    };
    let chosen = slots
        .into_iter()
        .chain([LEGACY_SELECTED_THEME_META_KEY])
        .filter_map(|key| meta(store, key))
        .find_map(|key| {
            let key = renamed
                .iter()
                .find(|(old, _)| ThemeRef::Custom(old.clone()).key() == key)
                .map_or(key, |(_, new)| ThemeRef::Custom(new.clone()).key());
            let theme = ThemeRef::from_key(&key, themes)?;
            let look = theme.look(themes)?;
            let retired = key.strip_prefix("builtin:").and_then(theme::retired_theme);
            let keeps = match retired {
                // Unchanged, its shade takes the replacement as it is.
                Some(retired) => {
                    live.colors.shade(retired.shade) == Some(&retired.overrides())
                        && keeps_look(&look, &live, Some(retired.shade))
                }
                None => look.scheme.id == live.scheme.id && keeps_look(&look, &live, None),
            };
            keeps.then_some(theme)
        });
    if let Some(theme) = chosen {
        return theme;
    }
    let plain = BuiltinTheme::of_scheme(settings.color_scheme);
    if keeps_look(&plain.look(), &live, None) || themes.len() >= theme::STORED_THEMES_MAX {
        return ThemeRef::Builtin(plain.id);
    }
    let name = ui_locale::effective_locale(ui_locale::load(store));
    let base = rust_i18n::t!(MIGRATED_NAME_KEY, locale = name).to_string();
    let name = theme::unique_theme_name(&base, themes, is_builtin_theme_name);
    themes.push(CustomTheme::new(name.clone(), live));
    ThemeRef::Custom(name)
}

/// Whether `look` shows what `live` showed: the same roundness and icon size,
/// and the same colours in every shade the user coloured, except `exempt`.
fn keeps_look(look: &Look, live: &Look, exempt: Option<Shade>) -> bool {
    look.corner_radius == live.corner_radius
        && look.icon_size == live.icon_size
        && [Shade::Dark, Shade::Light].into_iter().all(|shade| {
            let stored = live.colors.shade(shade);
            Some(shade) == exempt
                || stored.is_none_or(theme::ShadeOverrides::is_empty)
                || stored == look.colors.shade(shade)
        })
}

/// A built-in theme's id, product name or name in any app language, any case.
pub fn is_builtin_theme_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    theme::BUILTIN_THEMES.iter().any(|builtin| {
        builtin.id == lower
            || builtin
                .brand_name()
                .is_some_and(|brand| brand.to_lowercase() == lower)
            || builtin.brand_name().is_none() && {
                let key = builtin.locale_key();
                ui_locale::available_locales().iter().any(|locale| {
                    rust_i18n::t!(key.as_str(), locale = *locale).to_lowercase() == lower
                })
            }
    })
}

/// The colour picker panel last chosen; 0 (the gradient) by default.
pub fn load_picker_tab(store: &Store) -> usize {
    store
        .meta(PICKER_TAB_META_KEY)
        .ok()
        .flatten()
        .and_then(|text| text.parse::<usize>().ok())
        .filter(|tab| *tab <= 1)
        .unwrap_or(0)
}

pub fn save_picker_tab(store: &Store, tab: usize) {
    let _ = store.set_meta(PICKER_TAB_META_KEY, &tab.to_string());
}

fn serialize(settings: &AppearanceSettings) -> String {
    format!(
        "{COLOR_SCHEME_KEY}={}\n{APP_ICON_KEY}={}\n{THEME_KEY}={}\n{ZOOM_KEY}={}\n{CORNER_RADIUS_KEY}={}\n{ICON_SIZE_KEY}={}",
        settings.color_scheme.id,
        settings.app_icon.key(),
        settings.theme.key(),
        settings.zoom,
        settings.corner_radius,
        settings.icon_size
    )
}

fn parse(text: &str) -> AppearanceSettings {
    let mut settings = AppearanceSettings::default();
    for line in text.lines() {
        match line.split_once('=') {
            Some((COLOR_SCHEME_KEY, value)) => {
                if let Some(scheme) = theme::scheme_by_id(value) {
                    settings.color_scheme = scheme;
                }
            }
            Some((APP_ICON_KEY, value)) => {
                if let Some(icon) = AppIcon::from_key(value) {
                    settings.app_icon = icon;
                }
            }
            Some((THEME_KEY, value)) => {
                if let Some(choice) = ThemeChoice::from_key(value) {
                    settings.theme = choice;
                }
            }
            Some((ZOOM_KEY, value)) => {
                if let Ok(zoom) = value.parse::<f32>() {
                    settings.zoom = nearest_zoom_step(zoom);
                }
            }
            Some((CORNER_RADIUS_KEY, value)) => {
                if let Ok(scale) = value.parse::<f32>() {
                    settings.corner_radius = nearest_step(&CORNER_RADIUS_STEPS, scale, 1.);
                }
            }
            Some((ICON_SIZE_KEY, value)) => {
                if let Ok(scale) = value.parse::<f32>() {
                    settings.icon_size = nearest_step(&ICON_SIZE_STEPS, scale, 1.);
                }
            }
            _ => {}
        }
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_rusty_teams_look() {
        let settings = AppearanceSettings::default();
        assert_eq!(settings.color_scheme.id, "rusty-teams");
        assert_eq!(settings.app_icon, AppIcon::RustyTeams);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.zoom, 1.);
    }

    #[test]
    fn round_trips_every_field() {
        let settings = AppearanceSettings {
            color_scheme: theme::SCHEMES[1],
            app_icon: AppIcon::MicrosoftTeams,
            theme: ThemeChoice::FollowOperatingSystem,
            zoom: 1.25,
            corner_radius: 1.5,
            icon_size: 1.3,
        };
        assert_eq!(parse(&serialize(&settings)), settings);
    }

    #[test]
    fn unknown_values_fall_back_to_defaults() {
        assert_eq!(parse(""), AppearanceSettings::default());
        assert_eq!(
            parse("color_scheme=solarized\napp_icon=clippy\ntheme=sepia\nzoom=big\njunk"),
            AppearanceSettings::default()
        );
    }

    #[test]
    fn persists_in_store() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load(&store), AppearanceSettings::default());
        let changed = AppearanceSettings {
            color_scheme: theme::scheme_by_id("teams").unwrap(),
            app_icon: AppIcon::MicrosoftTeams,
            theme: ThemeChoice::Light,
            zoom: 0.9,
            corner_radius: 0.,
            icon_size: 1.15,
        };
        save(&store, &changed);
        assert_eq!(load(&store), changed);
    }

    #[test]
    fn older_settings_without_theme_and_zoom_keep_the_dark_default() {
        let settings = parse("color_scheme=teams\napp_icon=rusty-teams");
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.zoom, DEFAULT_ZOOM);
        assert_eq!(parse("zoom=1.3").zoom, 1.25);
    }

    #[test]
    fn follow_os_takes_dark_light_and_forced_contrast_from_the_system() {
        let follow = ThemeChoice::FollowOperatingSystem;
        let dark = SystemTheme {
            dark: true,
            high_contrast: false,
        };
        assert_eq!(follow.shade(dark), Shade::Dark);
        assert_eq!(follow.shade(SystemTheme::default()), Shade::Light);
        let forced = SystemTheme {
            dark: false,
            high_contrast: true,
        };
        assert_eq!(follow.shade(forced), Shade::HighContrast);
        assert_eq!(ThemeChoice::Light.shade(dark), Shade::Light);
        assert_eq!(ThemeChoice::HighContrast.shade(dark), Shade::HighContrast);
    }

    #[test]
    fn theme_keys_are_the_teams_option_keys() {
        let keys: Vec<_> = ThemeChoice::ALL.iter().map(|choice| choice.key()).collect();
        assert_eq!(keys, ["followOsTheme", "light", "dark", "contrast"]);
    }

    #[test]
    fn zoom_walks_the_steps_and_stops_at_both_ends() {
        assert_eq!(zoom_in(1.), 1.1);
        assert_eq!(zoom_out(1.), 0.9);
        assert_eq!(zoom_in(4.), 4.);
        assert_eq!(zoom_out(0.5), 0.5);
        assert_eq!(zoom_out(zoom_in(1.25)), 1.25);
        assert_eq!(zoom_percent(0.67), 67);
        assert_eq!(zoom_percent(1.1), 110);
        assert_eq!(zoom_percent(1.), 100);
    }

    #[test]
    fn roundness_and_icon_size_snap_to_their_steps() {
        let settings = parse("corner_radius=1.4\nicon_size=9\ncorner_radius=x");
        assert_eq!(settings.corner_radius, 1.5);
        assert_eq!(settings.icon_size, 1.3);
        let older = parse("color_scheme=teams");
        assert_eq!((older.corner_radius, older.icon_size), (1., 1.));
        let broken = parse("corner_radius=NaN\nicon_size=inf\nzoom=NaN");
        assert_eq!(
            (broken.corner_radius, broken.icon_size, broken.zoom),
            (1., 1., DEFAULT_ZOOM)
        );
        assert_eq!(
            corner_radius_label_key(0.),
            "settings.appearance.corner_radius.sharp"
        );
        assert_eq!(
            icon_size_label_key(1.),
            "settings.appearance.icon_size.default"
        );
    }

    fn state(store: &Store, settings: &AppearanceSettings, shown: Shade) -> ThemeState {
        load_theme_state(store, settings, shown)
    }

    fn legacy(store: &Store, key: &str, value: &str) {
        store.set_meta(key, value).unwrap();
    }

    #[test]
    fn a_fresh_start_chooses_the_scheme_as_it_is() {
        let store = Store::open_in_memory().unwrap();
        let settings = AppearanceSettings::default();
        let loaded = state(&store, &settings, Shade::Dark);
        assert!(loaded.themes.is_empty());
        assert_eq!(loaded.selected, ThemeRef::Builtin("rusty-teams"));
        assert_eq!(
            meta(&store, THEME_META_KEY),
            Some("builtin:rusty-teams".into())
        );
        let teams = AppearanceSettings {
            color_scheme: theme::scheme_by_id("teams").unwrap(),
            ..settings
        };
        let other = Store::open_in_memory().unwrap();
        assert_eq!(
            state(&other, &teams, Shade::Light).selected,
            ThemeRef::Builtin("teams")
        );
    }

    #[test]
    fn themes_and_the_selection_persist_and_are_validated() {
        let store = Store::open_in_memory().unwrap();
        let settings = AppearanceSettings::default();
        let mine = CustomTheme {
            name: "Mine".to_owned(),
            scheme: theme::default_scheme(),
            colors: BuiltinTheme::by_id("ocean").unwrap().colors(),
            corner_radius: 1.4,
            icon_size: 1.15,
        };
        save_themes(&store, std::slice::from_ref(&mine));
        save_selected_theme(&store, &ThemeRef::Custom("mine".to_owned()));
        let loaded = state(&store, &settings, Shade::Dark);
        assert_eq!(loaded.selected, ThemeRef::Custom("Mine".to_owned()));
        assert_eq!(loaded.themes[0].corner_radius, 1.5);
        assert_eq!(loaded.themes[0].colors, mine.colors);
        // A theme that is gone gives the scheme as it is.
        save_selected_theme(&store, &ThemeRef::Custom("Gone".to_owned()));
        assert_eq!(
            state(&store, &settings, Shade::Dark).selected,
            ThemeRef::Builtin("rusty-teams")
        );
        store.set_meta(THEMES_META_KEY, "{broken").unwrap();
        assert!(state(&store, &settings, Shade::Dark).themes.is_empty());
    }

    #[test]
    fn a_chosen_builtin_theme_stays_and_gains_its_other_variant() {
        let store = Store::open_in_memory().unwrap();
        let crimson = BuiltinTheme::by_id("crimson").unwrap();
        let colors = Customization {
            dark: crimson.colors().dark,
            ..Default::default()
        };
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        legacy(&store, LEGACY_DARK_THEME_META_KEY, "builtin:crimson");
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Light);
        assert_eq!(loaded.selected, ThemeRef::Builtin("crimson"));
        assert!(loaded.themes.is_empty());
        assert_eq!(meta(&store, LEGACY_COLORS_META_KEY), None);
        assert_eq!(meta(&store, LEGACY_DARK_THEME_META_KEY), None);
    }

    #[test]
    fn an_unchanged_retired_theme_becomes_the_closest_one() {
        let store = Store::open_in_memory().unwrap();
        let paper = theme::retired_theme("paper").unwrap();
        let colors = Customization {
            light: paper.overrides(),
            ..Default::default()
        };
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        legacy(&store, LEGACY_LIGHT_THEME_META_KEY, "builtin:paper");
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Light);
        assert_eq!(loaded.selected, ThemeRef::Builtin("ocean"));
        assert!(loaded.themes.is_empty());
        // The oldest single selection is read too.
        let older = Store::open_in_memory().unwrap();
        let sakura = Customization {
            light: theme::retired_theme("sakura").unwrap().overrides(),
            ..Default::default()
        };
        legacy(&older, LEGACY_COLORS_META_KEY, &sakura.to_json());
        legacy(&older, LEGACY_SELECTED_THEME_META_KEY, "builtin:sakura");
        assert_eq!(
            state(&older, &AppearanceSettings::default(), Shade::Dark).selected,
            ThemeRef::Builtin("crimson")
        );
    }

    #[test]
    fn an_edited_retired_theme_is_kept_as_an_own_theme() {
        let store = Store::open_in_memory().unwrap();
        let mut colors = Customization {
            dark: theme::retired_theme("ember").unwrap().overrides(),
            ..Default::default()
        };
        colors
            .dark
            .colors
            .insert(theme::ColorField::Accent, 0x123456);
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        legacy(&store, LEGACY_DARK_THEME_META_KEY, "builtin:ember");
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Dark);
        let ThemeRef::Custom(name) = &loaded.selected else {
            panic!("own theme expected, got {:?}", loaded.selected);
        };
        assert_eq!(
            theme::find_custom(&loaded.themes, name).unwrap().colors,
            colors
        );
    }

    #[test]
    fn a_theme_on_another_scheme_is_kept_as_an_own_theme() {
        let store = Store::open_in_memory().unwrap();
        let colors = Customization {
            dark: BuiltinTheme::by_id("crimson").unwrap().colors().dark,
            ..Default::default()
        };
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        legacy(&store, LEGACY_DARK_THEME_META_KEY, "builtin:crimson");
        let teams = AppearanceSettings {
            color_scheme: theme::scheme_by_id("teams").unwrap(),
            ..Default::default()
        };
        let loaded = state(&store, &teams, Shade::Dark);
        let ThemeRef::Custom(name) = &loaded.selected else {
            panic!("own theme expected, got {:?}", loaded.selected);
        };
        assert_eq!(
            theme::find_custom(&loaded.themes, name).unwrap().scheme.id,
            "teams"
        );
    }

    #[test]
    fn a_full_list_still_keeps_the_look_on_screen() {
        let store = Store::open_in_memory().unwrap();
        let full: Vec<_> = (0..theme::CUSTOM_THEMES_MAX)
            .map(|ix| CustomTheme {
                name: format!("Theme {ix}"),
                ..CustomTheme::new(String::new(), default_look())
            })
            .collect();
        save_themes(&store, &full);
        let mut colors = Customization::default();
        colors
            .dark
            .colors
            .insert(theme::ColorField::Accent, 0x123456);
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Dark);
        assert!(matches!(loaded.selected, ThemeRef::Custom(_)));
        assert_eq!(loaded.themes.len(), theme::CUSTOM_THEMES_MAX + 1);
        assert_eq!(
            state(&store, &AppearanceSettings::default(), Shade::Dark),
            loaded
        );
    }

    #[test]
    fn own_themes_named_like_a_builtin_one_get_a_number() {
        let store = Store::open_in_memory().unwrap();
        let mine = |name: &str| CustomTheme::new(name.to_owned(), default_look());
        save_themes(&store, &[mine("Teams"), mine("Ozean"), mine("Mine")]);
        save_selected_theme(&store, &ThemeRef::Custom("Teams".to_owned()));
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Dark);
        let names: Vec<_> = loaded
            .themes
            .iter()
            .map(|theme| theme.name.as_str())
            .collect();
        assert_eq!(names, ["Teams 2", "Ozean 2", "Mine"]);
        assert_eq!(loaded.selected, ThemeRef::Custom("Teams 2".to_owned()));
        assert!(is_builtin_theme_name("oceano"));
        assert!(is_builtin_theme_name(" rusty teams "));
        assert!(!is_builtin_theme_name("Mine"));
    }

    fn default_look() -> Look {
        theme::BUILTIN_THEMES[0].look()
    }

    #[test]
    fn a_saved_single_shade_theme_becomes_a_card_with_both_variants() {
        let store = Store::open_in_memory().unwrap();
        let mut dark = theme::ShadeOverrides::default();
        dark.colors.insert(theme::ColorField::Accent, 0x123456);
        let colors = Customization {
            dark: dark.clone(),
            ..Default::default()
        };
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        legacy(
            &store,
            THEMES_META_KEY,
            r##"[{"name":"Night","shade":"dark","colors":{"accent":"#123456"},"contrast":0}]"##,
        );
        legacy(&store, LEGACY_DARK_THEME_META_KEY, "saved:Night");
        let loaded = state(&store, &AppearanceSettings::default(), Shade::Dark);
        assert_eq!(loaded.selected, ThemeRef::Custom("Night".to_owned()));
        assert_eq!(loaded.themes[0].colors.dark, dark);
        assert!(loaded.themes[0].colors.light.is_empty());
        // Stored in the new form now.
        let again = state(&store, &AppearanceSettings::default(), Shade::Light);
        assert_eq!(again, loaded);
    }

    #[test]
    fn own_colours_without_a_matching_theme_become_an_own_theme() {
        let store = Store::open_in_memory().unwrap();
        let mut colors = Customization::default();
        colors
            .dark
            .colors
            .insert(theme::ColorField::Accent, 0x123456);
        colors.light.set_contrast(1);
        legacy(&store, LEGACY_COLORS_META_KEY, &colors.to_json());
        // The chosen theme no longer matches the edited colours.
        legacy(&store, LEGACY_DARK_THEME_META_KEY, "builtin:ocean");
        let settings = AppearanceSettings {
            corner_radius: 2.,
            ..Default::default()
        };
        let loaded = state(&store, &settings, Shade::Dark);
        let ThemeRef::Custom(name) = &loaded.selected else {
            panic!("own theme expected, got {:?}", loaded.selected);
        };
        let kept = theme::find_custom(&loaded.themes, name).unwrap();
        assert_eq!(kept.colors, colors);
        assert_eq!(kept.corner_radius, 2.);
        assert_eq!(kept.scheme.id, "rusty-teams");
        // Only roundness changed: kept as well.
        let rounder = Store::open_in_memory().unwrap();
        assert!(matches!(
            state(&rounder, &settings, Shade::Dark).selected,
            ThemeRef::Custom(_)
        ));
    }

    #[test]
    fn the_picker_tab_persists() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load_picker_tab(&store), 0);
        save_picker_tab(&store, 1);
        assert_eq!(load_picker_tab(&store), 1);
        store.set_meta(PICKER_TAB_META_KEY, "9").unwrap();
        assert_eq!(load_picker_tab(&store), 0);
    }

    #[test]
    fn both_icons_are_png() {
        for icon in AppIcon::ALL {
            assert!(icon.png().starts_with(b"\x89PNG"), "{}", icon.key());
        }
    }
}
