use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::color_picker::Hsv;
use gpui_kit::*;
use store::Store;

use crate::appearance::{self, AppIcon, AppearanceSettings, SystemTheme, ThemeChoice};
use crate::i18n::tr;
use crate::theme::{
    self, BUILTIN_THEMES, BuiltinTheme, ColorField, CustomTheme, Customization, Look, ThemeRef,
};
use crate::zoom;

/// How long an edit must stay put before the themes are written to the
/// settings DB.
const THEMES_SAVE_DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct ActiveAppearance {
    settings: AppearanceSettings,
    system: SystemTheme,
    /// The own colours of the chosen theme, as painted.
    colors: Customization,
    themes: Vec<CustomTheme>,
    selected: ThemeRef,
    /// Counts edits, so a delayed save only runs for the latest one.
    themes_saves: u64,
    /// Where edited themes still wait for their delayed save.
    themes_unsaved: Option<Arc<Store>>,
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

/// The settings with the scheme, roundness and icon size of `look`.
fn with_look(settings: AppearanceSettings, look: &Look) -> AppearanceSettings {
    AppearanceSettings {
        color_scheme: look.scheme,
        corner_radius: look.corner_radius,
        icon_size: look.icon_size,
        ..settings
    }
}

pub fn install(store: &Store, cx: &mut App) {
    let stored = appearance::load(store);
    let system = system_theme(cx.window_appearance());
    let state = appearance::load_theme_state(store, &stored, stored.theme.shade(system));
    let look = state
        .selected
        .look(&state.themes)
        .unwrap_or_else(|| BuiltinTheme::of_scheme(stored.color_scheme).look());
    let settings = with_look(stored, &look);
    if settings != stored {
        appearance::save(store, &settings);
    }
    theme::set_customization(look.colors.clone());
    theme::set_active_scheme(settings.color_scheme.id);
    theme::set_active_shade(settings.theme.shade(system));
    theme::set_radius_scale(settings.corner_radius);
    theme::set_icon_scale(settings.icon_size);
    zoom::set_factor(settings.zoom);
    cx.set_global(ActiveAppearance {
        settings,
        system,
        colors: look.colors,
        themes: state.themes,
        selected: state.selected,
        themes_saves: 0,
        themes_unsaved: None,
        picker_tab: appearance::load_picker_tab(store),
        picked: BTreeMap::new(),
    });
    // Quitting (closing the last window included) ends the process before a
    // delayed save runs.
    cx.on_app_quit(|cx| {
        flush_themes(cx);
        async {}
    })
    .detach();
}

pub fn current(cx: &App) -> AppearanceSettings {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.settings)
        .unwrap_or_default()
}

/// The own colours of the chosen theme for dark and light.
pub fn colors(cx: &App) -> Customization {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.colors.clone())
        .unwrap_or_default()
}

pub fn custom_themes(cx: &App) -> Vec<CustomTheme> {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.themes.clone())
        .unwrap_or_default()
}

pub fn selected_theme(cx: &App) -> ThemeRef {
    cx.try_global::<ActiveAppearance>()
        .map(|active| active.selected.clone())
        .unwrap_or_default()
}

/// The chosen theme when it is an own one, the only kind that can change.
pub fn selected_custom(cx: &App) -> Option<CustomTheme> {
    let active = cx.try_global::<ActiveAppearance>()?;
    let ThemeRef::Custom(name) = &active.selected else {
        return None;
    };
    theme::find_custom(&active.themes, name).cloned()
}

/// Paints `look` in every window, call windows included, and saves the
/// scheme, roundness and icon size it brings.
fn paint_look(look: &Look, store: &Store, cx: &mut App) {
    let before = current(cx);
    let settings = with_look(before, look);
    let colors_changed = colors(cx) != look.colors;
    if settings == before && !colors_changed {
        return;
    }
    if settings != before {
        store_settings(settings, store, cx);
    }
    if colors_changed {
        theme::set_customization(look.colors.clone());
        cx.global_mut::<ActiveAppearance>().colors = look.colors.clone();
    }
    theme::set_active_scheme(look.scheme.id);
    theme::set_radius_scale(look.corner_radius);
    theme::set_icon_scale(look.icon_size);
    theme::apply(cx);
    cx.refresh_windows();
}

