use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::color_picker::Hsv;
use gpui_kit::*;
use store::Store;

use crate::appearance::{self, AppIcon, AppearanceSettings, SystemTheme, ThemeChoice};
use crate::theme::{
    self, ColorField, ColorScheme, Customization, PRESETS, Preset, SavedTheme, Shade, ThemeRef,
    ThemeSlots,
};
use crate::zoom;

/// How long a colour must stay put before it is written to the settings DB.
const COLORS_SAVE_DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct ActiveAppearance {
    settings: AppearanceSettings,
    system: SystemTheme,
    colors: Customization,
    /// Counts colour changes, so a delayed save only runs for the latest one.
    colors_saves: u64,
    /// Where previewed colours still wait for their delayed save.
    colors_unsaved: Option<Arc<Store>>,
    themes: Vec<SavedTheme>,
    /// The theme chosen for dark and for light; editing the shown one and
    /// saving updates it.
    selected_themes: ThemeSlots,
    /// The theme chosen last in this session, to point out when it applies
    /// to the shade that is not shown.
    last_applied: Option<ThemeRef>,
    /// The panel every colour picker opens with.
    picker_tab: usize,
    /// Each picker's last colour as hue, saturation and value, so a grey or
    /// black keeps the hue it was picked with when Settings opens again.
    picked: BTreeMap<ColorField, Hsv>,
}

impl Global for ActiveAppearance {}

pub fn system_theme(appearance: WindowAppearance) -> SystemTheme {
    SystemTheme {
        dark: matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        high_contrast: appearance::system_high_contrast(),
    }
}

pub fn install(store: &Store, cx: &mut App) {
    let settings = appearance::load(store);
    let colors = appearance::load_colors(store);
    let themes = appearance::load_themes(store);
    let selected_themes = appearance::load_selected_themes(store, &themes);
    let picker_tab = appearance::load_picker_tab(store);
    let system = system_theme(cx.window_appearance());
    theme::set_customization(colors.clone());
    theme::set_active_scheme(settings.color_scheme.id);
    theme::set_active_shade(settings.theme.shade(system));
    theme::set_radius_scale(settings.corner_radius);
    theme::set_icon_scale(settings.icon_size);
    zoom::set_factor(settings.zoom);
    cx.set_global(ActiveAppearance {
        settings,
        system,
        colors,
        colors_saves: 0,
        colors_unsaved: None,
        themes,
        selected_themes,
        last_applied: None,
        picker_tab,
        picked: BTreeMap::new(),
    });
    // A theme's roundness and icon size follow its shade, as they did when it
    // was last shown.
    if follow_shown_theme(cx) {
        appearance::save(store, &current(cx));
    }
    // Quitting (closing the last window included) ends the process before a
    // delayed colour save runs.
    cx.on_app_quit(|cx| {
        flush_colors(cx);
        async {}
    })
    .detach();
}

pub fn current(cx: &App) -> AppearanceSettings {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.settings)
        .unwrap_or_default()
}

/// The user's own colours for dark and light.
pub fn colors(cx: &App) -> Customization {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.colors.clone())
        .unwrap_or_default()
}

/// Saves and paints new own colours in every window, call windows included.
pub fn set_colors(colors: Customization, store: &Store, cx: &mut App) {
    if !paint_colors(colors, cx) {
        return;
    }
    let active = cx.global_mut::<ActiveAppearance>();
    active.colors_saves = active.colors_saves.wrapping_add(1);
    active.colors_unsaved = None;
    appearance::save_colors(store, &active.colors);
}

/// Paints new own colours at once but saves them only after a pause, so a
/// slider drag repaints every step without writing the settings DB each time.
pub fn preview_colors(colors: Customization, store: &Arc<Store>, cx: &mut App) {
    if !paint_colors(colors, cx) {
        return;
    }
    let active = cx.global_mut::<ActiveAppearance>();
    active.colors_saves = active.colors_saves.wrapping_add(1);
    let pending = active.colors_saves;
    active.colors_unsaved = Some(store.clone());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(COLORS_SAVE_DELAY).await;
        cx.update(|cx| {
            if cx.global::<ActiveAppearance>().colors_saves == pending {
                flush_colors(cx);
            }
        });
    })
    .detach();
}

