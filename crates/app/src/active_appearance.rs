use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use store::Store;

use crate::appearance::{self, AppIcon, AppearanceSettings, SystemTheme, ThemeChoice};
use crate::theme::{self, ColorScheme, Customization, Preset, SavedTheme, Shade, ThemeRef};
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
    /// The theme applied last; editing it and saving updates it.
    selected_theme: Option<ThemeRef>,
    /// The panel every colour picker opens with.
    picker_tab: usize,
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
    let selected_theme = appearance::load_selected_theme(store, &themes);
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
        selected_theme,
        picker_tab,
    });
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

/// Drops every own colour and the contrast step of dark and light, and
/// forgets the selected theme.
pub fn reset_colors(store: &Store, cx: &mut App) {
    set_colors(Customization::default(), store, cx);
    set_selected_theme(None, store, cx);
}

pub fn saved_themes(cx: &App) -> Vec<SavedTheme> {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.themes.clone())
        .unwrap_or_default()
}

pub fn selected_theme(cx: &App) -> Option<ThemeRef> {
    cx.try_global::<ActiveAppearance>()
        .and_then(|active| active.selected_theme.clone())
}

fn set_selected_theme(selected: Option<ThemeRef>, store: &Store, cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() || selected_theme(cx) == selected {
        return;
    }
    appearance::save_selected_theme(store, selected.as_ref());
    cx.global_mut::<ActiveAppearance>().selected_theme = selected;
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

/// Applies a theme: switches to its shade when another one shows, then sets
/// its colours (the other shade keeps its own) and its roundness and size.
pub fn apply_theme(theme: ThemeRef, store: &Store, cx: &mut App) {
    let Some(look) = theme_look(&theme, cx) else {
        return;
    };
    flush_colors(cx);
    if theme::shade() != look.shade {
        let choice = if look.shade == Shade::Light {
            ThemeChoice::Light
        } else {
            ThemeChoice::Dark
        };
        set_theme(choice, store, cx);
    }
    let mut colors = self::colors(cx);
    if let Some(shade) = colors.shade_mut(look.shade) {
        *shade = look.overrides;
    }
    set_colors(colors, store, cx);
    if let Some(scale) = look.corner_radius {
        set_corner_radius(scale, store, cx);
    }
    if let Some(scale) = look.icon_size {
        set_icon_size(scale, store, cx);
    }
    set_selected_theme(Some(theme), store, cx);
}

/// Whether the shown look differs from the selected theme, so it can be saved.
pub fn selected_theme_modified(cx: &App) -> bool {
    let Some(look) = selected_theme(cx).and_then(|theme| theme_look(&theme, cx)) else {
        return false;
    };
    let settings = current(cx);
    let colors = self::colors(cx);
    theme::shade() != look.shade
        || colors.shade(look.shade) != Some(&look.overrides)
        || look
            .corner_radius
            .is_some_and(|scale| scale != settings.corner_radius)
        || look
            .icon_size
            .is_some_and(|scale| scale != settings.icon_size)
}

/// Saves the shown look under `name`: a saved theme of that name (any case)
/// is updated, otherwise a new one is added. `None` in high contrast, which
/// has no own colours, or when the list is full.
pub fn save_theme(name: &str, store: &Store, cx: &mut App) -> Option<ThemeRef> {
    let name = theme::clean_theme_name(name)?;
    let shade = theme::shade();
    let overrides = self::colors(cx).shade(shade)?.clone();
    let settings = current(cx);
    let mut themes = saved_themes(cx);
    let theme = SavedTheme {
        name: name.clone(),
        shade,
        overrides,
        corner_radius: Some(settings.corner_radius),
        icon_size: Some(settings.icon_size),
    };
    let existing = themes
        .iter()
        .position(|saved| saved.name.to_lowercase() == name.to_lowercase());
    let saved_name = match existing {
        Some(ix) => {
            let kept = themes[ix].name.clone();
            themes[ix] = SavedTheme {
                name: kept.clone(),
                ..theme
            };
            kept
        }
        None if themes.len() < theme::SAVED_THEMES_MAX => {
            themes.push(theme);
            name
        }
        None => return None,
    };
    appearance::save_themes(store, &themes);
    cx.global_mut::<ActiveAppearance>().themes = themes;
    let selected = ThemeRef::Saved(saved_name);
    set_selected_theme(Some(selected.clone()), store, cx);
    Some(selected)
}

/// Deletes a saved theme; the look on screen stays as it is.
pub fn delete_theme(name: &str, store: &Store, cx: &mut App) {
    let mut themes = saved_themes(cx);
    let before = themes.len();
    themes.retain(|theme| theme.name.to_lowercase() != name.to_lowercase());
    if themes.len() == before {
        return;
    }
    appearance::save_themes(store, &themes);
    cx.global_mut::<ActiveAppearance>().themes = themes;
    if matches!(selected_theme(cx), Some(ThemeRef::Saved(selected)) if selected.to_lowercase() == name.to_lowercase())
    {
        set_selected_theme(None, store, cx);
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

fn restyle(cx: &mut App) {
    let active = cx.global::<ActiveAppearance>();
    let shade = active.settings.theme.shade(active.system);
    let scheme = active.settings.color_scheme.id;
    if theme::scheme().id != scheme || theme::shade() != shade {
        theme::set_active_scheme(scheme);
        theme::set_active_shade(shade);
        theme::apply(cx);
    }
    cx.refresh_windows();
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
    restyle(cx);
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
        apply_theme, current, delete_theme, flush_colors, install, picker_tab, preview_colors,
        reset_colors, save_theme, selected_theme_modified, set_app_icon, set_color_scheme,
        set_colors, set_corner_radius, set_icon_size, set_picker_tab, set_theme, set_zoom,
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
            set_theme(ThemeChoice::Dark, &store, cx);
            let paper = theme::ThemeRef::Builtin("paper");
            apply_theme(paper.clone(), &store, cx);
            assert_eq!(theme::shade(), Shade::Light);
            assert_eq!(super::selected_theme(cx), Some(paper));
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

            reset_colors(&store, cx);
            assert_eq!(super::colors(cx), theme::Customization::default());
            assert_eq!(super::selected_theme(cx), None);
            apply_theme(mine.clone(), &store, cx);
            assert_eq!(
                super::colors(cx)
                    .light
                    .colors
                    .get(&theme::ColorField::Accent),
                Some(&0x123456)
            );
            delete_theme("MINE", &store, cx);
            assert!(appearance::load_themes(&store).is_empty());
            assert_eq!(super::selected_theme(cx), None);
            assert_eq!(appearance::load_selected_theme(&store, &[]), None);
            set_corner_radius(1., &store, cx);
            reset_colors(&store, cx);
            set_theme(ThemeChoice::Dark, &store, cx);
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