/// Chooses a theme: both its variants, its roundness and its icon size. The
/// Theme setting (dark, light, the operating system or high contrast) stays.
pub fn select_theme(selected: ThemeRef, store: &Store, cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() {
        return;
    }
    flush_themes(cx);
    let Some(look) = selected.look(&cx.global::<ActiveAppearance>().themes) else {
        return;
    };
    if selected_theme(cx) != selected {
        appearance::save_selected_theme(store, &selected);
        cx.global_mut::<ActiveAppearance>().selected = selected;
        // The cards show the choice even when the look stays the same.
        cx.refresh_windows();
    }
    paint_look(&look, store, cx);
}

/// "Reset to system default": the Rusty Teams theme. Own themes stay.
pub fn reset_to_default(store: &Store, cx: &mut App) {
    select_theme(ThemeRef::default(), store, cx);
}

/// Whether "Reset to system default" has anything to reset.
pub fn differs_from_default(cx: &App) -> bool {
    selected_theme(cx) != ThemeRef::default()
}

/// Changes the chosen own theme and paints it. `live` edits (a picker drag)
/// are saved after a pause, others at once. A built-in theme, a name change
/// (see [`rename_selected`]) and an unchanged result do nothing.
pub fn edit_selected(
    live: bool,
    store: &Arc<Store>,
    cx: &mut App,
    change: impl FnOnce(&mut CustomTheme),
) {
    let Some(before) = selected_custom(cx) else {
        return;
    };
    let mut edited = before.clone();
    change(&mut edited);
    edited.name.clone_from(&before.name);
    if edited == before {
        return;
    }
    let look = edited.look();
    if let Some(slot) = cx
        .global_mut::<ActiveAppearance>()
        .themes
        .iter_mut()
        .find(|theme| theme.name == before.name)
    {
        *slot = edited;
    }
    paint_look(&look, store, cx);
    if live {
        schedule_themes_save(store, cx);
    } else {
        save_themes_now(store, cx);
    }
}

fn schedule_themes_save(store: &Arc<Store>, cx: &mut App) {
    let active = cx.global_mut::<ActiveAppearance>();
    active.themes_saves = active.themes_saves.wrapping_add(1);
    let pending = active.themes_saves;
    active.themes_unsaved = Some(store.clone());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(THEMES_SAVE_DELAY).await;
        cx.update(|cx| {
            if cx.global::<ActiveAppearance>().themes_saves == pending {
                flush_themes(cx);
            }
        });
    })
    .detach();
}

fn save_themes_now(store: &Store, cx: &mut App) {
    let active = cx.global_mut::<ActiveAppearance>();
    active.themes_saves = active.themes_saves.wrapping_add(1);
    active.themes_unsaved = None;
    appearance::save_themes(store, &active.themes);
}

/// Writes edited themes whose delayed save has not run yet.
pub fn flush_themes(cx: &mut App) {
    if !cx.has_global::<ActiveAppearance>() {
        return;
    }
    let active = cx.global_mut::<ActiveAppearance>();
    if let Some(store) = active.themes_unsaved.take() {
        appearance::save_themes(&store, &active.themes);
    }
}

/// Why a typed name cannot be an own theme's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeNameError {
    /// Empty or only spaces.
    Empty,
    /// Longer than [`theme::THEME_NAME_MAX`] or with control characters.
    Invalid,
    /// The name of a built-in theme.
    Builtin,
    /// Another own theme has this name.
    Taken,
}

/// The name a built-in theme is shown with.
pub fn builtin_name(builtin: &BuiltinTheme) -> String {
    builtin
        .brand_name()
        .map_or_else(|| tr(&builtin.locale_key()), str::to_owned)
}

/// A built-in theme's id or shown name, any case.
fn is_builtin_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    BUILTIN_THEMES
        .iter()
        .any(|builtin| builtin.id == lower || builtin_name(builtin).to_lowercase() == lower)
}