/// Writes previewed colours whose delayed save has not run yet.
pub fn flush_colors(cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() {
        return;
    }
    let active = cx.global_mut::<ActiveAppearance>();
    if let Some(store) = active.colors_unsaved.take() {
        appearance::save_colors(&store, &active.colors);
    }
}

/// `false` when nothing changed, so repeated identical events cost nothing.
fn paint_colors(colors: Customization, cx: &mut App) -> bool {
    match cx.try_global::<ActiveAppearance>() {
        Some(active) if active.colors != colors => {}
        _ => return false,
    }
    theme::set_customization(colors.clone());
    cx.global_mut::<ActiveAppearance>().colors = colors;
    theme::apply(cx);
    cx.refresh_windows();
    true
}

/// "Reset to system default": drops every own colour and the contrast step of
/// dark and light, the themes chosen for both and the roundness and icon size.
/// Saved themes stay.
pub fn reset_to_default(store: &Store, cx: &mut App) {
    set_colors(Customization::default(), store, cx);
    for shade in [Shade::Dark, Shade::Light] {
        set_selected_theme(shade, None, store, cx);
    }
    let defaults = AppearanceSettings::default();
    set_corner_radius(defaults.corner_radius, store, cx);
    set_icon_size(defaults.icon_size, store, cx);
    if cx.has_global::<ActiveAppearance>() {
        cx.global_mut::<ActiveAppearance>().last_applied = None;
    }
}

/// Whether "Reset to system default" has anything to reset.
pub fn differs_from_default(cx: &App) -> bool {
    let Some(active) = cx.try_global::<ActiveAppearance>() else {
        return false;
    };
    let defaults = AppearanceSettings::default();
    active.colors != Customization::default()
        || active.selected_themes != ThemeSlots::default()
        || active.settings.corner_radius != defaults.corner_radius
        || active.settings.icon_size != defaults.icon_size
}

pub fn saved_themes(cx: &App) -> Vec<SavedTheme> {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.themes.clone())
        .unwrap_or_default()
}

/// The themes chosen for dark and for light.
pub fn selected_themes(cx: &App) -> ThemeSlots {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.selected_themes.clone())
        .unwrap_or_default()
}

/// The theme chosen for the shade on screen; none in high contrast.
pub fn shown_theme(cx: &App) -> Option<ThemeRef> {
    selected_themes(cx).get(theme::shade()).cloned()
}

/// The theme chosen last in this session when it is made for the shade that
/// is not shown, with that shade.
pub fn applied_elsewhere(cx: &App) -> Option<(ThemeRef, Shade)> {
    let active = cx.try_global::<ActiveAppearance>()?;
    let theme = active.last_applied.clone()?;
    let shade = theme.shade(&active.themes)?;
    (shade != theme::shade() && theme::shade() != Shade::HighContrast).then_some((theme, shade))
}

fn set_selected_theme(shade: Shade, selected: Option<ThemeRef>, store: &Store, cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() || selected_themes(cx).get(shade) == selected.as_ref() {
        return;
    }
    appearance::save_selected_theme(store, shade, selected.as_ref());
    if let Some(slot) = cx
        .global_mut::<ActiveAppearance>()
        .selected_themes
        .slot_mut(shade)
    {
        *slot = selected;
    }
}

/// What a theme sets: its shade, the colours of that shade, and roundness and
/// icon size when it carries them.
fn theme_look(theme: &ThemeRef, cx: &App) -> Option<SavedTheme> {
    match theme {
        ThemeRef::Builtin(id) => Preset::by_id(id).map(|preset| SavedTheme {
            name: String::new(),
            shade: preset.shade,
            overrides: preset.overrides(),
            corner_radius: None,
            icon_size: None,
        }),
        ThemeRef::Saved(name) => theme::find_saved(&saved_themes(cx), name).cloned(),
    }
}

/// Applies a theme to its own shade: sets that shade's colours (the other
/// shade keeps its own) and makes it the theme for that shade. The Theme
/// setting (dark, light or following the system) never changes; roundness
/// and icon size apply once the theme's shade shows.
pub fn apply_theme(theme: ThemeRef, store: &Store, cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() {
        return;
    }
    let Some(look) = theme_look(&theme, cx) else {
        return;
    };
    flush_colors(cx);
    let mut colors = self::colors(cx);
    if let Some(shade) = colors.shade_mut(look.shade) {
        *shade = look.overrides;
    }
    set_colors(colors, store, cx);
    set_selected_theme(look.shade, Some(theme.clone()), store, cx);
    cx.global_mut::<ActiveAppearance>().last_applied = Some(theme);
    if look.shade == theme::shade() {
        if let Some(scale) = look.corner_radius {
            set_corner_radius(scale, store, cx);
        }
        if let Some(scale) = look.icon_size {
            set_icon_size(scale, store, cx);
        }
    }
}

