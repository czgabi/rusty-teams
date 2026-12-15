//! Durations and the on/off check for movements driven by [`Glide`] and [`Opening`]. A new movement adds its
//! duration here.
//! Older animations (`with_animation` and the kit's transitions) keep their own durations; they follow the same
//! system setting.

use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::base::animation::ease_out_cubic;

/// Open chat content moving to make room for something new, or to take that room back.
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

/// Something that opens and closes over [`CONTENT_GLIDE`]. Turning around midway starts from the size it has then.
#[derive(Debug, Default)]
pub struct Opening {
    open: bool,
    glide: Option<(Glide, f32)>,
}

impl Opening {
    /// Without `animate` it is at rest at once, also when it was still moving.
    pub fn set(&mut self, open: bool, animate: bool, cx: &App) {
        if !animate {
            self.glide = None;
        } else if open != self.open {
            let from = self.share(cx);
            self.glide = Glide::start(CONTENT_GLIDE, cx).map(|glide| (glide, from));
        }
        self.open = open;
    }

    /// The owner asks for another frame only while this answers true.
    pub fn moving(&self, cx: &App) -> bool {
        self.glide
            .is_some_and(|(glide, _)| glide.progress(cx).is_some())
    }

    /// How far it is open, from 0 to 1.
    pub fn share(&self, cx: &App) -> f32 {
        let target = if self.open { 1. } else { 0. };
        match self
            .glide
            .and_then(|(glide, from)| Some((glide.progress(cx)?, from)))
        {
            Some((progress, from)) => from + (target - from) * progress,
            None => target,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{CONTENT_GLIDE, Glide, Opening};

    #[gpui_kit::test]
    fn an_opening_turns_around_from_where_it_is(cx: &mut TestAppContext) {
        let mut opening = Opening::default();
        let share = |opening: &Opening, cx: &mut TestAppContext| cx.update(|cx| opening.share(cx));
        cx.update(|cx| opening.set(true, true, cx));
        assert_eq!(share(&opening, cx), 0.);
        cx.executor().advance_clock(CONTENT_GLIDE / 4);
        let partly = share(&opening, cx);
        assert!(partly > 0. && partly < 1.);
        cx.update(|cx| opening.set(false, true, cx));
        assert_eq!(share(&opening, cx), partly);
        cx.executor().advance_clock(CONTENT_GLIDE / 4);
        let closing = share(&opening, cx);
        assert!(closing > 0. && closing < partly);
        cx.update(|cx| opening.set(true, true, cx));
        assert_eq!(share(&opening, cx), closing);
        cx.executor().advance_clock(CONTENT_GLIDE);
        assert_eq!(share(&opening, cx), 1.);
        assert!(!cx.update(|cx| opening.moving(cx)));
    }

    #[gpui_kit::test]
    fn an_opening_that_must_not_move_is_at_rest_at_once(cx: &mut TestAppContext) {
        let mut opening = Opening::default();
        cx.update(|cx| {
            opening.set(true, true, cx);
            assert!(opening.moving(cx));
            opening.set(true, false, cx);
            assert!(!opening.moving(cx));
            assert_eq!(opening.share(cx), 1.);
            cx.set_reduce_motion(true);
            opening.set(false, true, cx);
            assert!(!opening.moving(cx));
            assert_eq!(opening.share(cx), 0.);
        });
    }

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
