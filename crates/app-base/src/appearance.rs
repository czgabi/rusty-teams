use store::Store;

use crate::theme::{self, ColorScheme, Customization, SavedTheme, Shade, ThemeRef, ThemeSlots};

const META_KEY: &str = "appearance.settings";
/// Own colours, stored next to the other appearance settings as JSON.
const COLORS_META_KEY: &str = "appearance.colors";
/// Themes the user saved, a JSON list.
const THEMES_META_KEY: &str = "appearance.themes";
/// The one theme selection of earlier versions, see [`ThemeRef::key`]; moved
/// into the slot of its shade on load.
const SELECTED_THEME_META_KEY: &str = "appearance.theme_selected";
/// The theme chosen for dark, see [`ThemeRef::key`].
const DARK_THEME_META_KEY: &str = "appearance.theme_dark";
/// The theme chosen for light, see [`ThemeRef::key`].
const LIGHT_THEME_META_KEY: &str = "appearance.theme_light";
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

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::FollowOperatingSystem => "Follow operating system theme",
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::HighContrast => "High contrast",
        }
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

/// A missing or unreadable entry gives the built-in colours.
pub fn load_colors(store: &Store) -> Customization {
    store
        .meta(COLORS_META_KEY)
        .ok()
        .flatten()
        .map(|text| Customization::from_json(&text))
        .unwrap_or_default()
}

pub fn save_colors(store: &Store, colors: &Customization) {
    let _ = store.set_meta(COLORS_META_KEY, &colors.to_json());
}

/// Saved themes, validated: bad entries are skipped and roundness and icon
/// size snap to their steps.
pub fn load_themes(store: &Store) -> Vec<SavedTheme> {
    let mut themes = store
        .meta(THEMES_META_KEY)
        .ok()
        .flatten()
        .map(|text| theme::themes_from_json(&text))
        .unwrap_or_default();
    for theme in &mut themes {
        theme.corner_radius = theme
            .corner_radius
            .map(|scale| nearest_step(&CORNER_RADIUS_STEPS, scale, 1.));
        theme.icon_size = theme
            .icon_size
            .map(|scale| nearest_step(&ICON_SIZE_STEPS, scale, 1.));
    }
    themes
}

pub fn save_themes(store: &Store, themes: &[SavedTheme]) {
    let _ = store.set_meta(THEMES_META_KEY, &theme::themes_to_json(themes));
}

fn slot_meta_key(shade: Shade) -> Option<&'static str> {
    match shade {
        Shade::Dark => Some(DARK_THEME_META_KEY),
        Shade::Light => Some(LIGHT_THEME_META_KEY),
        Shade::HighContrast => None,
    }
}

/// The themes chosen for dark and light, each only while it still exists and
/// is made for its slot's shade. A selection saved by an earlier version moves
/// into the slot of its shade once.
pub fn load_selected_themes(store: &Store, themes: &[SavedTheme]) -> ThemeSlots {
    let meta = |key: &str| {
        store
            .meta(key)
            .ok()
            .flatten()
            .filter(|text| !text.is_empty())
    };
    let mut slots = ThemeSlots::default();
    for shade in [Shade::Dark, Shade::Light] {
        let Some(key) = slot_meta_key(shade).and_then(meta) else {
            continue;
        };
        let theme =
            ThemeRef::from_key(&key, themes).filter(|theme| theme.shade(themes) == Some(shade));
        if let Some(slot) = slots.slot_mut(shade) {
            *slot = theme;
        }
    }
    if let Some(key) = meta(SELECTED_THEME_META_KEY) {
        if let Some(theme) = ThemeRef::from_key(&key, themes)
            && let Some(shade) = theme.shade(themes)
            && let Some(slot) = slots.slot_mut(shade)
            && slot.is_none()
        {
            save_selected_theme(store, shade, Some(&theme));
            *slot = Some(theme);
        }
        let _ = store.set_meta(SELECTED_THEME_META_KEY, "");
    }
    slots
}