/// Takes the roundness and icon size of the theme chosen for the shade on
/// screen, in memory only. `true` when that changed something.
fn follow_shown_theme(cx: &mut App) -> bool {
    let Some(look) = shown_theme(cx).and_then(|theme| theme_look(&theme, cx)) else {
        return false;
    };
    let settings = current(cx);
    let next = AppearanceSettings {
        corner_radius: look.corner_radius.unwrap_or(settings.corner_radius),
        icon_size: look.icon_size.unwrap_or(settings.icon_size),
        ..settings
    };
    if next == settings {
        return false;
    }
    theme::set_radius_scale(next.corner_radius);
    theme::set_icon_scale(next.icon_size);
    cx.global_mut::<ActiveAppearance>().settings = next;
    true
}

/// Whether the look on screen differs from the theme chosen for its shade, so
/// it can be saved. Showing the other shade never counts as a change.
pub fn selected_theme_modified(cx: &App) -> bool {
    let shade = theme::shade();
    let Some(look) = shown_theme(cx).and_then(|theme| theme_look(&theme, cx)) else {
        return false;
    };
    let settings = current(cx);
    let colors = self::colors(cx);
    colors.shade(shade) != Some(&look.overrides)
        || look
            .corner_radius
            .is_some_and(|scale| scale != settings.corner_radius)
        || look
            .icon_size
            .is_some_and(|scale| scale != settings.icon_size)
}

/// Why a typed name cannot be saved for the shade on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeNameError {
    /// Empty or only spaces.
    Empty,
    /// Longer than [`theme::THEME_NAME_MAX`] or with control characters.
    Invalid,
    /// The name of a built-in theme.
    Builtin,
    /// A saved theme of the other shade has this name.
    OtherShade(Shade),
    /// The list is full and the name is new.
    Full,
}

/// The cleaned name `raw` would be saved under for the shade on screen.
pub fn check_theme_name(raw: &str, cx: &App) -> Result<String, ThemeNameError> {
    if raw.trim().is_empty() {
        return Err(ThemeNameError::Empty);
    }
    let name = theme::clean_theme_name(raw).ok_or(ThemeNameError::Invalid)?;
    let lower = name.to_lowercase();
    if PRESETS.iter().any(|preset| {
        preset.id == lower || crate::i18n::tr(&preset.locale_key()).to_lowercase() == lower
    }) {
        return Err(ThemeNameError::Builtin);
    }
    let themes = saved_themes(cx);
    match theme::find_saved(&themes, &name) {
        Some(existing) if existing.shade != theme::shade() => {
            Err(ThemeNameError::OtherShade(existing.shade))
        }
        Some(_) => Ok(name),
        None if themes.len() >= theme::SAVED_THEMES_MAX => Err(ThemeNameError::Full),
        None => Ok(name),
    }
}

/// Saves the shown look under `name` as a theme of the shade on screen and
/// chooses it for that shade: a saved theme of that name (any case) is
/// updated, otherwise a new one is added. `None` in high contrast, which has
/// no own colours, or when [`check_theme_name`] refuses the name.
pub fn save_theme(name: &str, store: &Store, cx: &mut App) -> Option<ThemeRef> {
    let name = check_theme_name(name, cx).ok()?;
    let shade = theme::shade();
    let overrides = self::colors(cx).shade(shade)?.clone();
    let settings = current(cx);
    let mut themes = saved_themes(cx);
    // An existing name keeps its spelling; names are unique ignoring case.
    let saved_name = theme::find_saved(&themes, &name).map_or(name, |saved| saved.name.clone());
    let theme = SavedTheme {
        name: saved_name.clone(),
        shade,
        overrides,
        corner_radius: Some(settings.corner_radius),
        icon_size: Some(settings.icon_size),
    };
    match themes.iter_mut().find(|saved| saved.name == saved_name) {
        Some(existing) => *existing = theme,
        None => themes.push(theme),
    }
    appearance::save_themes(store, &themes);
    cx.global_mut::<ActiveAppearance>().themes = themes;
    let selected = ThemeRef::Saved(saved_name);
    set_selected_theme(shade, Some(selected.clone()), store, cx);
    cx.global_mut::<ActiveAppearance>().last_applied = Some(selected.clone());
    Some(selected)
}

