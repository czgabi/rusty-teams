//! Width of the list column next to the rail (chats, teams, activity, calls, ...), which the
//! user drags to resize. Our own setting, the same in every org: kept in the app-wide settings
//! file (ADR 0034), or in the cache when there is none (demo, `--database`).

use std::cell::Cell;
use std::path::Path;

use app_base::app_settings::AppSettings;

use store::Store;

use crate::layout::{ISLAND_GAP, RAIL_WIDTH, SIDEBAR_WIDTH};

const META_KEY: &str = "sidebar_width";
pub const MIN_WIDTH: f32 = 240.;
pub const MAX_WIDTH: f32 = 520.;
/// Narrowest the area beside the list may get when the list is widened past its default.
pub const MAIN_MIN_WIDTH: f32 = 360.;

thread_local! {
    static CURRENT: Cell<f32> = const { Cell::new(SIDEBAR_WIDTH) };
}

/// The width the main window drew the list column with last.
pub fn current() -> f32 {
    CURRENT.with(Cell::get)
}

pub fn set_current(width: f32) {
    CURRENT.with(|current| current.set(width));
}

/// The width to draw for a `wanted` width in a window `viewport_width` wide. The default width
/// always fits, as before the column was resizable; a wider column leaves the main area at least
/// [`MAIN_MIN_WIDTH`].
pub fn fit(wanted: f32, viewport_width: f32) -> f32 {
    let room = viewport_width - RAIL_WIDTH - 2. * ISLAND_GAP - MAIN_MIN_WIDTH;
    let widest = if room.is_nan() {
        SIDEBAR_WIDTH
    } else {
        room.clamp(SIDEBAR_WIDTH, MAX_WIDTH)
    };
    if wanted.is_nan() {
        return SIDEBAR_WIDTH.min(widest);
    }
    wanted.clamp(MIN_WIDTH, widest)
}

/// The width the user asked for, kept between the bounds but not fitted to the window, so a
/// narrow window does not overwrite a wider preference. [`fit`] applies the window at render.
pub fn clamp(wanted: f32) -> f32 {
    if wanted.is_nan() {
        return SIDEBAR_WIDTH;
    }
    wanted.clamp(MIN_WIDTH, MAX_WIDTH)
}

/// The saved width. `app_wide` is the app-wide settings file; the first start that has it takes
/// over the width this org's cache kept before, so the other orgs get it too.
pub fn load(store: &Store, app_wide: Option<&Path>) -> f32 {
    let Some(path) = app_wide else {
        return load_cached(store).unwrap_or(SIDEBAR_WIDTH);
    };
    if let Some(width) = AppSettings::load(path)
        .sidebar_width
        .filter(|width| width.is_finite())
    {
        return clamp(width);
    }
    match load_cached(store) {
        Some(width) => {
            AppSettings::update(path, |settings| {
                settings.sidebar_width = Some(width.round())
            });
            width
        }
        None => SIDEBAR_WIDTH,
    }
}

pub fn save(store: &Store, app_wide: Option<&Path>, width: f32) {
    let width = width.round();
    match app_wide {
        Some(path) => AppSettings::update(path, |settings| settings.sidebar_width = Some(width)),
        None => {
            if let Err(error) = store.set_meta(META_KEY, &format!("{width}")) {
                app_base::diagnostics::record(format!("sidebar width not saved: {error}"));
            }
        }
    }
}

fn load_cached(store: &Store) -> Option<f32> {
    store
        .meta(META_KEY)
        .ok()
        .flatten()
        .and_then(|text| parse(&text))
}

fn parse(text: &str) -> Option<f32> {
    let width: f32 = text.trim().parse().ok()?;
    width.is_finite().then(|| clamp(width))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE_WINDOW: f32 = 1600.;

    #[test]
    fn fit_keeps_the_width_between_the_bounds() {
        assert_eq!(fit(400., WIDE_WINDOW), 400.);
        assert_eq!(fit(100., WIDE_WINDOW), MIN_WIDTH);
        assert_eq!(fit(2000., WIDE_WINDOW), MAX_WIDTH);
        assert_eq!(fit(f32::NAN, WIDE_WINDOW), SIDEBAR_WIDTH);
    }

    #[test]
    fn fit_leaves_the_main_area_its_minimum_in_a_narrow_window() {
        let window = 900.;
        let widest = window - RAIL_WIDTH - 2. * ISLAND_GAP - MAIN_MIN_WIDTH;
        assert!(widest > SIDEBAR_WIDTH && widest < MAX_WIDTH);
        assert_eq!(fit(MAX_WIDTH, window), widest);
        assert_eq!(fit(260., window), 260.);
    }

    #[test]
    fn fit_never_narrows_the_default_width_below_what_it_was() {
        assert_eq!(fit(SIDEBAR_WIDTH, 640.), SIDEBAR_WIDTH);
        assert_eq!(fit(MAX_WIDTH, 640.), SIDEBAR_WIDTH);
        assert_eq!(fit(MIN_WIDTH, 640.), MIN_WIDTH);
    }

    #[test]
    fn clamp_keeps_a_wide_preference_a_narrow_window_cannot_draw() {
        let window = 900.;
        assert_eq!(clamp(500.), 500.);
        assert!(fit(clamp(500.), window) < 500.);
        assert_eq!(fit(clamp(500.), WIDE_WINDOW), 500.);
        assert_eq!(clamp(100.), MIN_WIDTH);
        assert_eq!(clamp(2000.), MAX_WIDTH);
        assert_eq!(clamp(f32::NAN), SIDEBAR_WIDTH);
    }

    #[test]
    fn width_round_trips_and_defaults_when_missing_or_broken() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load(&store, None), SIDEBAR_WIDTH);
        save(&store, None, 412.4);
        assert_eq!(load(&store, None), 412.);
        store.set_meta(META_KEY, "wide").unwrap();
        assert_eq!(load(&store, None), SIDEBAR_WIDTH);
        store.set_meta(META_KEY, "inf").unwrap();
        assert_eq!(load(&store, None), SIDEBAR_WIDTH);
        store.set_meta(META_KEY, "9000").unwrap();
        assert_eq!(load(&store, None), MAX_WIDTH);
    }

    #[test]
    fn the_app_wide_width_takes_over_the_cached_one_once_and_is_shared() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        let first_org = Store::open_in_memory().unwrap();
        let other_org = Store::open_in_memory().unwrap();
        first_org.set_meta(META_KEY, "400").unwrap();
        assert_eq!(load(&first_org, Some(&file)), 400.);
        assert_eq!(load(&other_org, Some(&file)), 400.);
        save(&other_org, Some(&file), 350.);
        assert_eq!(load(&first_org, Some(&file)), 350.);
        assert_eq!(first_org.meta(META_KEY).unwrap().as_deref(), Some("400"));
    }

    #[test]
    fn a_width_out_of_bounds_in_the_app_wide_file_is_clamped() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        let store = Store::open_in_memory().unwrap();
        std::fs::write(&file, r#"{"sidebar_width": 9000}"#).unwrap();
        assert_eq!(load(&store, Some(&file)), MAX_WIDTH);
    }

    #[test]
    fn no_cached_width_leaves_the_app_wide_file_alone() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load(&store, Some(&file)), SIDEBAR_WIDTH);
        assert!(!file.exists());
    }
}
