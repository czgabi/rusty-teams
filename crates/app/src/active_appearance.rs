use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use store::Store;

use crate::appearance::{self, AppIcon, AppearanceSettings, SystemTheme, ThemeChoice};
use crate::theme::{self, ColorScheme, Customization};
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
        current, flush_colors, install, preview_colors, set_app_icon, set_color_scheme, set_colors,
        set_corner_radius, set_icon_size, set_theme, set_zoom, system_appearance_changed,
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