/// Deletes a saved theme; the look on screen stays as it is.
pub fn delete_theme(name: &str, store: &Store, cx: &mut App) {
    let mut themes = saved_themes(cx);
    let Some(deleted) = theme::find_saved(&themes, name).cloned() else {
        return;
    };
    themes.retain(|theme| theme.name != deleted.name);
    appearance::save_themes(store, &themes);
    let deleted_ref = ThemeRef::Saved(deleted.name);
    let active = cx.global_mut::<ActiveAppearance>();
    active.themes = themes;
    if active.last_applied.as_ref() == Some(&deleted_ref) {
        active.last_applied = None;
    }
    if selected_themes(cx).get(deleted.shade) == Some(&deleted_ref) {
        set_selected_theme(deleted.shade, None, store, cx);
    }
}

/// The hue, saturation and value a picker last had for `field`.
pub fn picked_hsv(field: ColorField, cx: &App) -> Option<Hsv> {
    cx.try_global::<ActiveAppearance>()
        .and_then(|active| active.picked.get(&field).copied())
}

/// Remembers a picker's colour as hue, saturation and value for this session.
pub fn remember_picked_hsv(field: ColorField, hsv: Hsv, cx: &mut App) {
    if cx.has_global::<ActiveAppearance>() {
        cx.global_mut::<ActiveAppearance>()
            .picked
            .insert(field, hsv);
    }
}

/// The colour picker panel (gradient or grid) every picker opens with.
pub fn picker_tab(cx: &App) -> usize {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.picker_tab)
        .unwrap_or_default()
}

pub fn set_picker_tab(tab: usize, store: &Store, cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() || picker_tab(cx) == tab {
        return;
    }
    appearance::save_picker_tab(store, tab);
    cx.global_mut::<ActiveAppearance>().picker_tab = tab;
}

pub fn set_corner_radius(scale: f32, store: &Store, cx: &mut App) {
    let settings = AppearanceSettings {
        corner_radius: scale,
        ..current(cx)
    };
    store_settings(settings, store, cx);
    theme::set_radius_scale(scale);
    theme::apply(cx);
    cx.refresh_windows();
}

pub fn set_icon_size(scale: f32, store: &Store, cx: &mut App) {
    let settings = AppearanceSettings {
        icon_size: scale,
        ..current(cx)
    };
    store_settings(settings, store, cx);
    theme::set_icon_scale(scale);
    cx.refresh_windows();
}

fn system(cx: &App) -> SystemTheme {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.system)
        .unwrap_or_default()
}

fn store_settings(settings: AppearanceSettings, store: &Store, cx: &mut App) {
    appearance::save(store, &settings);
    if cx.has_global::<ActiveAppearance>() {
        cx.global_mut::<ActiveAppearance>().settings = settings;
    } else {
        cx.set_global(ActiveAppearance {
            settings,
            ..Default::default()
        });
    }
}

/// Shows the chosen scheme and shade. `true` when the shown theme brought
/// another roundness or icon size, which is then only in memory.
fn restyle(cx: &mut App) -> bool {
    let active = cx.global::<ActiveAppearance>();
    let shade = active.settings.theme.shade(active.system);
    let scheme = active.settings.color_scheme.id;
    let mut scales = false;
    if theme::scheme().id != scheme || theme::shade() != shade {
        let shade_changed = theme::shade() != shade;
        theme::set_active_scheme(scheme);
        theme::set_active_shade(shade);
        scales = shade_changed && follow_shown_theme(cx);
        theme::apply(cx);
    }
    cx.refresh_windows();
    scales
}

pub fn set_color_scheme(scheme: &'static ColorScheme, store: &Store, cx: &mut App) {
    let settings = AppearanceSettings {
        color_scheme: scheme,
        ..current(cx)
    };
    store_settings(settings, store, cx);
    restyle(cx);
}

pub fn set_theme(choice: ThemeChoice, store: &Store, cx: &mut App) {
    let settings = AppearanceSettings {
        theme: choice,
        ..current(cx)
    };
    store_settings(settings, store, cx);
    if restyle(cx) {
        appearance::save(store, &current(cx));
    }
}

