//! Corner roundness and icon size chosen in Settings > Appearance. Both are
//! process-wide factors read at render time; a thread override lets tests try
//! a step without racing parallel tests.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::{Pixels, px};

static RADIUS_SCALE: AtomicU32 = AtomicU32::new(1f32.to_bits());
static ICON_SCALE: AtomicU32 = AtomicU32::new(1f32.to_bits());

thread_local! {
    static THREAD_RADIUS_SCALE: Cell<Option<f32>> = const { Cell::new(None) };
    static THREAD_ICON_SCALE: Cell<Option<f32>> = const { Cell::new(None) };
}

pub fn radius_scale() -> f32 {
    THREAD_RADIUS_SCALE
        .with(Cell::get)
        .unwrap_or_else(|| f32::from_bits(RADIUS_SCALE.load(Ordering::Relaxed)))
}

pub fn icon_scale() -> f32 {
    THREAD_ICON_SCALE
        .with(Cell::get)
        .unwrap_or_else(|| f32::from_bits(ICON_SCALE.load(Ordering::Relaxed)))
}

/// Sets the roundness factor. A thread with its own override (tests) keeps the
/// write to itself, so it never changes what parallel threads see.
pub fn set_radius_scale(scale: f32) {
    let scale = scale.max(0.);
    if THREAD_RADIUS_SCALE.with(Cell::get).is_some() {
        set_thread_radius_scale(Some(scale));
    } else {
        RADIUS_SCALE.store(scale.to_bits(), Ordering::Relaxed);
    }
}

/// Sets the icon size factor; thread overrides as for [`set_radius_scale`].
pub fn set_icon_scale(scale: f32) {
    let scale = scale.max(0.);
    if THREAD_ICON_SCALE.with(Cell::get).is_some() {
        set_thread_icon_scale(Some(scale));
    } else {
        ICON_SCALE.store(scale.to_bits(), Ordering::Relaxed);
    }
}

pub fn set_thread_radius_scale(scale: Option<f32>) {
    THREAD_RADIUS_SCALE.with(|cell| cell.set(scale));
}

pub fn set_thread_icon_scale(scale: Option<f32>) {
    THREAD_ICON_SCALE.with(|cell| cell.set(scale));
}

/// A corner radius designed at `value` px, scaled by the roundness setting.
/// Circles use `rounded_full` and are not affected.
pub fn radius(value: f32) -> Pixels {
    px(scaled_radius(value))
}

pub fn scaled_radius(value: f32) -> f32 {
    (value * radius_scale()).max(0.)
}

/// An icon designed at `value` px, scaled by the icon size setting and kept on
/// whole pixels so glyphs stay crisp.
/// The default size is returned unchanged, so the default look stays identical.
pub fn icon_size(value: f32) -> f32 {
    let scale = icon_scale();
    if scale == 1. {
        value
    } else {
        (value * scale).round()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scale_keeps_designed_sizes() {
        set_thread_radius_scale(Some(1.));
        set_thread_icon_scale(Some(1.));
        assert_eq!(radius(10.), px(10.));
        assert_eq!(icon_size(16.), 16.);
        assert_eq!(icon_size(13.5), 13.5);
        set_thread_radius_scale(None);
        set_thread_icon_scale(None);
    }

    #[test]
    fn radius_scales_and_never_goes_negative() {
        set_thread_radius_scale(Some(0.));
        assert_eq!(radius(12.), px(0.));
        set_thread_radius_scale(Some(1.5));
        assert_eq!(scaled_radius(8.), 12.);
        assert_eq!(scaled_radius(-4.), 0.);
        set_thread_radius_scale(None);
    }

    #[test]
    fn icons_grow_on_whole_pixels() {
        set_thread_icon_scale(Some(1.15));
        assert_eq!(icon_size(16.), 18.);
        assert_eq!(icon_size(20.), 23.);
        set_thread_icon_scale(Some(1.3));
        assert_eq!(icon_size(16.), 21.);
        set_thread_icon_scale(None);
    }

    #[test]
    fn setters_stay_on_a_thread_with_its_own_override() {
        let global = (radius_scale(), icon_scale());
        set_thread_radius_scale(Some(1.));
        set_thread_icon_scale(Some(1.));
        set_radius_scale(2.);
        set_icon_scale(1.3);
        assert_eq!((radius_scale(), icon_scale()), (2., 1.3));
        set_thread_radius_scale(None);
        set_thread_icon_scale(None);
        assert_eq!((radius_scale(), icon_scale()), global);
    }
}
