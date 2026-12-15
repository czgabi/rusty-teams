//! Durations and the on/off check for movements driven by [`Glide`]. A new movement adds its duration here.
//! Older animations (`with_animation` and the kit's transitions) keep their own durations; they follow the same
//! system setting.

use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::base::animation::ease_out_cubic;

/// Open chat content moving to make room for something new.
pub const CONTENT_GLIDE: Duration = Duration::from_millis(150);

/// Off when the system asks for reduced motion (on Windows: "Animation effects" off, read once at start).
pub fn enabled(cx: &App) -> bool {
    !cx.reduce_motion()
}

/// One short movement that slows towards its end. The owner asks for a frame only while `progress` answers, so
/// nothing redraws afterwards; dropping the value ends the movement.
#[derive(Debug, Clone, Copy)]
pub struct Glide {
    started: Instant,
    duration: Duration,
}

impl Glide {
    /// `None` when animations are off: the change then shows at once.
    pub fn start(duration: Duration, cx: &App) -> Option<Self> {
        enabled(cx).then(|| Self {
            started: cx.background_executor().now(),
            duration,
        })
    }

    /// The eased share of the way covered so far, `None` once it is over.
    pub fn progress(&self, cx: &App) -> Option<f32> {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.started);
        (elapsed < self.duration)
            .then(|| ease_out_cubic(elapsed.as_secs_f32() / self.duration.as_secs_f32()))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{CONTENT_GLIDE, Glide};

    #[gpui_kit::test]
    fn a_glide_starts_fast_slows_down_and_ends(cx: &mut TestAppContext) {
        let glide = cx.update(|cx| Glide::start(CONTENT_GLIDE, cx)).unwrap();
        let progress = || {
            let now = cx.update(|cx| glide.progress(cx));
            cx.executor().advance_clock(CONTENT_GLIDE / 2);
            now
        };
        assert_eq!(progress(), Some(0.));
        assert!(progress().is_some_and(|half| half > 0.8 && half < 1.));
        assert_eq!(progress(), None);
    }

    #[gpui_kit::test]
    fn reduced_motion_starts_no_glide(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            assert!(Glide::start(CONTENT_GLIDE, cx).is_none());
        });
    }
}