pub fn system_appearance_changed(appearance: WindowAppearance, cx: &mut App) {
    let system = system_theme(appearance);
    if cx.try_global::<ActiveAppearance>().is_none() || self::system(cx) == system {
        return;
    }
    cx.global_mut::<ActiveAppearance>().system = system;
    restyle(cx);
}

pub fn set_app_icon(icon: AppIcon, store: &Store, cx: &mut App) {
    let settings = AppearanceSettings {
        app_icon: icon,
        ..current(cx)
    };
    store_settings(settings, store, cx);
    cx.refresh_windows();
}

/// The dock and app grid show the `.desktop` icon; it follows the chosen app icon.
#[cfg(target_os = "linux")]
pub fn show_app_icon_on_desktop(cx: &App) {
    static ALTERNATIVES: std::sync::LazyLock<Vec<&'static [u8]>> = std::sync::LazyLock::new(|| {
        AppIcon::ALL
            .into_iter()
            .filter(|icon| *icon != AppIcon::default())
            .map(AppIcon::png)
            .collect()
    });
    let icon = current(cx).app_icon;
    app_base::linux_desktop::show_app_icon(
        icon.png(),
        icon == AppIcon::default(),
        ALTERNATIVES.as_slice(),
    );
}

pub fn set_zoom(zoom: f32, store: &Store, cx: &mut App) -> bool {
    let current = current(cx);
    if (current.zoom - zoom).abs() < f32::EPSILON {
        return false;
    }
    let settings = AppearanceSettings { zoom, ..current };
    store_settings(settings, store, cx);
    zoom::set_factor(zoom);
    cx.refresh_windows();
    true
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, MutexGuard};

    use gpui_kit::{TestAppContext, WindowAppearance};
    use store::Store;

    use super::{
        ThemeNameError, applied_elsewhere, apply_theme, check_theme_name, current, delete_theme,
        flush_colors, install, picker_tab, preview_colors, reset_to_default, save_theme,
        selected_theme_modified, selected_themes, set_app_icon, set_color_scheme, set_colors,
        set_corner_radius, set_icon_size, set_picker_tab, set_theme, set_zoom, shown_theme,
        system_appearance_changed,
    };
    use crate::appearance::{self, AppIcon, AppearanceSettings, ThemeChoice};
    use crate::theme::{self, Shade};

    /// The active scheme and shade are process-wide (`theme::set_active_scheme` and
    /// friends), and every test here writes and reads them end to end. The harness
    /// runs tests in parallel threads, so without this lock a sibling `install()`
    /// resets the scheme to the default between one test's write and its assertion.
    static THEME_STATE: Mutex<()> = Mutex::new(());

    /// Holds the lock and keeps roundness and icon size on this thread, so
    /// parallel layout tests never see a test step; dropping it (a panic
    /// included) clears the overrides and the own colours again.
    struct ThemeState {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for ThemeState {
        fn drop(&mut self) {
            theme::set_thread_radius_scale(None);
            theme::set_thread_icon_scale(None);
            theme::set_customization(theme::Customization::default());
        }
    }

    fn theme_state() -> ThemeState {
        let guard = THEME_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        theme::set_thread_radius_scale(Some(1.));
        theme::set_thread_icon_scale(Some(1.));
        ThemeState { _lock: guard }
    }

    #[gpui_kit::test]
    fn switching_saves_and_applies_live(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            theme::set_thread_scheme(None);
            theme::set_thread_shade(None);
            assert_eq!(current(cx), AppearanceSettings::default());
            let teams = theme::scheme_by_id("teams").expect("teams scheme");
            set_color_scheme(teams, &store, cx);
            set_app_icon(AppIcon::MicrosoftTeams, &store, cx);
            assert_eq!(theme::scheme().id, "teams");
            assert_eq!(theme::accent(), theme::color(teams.dark.accent));
            assert_eq!(appearance::load(&store), current(cx));
            assert_eq!(current(cx).app_icon, AppIcon::MicrosoftTeams);
            set_theme(ThemeChoice::Light, &store, cx);
            assert_eq!(theme::shade(), Shade::Light);
            assert_eq!(theme::background(), theme::color(teams.light.background));
            assert_eq!(appearance::load(&store).theme, ThemeChoice::Light);
            set_color_scheme(theme::default_scheme(), &store, cx);
            set_theme(ThemeChoice::Dark, &store, cx);
            assert_eq!(theme::scheme().id, "rusty-teams");
            assert_eq!(theme::shade(), Shade::Dark);
        });
    }

    #[gpui_kit::test]
    fn follow_os_tracks_the_window_appearance_at_runtime(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_theme(ThemeChoice::FollowOperatingSystem, &store, cx);
            system_appearance_changed(WindowAppearance::Dark, cx);
            assert_eq!(theme::shade(), Shade::Dark);
            system_appearance_changed(WindowAppearance::Light, cx);
            assert_eq!(theme::shade(), Shade::Light);
            set_theme(ThemeChoice::Dark, &store, cx);
            system_appearance_changed(WindowAppearance::Light, cx);
            assert_eq!(theme::shade(), Shade::Dark);
        });
    }

    #[gpui_kit::test]
    fn own_colors_apply_live_per_shade_and_high_contrast_ignores_them(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            let base = theme::default_scheme();
            let mut colors = theme::Customization::default();
            colors
                .dark
                .colors
                .insert(theme::ColorField::Accent, 0x123456);
            set_colors(colors.clone(), &store, cx);
            assert_eq!(theme::accent(), theme::color(0x123456));
            assert_eq!(appearance::load_colors(&store), colors);
            assert_eq!(super::colors(cx), colors);
            set_theme(ThemeChoice::Light, &store, cx);
            assert_eq!(theme::accent(), theme::color(base.light.accent));
            set_theme(ThemeChoice::HighContrast, &store, cx);
            assert_eq!(theme::accent(), theme::color(theme::HIGH_CONTRAST.accent));
            set_theme(ThemeChoice::Dark, &store, cx);
            assert_eq!(theme::accent(), theme::color(0x123456));
            set_colors(theme::Customization::default(), &store, cx);
            assert_eq!(theme::accent(), theme::color(base.dark.accent));
        });
    }

    #[gpui_kit::test]
    fn previewed_colors_are_saved_by_a_flush_before_the_delay(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            let mut colors = theme::Customization::default();
            colors
                .dark
                .colors
                .insert(theme::ColorField::Accent, 0x123456);
            preview_colors(colors.clone(), &store, cx);
            assert_eq!(
                appearance::load_colors(&store),
                theme::Customization::default()
            );
            flush_colors(cx);
            assert_eq!(appearance::load_colors(&store), colors);
            set_colors(theme::Customization::default(), &store, cx);
        });
    }

    #[gpui_kit::test]
    fn themes_apply_save_update_and_delete(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_theme(ThemeChoice::Light, &store, cx);
            let paper = theme::ThemeRef::Builtin("paper");
            apply_theme(paper.clone(), &store, cx);
            assert_eq!(shown_theme(cx), Some(paper));
            assert!(!selected_theme_modified(cx));
            let preset = theme::Preset::by_id("paper").expect("paper preset");
            assert_eq!(super::colors(cx).light, preset.overrides());

            let mut colors = super::colors(cx);
            colors
                .light
                .colors
                .insert(theme::ColorField::Accent, 0x123456);
            set_colors(colors, &store, cx);
            assert!(selected_theme_modified(cx));
            let mine = save_theme(" Mine ", &store, cx).expect("saved");
            assert_eq!(mine, theme::ThemeRef::Saved("Mine".to_owned()));
            assert!(!selected_theme_modified(cx));
            assert_eq!(appearance::load_themes(&store).len(), 1);

            set_corner_radius(2., &store, cx);
            assert!(selected_theme_modified(cx));
            save_theme("mine", &store, cx).expect("updated");
            let saved = appearance::load_themes(&store);
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].name, "Mine");
            assert_eq!(saved[0].corner_radius, Some(2.));

            reset_to_default(&store, cx);
            assert_eq!(super::colors(cx), theme::Customization::default());
            assert_eq!(selected_themes(cx), theme::ThemeSlots::default());
            assert_eq!(current(cx).corner_radius, 1.);
            apply_theme(mine.clone(), &store, cx);
            assert_eq!(current(cx).corner_radius, 2.);
            assert_eq!(
                super::colors(cx)
                    .light
                    .colors
                    .get(&theme::ColorField::Accent),
                Some(&0x123456)
            );
            delete_theme("MINE", &store, cx);
            assert!(appearance::load_themes(&store).is_empty());
            assert_eq!(shown_theme(cx), None);
            assert_eq!(
                appearance::load_selected_themes(&store, &[]),
                theme::ThemeSlots::default()
            );
            reset_to_default(&store, cx);
            set_theme(ThemeChoice::Dark, &store, cx);
        });
    }

    #[gpui_kit::test]
    fn each_shade_keeps_its_theme_and_the_theme_setting_stays(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_theme(ThemeChoice::FollowOperatingSystem, &store, cx);
            system_appearance_changed(WindowAppearance::Dark, cx);
            let (ocean, paper) = (
                theme::ThemeRef::Builtin("ocean"),
                theme::ThemeRef::Builtin("paper"),
            );
            apply_theme(ocean.clone(), &store, cx);
            apply_theme(paper.clone(), &store, cx);
            assert_eq!(current(cx).theme, ThemeChoice::FollowOperatingSystem);
            assert_eq!(theme::shade(), Shade::Dark);
            assert_eq!(applied_elsewhere(cx), Some((paper.clone(), Shade::Light)));
            assert_eq!(shown_theme(cx), Some(ocean.clone()));
            assert!(!selected_theme_modified(cx));
            system_appearance_changed(WindowAppearance::Light, cx);
            assert_eq!(shown_theme(cx), Some(paper.clone()));
            assert!(!selected_theme_modified(cx));
            assert_eq!(applied_elsewhere(cx), None);
            let slots = appearance::load_selected_themes(&store, &[]);
            assert_eq!((slots.dark, slots.light), (Some(ocean), Some(paper)));
            reset_to_default(&store, cx);
            set_theme(ThemeChoice::Dark, &store, cx);
        });
    }

    #[gpui_kit::test]
    fn saving_never_retags_a_theme_of_the_other_shade(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_theme(ThemeChoice::Dark, &store, cx);
            apply_theme(theme::ThemeRef::Builtin("ocean"), &store, cx);
            save_theme("Night", &store, cx).expect("saved");
            set_corner_radius(2., &store, cx);
            set_theme(ThemeChoice::Light, &store, cx);
            assert_eq!(
                check_theme_name("night", cx),
                Err(ThemeNameError::OtherShade(Shade::Dark))
            );
            assert_eq!(save_theme("night", &store, cx), None);
            assert_eq!(appearance::load_themes(&store)[0].shade, Shade::Dark);
            assert_eq!(check_theme_name("  ", cx), Err(ThemeNameError::Empty));
            assert_eq!(
                check_theme_name(&"x".repeat(theme::THEME_NAME_MAX + 1), cx),
                Err(ThemeNameError::Invalid)
            );
            assert_eq!(check_theme_name("OCEAN", cx), Err(ThemeNameError::Builtin));
            // Back in dark, the theme's own roundness returns and it is unchanged.
            set_theme(ThemeChoice::Dark, &store, cx);
            assert_eq!(current(cx).corner_radius, 1.);
            assert!(!selected_theme_modified(cx));
            reset_to_default(&store, cx);
        });
    }

    #[gpui_kit::test]
    fn the_picker_tab_is_remembered(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            assert_eq!(picker_tab(cx), 0);
            set_picker_tab(1, &store, cx);
            assert_eq!(appearance::load_picker_tab(&store), 1);
            install(&store, cx);
            assert_eq!(picker_tab(cx), 1);
        });
    }

    #[gpui_kit::test]
    fn roundness_and_icon_size_are_saved_and_applied(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_corner_radius(2., &store, cx);
            set_icon_size(1.3, &store, cx);
            assert_eq!(theme::radius_scale(), 2.);
            assert_eq!(theme::icon_scale(), 1.3);
            let saved = appearance::load(&store);
            assert_eq!((saved.corner_radius, saved.icon_size), (2., 1.3));
        });
    }

    #[gpui_kit::test]
    fn zoom_is_saved_and_unchanged_steps_report_nothing(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = Store::open_in_memory().expect("in-memory store");
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            assert!(set_zoom(1.25, &store, cx));
            assert!(!set_zoom(1.25, &store, cx));
            assert_eq!(appearance::load(&store).zoom, 1.25);
            assert!(set_zoom(1., &store, cx));
        });
    }
}