/// Saves the theme chosen for `shade`; high contrast has no slot.
pub fn save_selected_theme(store: &Store, shade: Shade, selected: Option<&ThemeRef>) {
    let Some(meta_key) = slot_meta_key(shade) else {
        return;
    };
    let key = selected.map(ThemeRef::key).unwrap_or_default();
    let _ = store.set_meta(meta_key, &key);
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

    #[test]
    fn colors_persist_and_a_corrupt_entry_gives_the_defaults() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load_colors(&store), Customization::default());
        let mut colors = Customization::default();
        colors
            .light
            .colors
            .insert(theme::ColorField::Accent, 0x336699);
        colors.dark.set_contrast(-1);
        save_colors(&store, &colors);
        assert_eq!(load_colors(&store), colors);
        store.set_meta(COLORS_META_KEY, "{broken").unwrap();
        assert_eq!(load_colors(&store), Customization::default());
    }

    #[test]
    fn themes_selection_and_picker_tab_persist() {
        let store = Store::open_in_memory().unwrap();
        assert!(load_themes(&store).is_empty());
        assert_eq!(load_selected_themes(&store, &[]), ThemeSlots::default());
        assert_eq!(load_picker_tab(&store), 0);
        let mut overrides = theme::ShadeOverrides::default();
        overrides.colors.insert(theme::ColorField::Accent, 0x336699);
        let saved = SavedTheme {
            name: "Mine".to_owned(),
            shade: Shade::Light,
            overrides,
            corner_radius: Some(1.4),
            icon_size: Some(1.15),
        };
        save_themes(&store, std::slice::from_ref(&saved));
        let loaded = load_themes(&store);
        assert_eq!(loaded[0].corner_radius, Some(1.5));
        assert_eq!(loaded[0].overrides, saved.overrides);
        let mine = ThemeRef::Saved("Mine".to_owned());
        let ocean = ThemeRef::Builtin("ocean");
        save_selected_theme(&store, Shade::Light, Some(&mine));
        save_selected_theme(&store, Shade::Dark, Some(&ocean));
        let slots = load_selected_themes(&store, &loaded);
        assert_eq!(slots.light, Some(mine.clone()));
        assert_eq!(slots.dark, Some(ocean.clone()));
        assert_eq!(load_selected_themes(&store, &[]).light, None);
        // A theme in the slot of the other shade is not taken.
        save_selected_theme(&store, Shade::Dark, Some(&mine));
        assert_eq!(load_selected_themes(&store, &loaded).dark, None);
        save_selected_theme(&store, Shade::Dark, None);
        save_selected_theme(&store, Shade::Light, None);
        assert_eq!(load_selected_themes(&store, &loaded), ThemeSlots::default());
        save_picker_tab(&store, 1);
        assert_eq!(load_picker_tab(&store), 1);
        store.set_meta(PICKER_TAB_META_KEY, "9").unwrap();
        assert_eq!(load_picker_tab(&store), 0);
        store.set_meta(THEMES_META_KEY, "{broken").unwrap();
        assert!(load_themes(&store).is_empty());
    }

    #[test]
    fn an_old_single_selection_moves_into_its_shade() {
        let store = Store::open_in_memory().unwrap();
        store
            .set_meta(SELECTED_THEME_META_KEY, &ThemeRef::Builtin("paper").key())
            .unwrap();
        let slots = load_selected_themes(&store, &[]);
        assert_eq!(slots.light, Some(ThemeRef::Builtin("paper")));
        assert_eq!(slots.dark, None);
        assert_eq!(
            store.meta(SELECTED_THEME_META_KEY).unwrap().as_deref(),
            Some("")
        );
        assert_eq!(load_selected_themes(&store, &[]), slots);
    }

    #[test]
    fn both_icons_are_png() {
        for icon in AppIcon::ALL {
            assert!(icon.png().starts_with(b"\x89PNG"), "{}", icon.key());
        }
    }
}