/// The cleaned name `raw` would give the own theme called `own`.
pub fn check_theme_name(raw: &str, own: &str, cx: &App) -> Result<String, ThemeNameError> {
    if raw.trim().is_empty() {
        return Err(ThemeNameError::Empty);
    }
    let name = theme::clean_theme_name(raw).ok_or(ThemeNameError::Invalid)?;
    if is_builtin_name(&name) {
        return Err(ThemeNameError::Builtin);
    }
    match theme::find_custom(&custom_themes(cx), &name) {
        Some(existing) if existing.name != own => Err(ThemeNameError::Taken),
        _ => Ok(name),
    }
}

/// Renames the chosen own theme.
pub fn rename_selected(raw: &str, store: &Store, cx: &mut App) -> Result<(), ThemeNameError> {
    let Some(theme) = selected_custom(cx) else {
        return Ok(());
    };
    let name = check_theme_name(raw, &theme.name, cx)?;
    if name == theme.name {
        return Ok(());
    }
    let selected = ThemeRef::Custom(name.clone());
    let active = cx.global_mut::<ActiveAppearance>();
    if let Some(slot) = active
        .themes
        .iter_mut()
        .find(|saved| saved.name == theme.name)
    {
        slot.name = name;
    }
    active.selected = selected.clone();
    save_themes_now(store, cx);
    appearance::save_selected_theme(store, &selected);
    Ok(())
}

/// Whether one more own theme fits.
pub fn can_add_theme(cx: &App) -> bool {
    custom_themes(cx).len() < theme::CUSTOM_THEMES_MAX
}

/// Makes an own theme from `source`, named `base` or `base 2` and so on, and
/// chooses it. `None` when the list is full or `source` is gone.
pub fn duplicate_theme(
    source: &ThemeRef,
    base: &str,
    store: &Store,
    cx: &mut App,
) -> Option<ThemeRef> {
    if !cx.has_global::<ActiveAppearance>() || !can_add_theme(cx) {
        return None;
    }
    flush_themes(cx);
    let look = source.look(&cx.global::<ActiveAppearance>().themes)?;
    let name = theme::unique_theme_name(base, &custom_themes(cx), is_builtin_name);
    cx.global_mut::<ActiveAppearance>()
        .themes
        .push(CustomTheme::new(name.clone(), look));
    save_themes_now(store, cx);
    let created = ThemeRef::Custom(name);
    select_theme(created.clone(), store, cx);
    Some(created)
}

/// Deletes an own theme. When it was chosen, its scheme as it is takes over.
pub fn delete_theme(name: &str, store: &Store, cx: &mut App) {
    let Some(deleted) = theme::find_custom(&custom_themes(cx), name).cloned() else {
        return;
    };
    flush_themes(cx);
    cx.global_mut::<ActiveAppearance>()
        .themes
        .retain(|theme| theme.name != deleted.name);
    save_themes_now(store, cx);
    if selected_theme(cx) == ThemeRef::Custom(deleted.name) {
        let fallback = BuiltinTheme::of_scheme(deleted.scheme);
        select_theme(ThemeRef::Builtin(fallback.id), store, cx);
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

/// Roundness of the chosen own theme.
pub fn set_corner_radius(scale: f32, store: &Arc<Store>, cx: &mut App) {
    edit_selected(false, store, cx, |theme| theme.corner_radius = scale);
}

/// Icon size of the chosen own theme.
pub fn set_icon_size(scale: f32, store: &Arc<Store>, cx: &mut App) {
    edit_selected(false, store, cx, |theme| theme.icon_size = scale);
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

/// Shows the shade the Theme setting and the system ask for.
fn restyle(cx: &mut App) {
    let active = cx.global::<ActiveAppearance>();
    let shade = active.settings.theme.shade(active.system);
    if theme::shade() != shade {
        theme::set_active_shade(shade);
        theme::apply(cx);
    }
    cx.refresh_windows();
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
        ThemeNameError, check_theme_name, colors, current, custom_themes, delete_theme,
        differs_from_default, duplicate_theme, edit_selected, flush_themes, install, picker_tab,
        rename_selected, reset_to_default, select_theme, selected_custom, selected_theme,
        set_app_icon, set_corner_radius, set_icon_size, set_picker_tab, set_theme, set_zoom,
        system_appearance_changed,
    };
    use crate::appearance::{self, AppIcon, AppearanceSettings, ThemeChoice};
    use crate::theme::{self, BuiltinTheme, ColorField, Shade, ThemeRef};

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
            theme::set_active_scheme(theme::default_scheme().id);
            theme::set_radius_scale(1.);
            theme::set_icon_scale(1.);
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

    fn store() -> Arc<Store> {
        Arc::new(Store::open_in_memory().expect("in-memory store"))
    }

    #[gpui_kit::test]
    fn choosing_a_theme_paints_both_variants_and_keeps_the_mode(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            theme::set_thread_scheme(None);
            theme::set_thread_shade(None);
            assert_eq!(current(cx), AppearanceSettings::default());
            assert_eq!(selected_theme(cx), ThemeRef::Builtin("rusty-teams"));
            assert!(!differs_from_default(cx));
            select_theme(ThemeRef::Builtin("teams"), &store, cx);
            assert_eq!(theme::scheme().id, "teams");
            let teams = theme::scheme_by_id("teams").expect("teams scheme");
            assert_eq!(theme::accent(), theme::color(teams.dark.accent));
            assert_eq!(appearance::load(&store), current(cx));
            set_theme(ThemeChoice::FollowOperatingSystem, &store, cx);
            system_appearance_changed(WindowAppearance::Dark, cx);
            let ocean = BuiltinTheme::by_id("ocean").expect("ocean");
            select_theme(ThemeRef::Builtin("ocean"), &store, cx);
            assert_eq!(theme::scheme().id, "rusty-teams");
            assert_eq!(current(cx).theme, ThemeChoice::FollowOperatingSystem);
            let accent = |shade: Shade| {
                ocean.colors().shade(shade).expect("variant").colors[&ColorField::Accent]
            };
            assert_eq!(theme::accent(), theme::color(accent(Shade::Dark)));
            system_appearance_changed(WindowAppearance::Light, cx);
            assert_eq!(theme::shade(), Shade::Light);
            assert_eq!(theme::accent(), theme::color(accent(Shade::Light)));
            set_theme(ThemeChoice::HighContrast, &store, cx);
            assert_eq!(theme::accent(), theme::color(theme::HIGH_CONTRAST.accent));
            // Reinstalling restores the choice.
            install(&store, cx);
            assert_eq!(selected_theme(cx), ThemeRef::Builtin("ocean"));
            reset_to_default(&store, cx);
            assert_eq!(colors(cx), theme::Customization::default());
            set_theme(ThemeChoice::Dark, &store, cx);
            assert_eq!(theme::shade(), Shade::Dark);
        });
    }

    #[gpui_kit::test]
    fn follow_os_tracks_the_window_appearance_at_runtime(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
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
    fn builtin_themes_cannot_be_edited_but_duplicates_can(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            select_theme(ThemeRef::Builtin("crimson"), &store, cx);
            let crimson = colors(cx);
            edit_selected(false, &store, cx, |theme| theme.corner_radius = 2.);
            set_icon_size(1.3, &store, cx);
            assert_eq!(colors(cx), crimson);
            assert_eq!((current(cx).corner_radius, current(cx).icon_size), (1., 1.));

            let copy = duplicate_theme(&ThemeRef::Builtin("crimson"), "Crimson copy", &store, cx)
                .expect("duplicated");
            assert_eq!(copy, ThemeRef::Custom("Crimson copy".to_owned()));
            assert_eq!(selected_theme(cx), copy);
            assert_eq!(colors(cx), crimson);
            let again = duplicate_theme(&ThemeRef::Builtin("crimson"), "crimson COPY", &store, cx)
                .expect("duplicated");
            assert_eq!(again, ThemeRef::Custom("crimson COPY 2".to_owned()));

            set_corner_radius(2., &store, cx);
            assert_eq!(current(cx).corner_radius, 2.);
            assert_eq!(theme::radius_scale(), 2.);
            // A live edit paints at once and is saved by the flush.
            edit_selected(true, &store, cx, |theme| {
                theme
                    .colors
                    .dark
                    .colors
                    .insert(ColorField::Accent, 0x123456);
            });
            assert_eq!(theme::accent(), theme::color(0x123456));
            let stored = |store: &Store| {
                appearance::load_theme_state(store, &AppearanceSettings::default(), Shade::Dark)
            };
            let saved = stored(store.as_ref());
            let edited = theme::find_custom(&saved.themes, "crimson COPY 2").expect("saved");
            assert_ne!(edited.colors.dark.colors[&ColorField::Accent], 0x123456);
            assert_eq!(edited.corner_radius, 2.);
            flush_themes(cx);
            let saved = stored(store.as_ref());
            let edited = theme::find_custom(&saved.themes, "crimson COPY 2").expect("saved");
            assert_eq!(edited.colors.dark.colors[&ColorField::Accent], 0x123456);
            assert_eq!(saved.selected, again);
            reset_to_default(&store, cx);
        });
    }

    #[gpui_kit::test]
    fn own_themes_are_renamed_and_deleted(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            duplicate_theme(&ThemeRef::Builtin("teams"), "Mine", &store, cx).expect("first");
            duplicate_theme(&ThemeRef::Builtin("ocean"), "Night", &store, cx).expect("second");
            assert_eq!(
                check_theme_name("  ", "Night", cx),
                Err(ThemeNameError::Empty)
            );
            assert_eq!(
                check_theme_name(&"x".repeat(theme::THEME_NAME_MAX + 1), "Night", cx),
                Err(ThemeNameError::Invalid)
            );
            assert_eq!(
                check_theme_name("OCEAN", "Night", cx),
                Err(ThemeNameError::Builtin)
            );
            assert_eq!(
                check_theme_name("teams", "Night", cx),
                Err(ThemeNameError::Builtin)
            );
            assert_eq!(
                check_theme_name("mine", "Night", cx),
                Err(ThemeNameError::Taken)
            );
            assert_eq!(
                check_theme_name(" NIGHT ", "Night", cx),
                Ok("NIGHT".to_owned())
            );
            assert_eq!(
                rename_selected("mine", &store, cx),
                Err(ThemeNameError::Taken)
            );
            rename_selected(" Late ", &store, cx).expect("renamed");
            assert_eq!(selected_theme(cx), ThemeRef::Custom("Late".to_owned()));
            let saved =
                appearance::load_theme_state(&store, &AppearanceSettings::default(), Shade::Dark);
            assert_eq!(saved.selected, ThemeRef::Custom("Late".to_owned()));
            assert!(theme::find_custom(&saved.themes, "Night").is_none());

            // Deleting the chosen theme falls back to its scheme as it is.
            select_theme(ThemeRef::Custom("Mine".to_owned()), &store, cx);
            delete_theme("MINE", &store, cx);
            assert_eq!(selected_theme(cx), ThemeRef::Builtin("teams"));
            assert_eq!(colors(cx), theme::Customization::default());
            assert!(selected_custom(cx).is_none());
            assert_eq!(custom_themes(cx).len(), 1);
            delete_theme("Late", &store, cx);
            assert!(custom_themes(cx).is_empty());
            reset_to_default(&store, cx);
            assert_eq!(theme::scheme().id, "rusty-teams");
        });
    }

    #[gpui_kit::test]
    fn the_picker_tab_is_remembered(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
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
    fn app_icon_and_zoom_are_saved(cx: &mut TestAppContext) {
        let _theme_state = theme_state();
        let store = store();
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(&store, cx);
            set_app_icon(AppIcon::MicrosoftTeams, &store, cx);
            assert_eq!(appearance::load(&store).app_icon, AppIcon::MicrosoftTeams);
            assert!(set_zoom(1.25, &store, cx));
            assert!(!set_zoom(1.25, &store, cx));
            assert_eq!(appearance::load(&store).zoom, 1.25);
            assert!(set_zoom(1., &store, cx));
        });
    }
}
