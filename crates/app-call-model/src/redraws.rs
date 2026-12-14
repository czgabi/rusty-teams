use std::time::{Duration, Instant};

use calling::video_frame::PERSON_FPS;

/// Video redraws are paced to the fastest stream rate: streams out of phase
/// would otherwise each trigger their own redraw of the whole call window.
/// The slack, as in the engine's `FrameGate`, keeps a jittery 30 fps stream
/// from losing frames to the pace.
pub const VIDEO_REDRAW_INTERVAL: Duration =
    Duration::from_nanos(1_000_000_000 * 4 / 5 / PERSON_FPS as u64);

/// When the call window may take the next batch of video frames.
#[derive(Debug, Default)]
pub struct VideoPace {
    last: Option<Instant>,
    due: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceStep {
    /// Take the frames now.
    Now,
    /// Take them after this wait; schedule one timer for it.
    After(Duration),
    /// A timer is already scheduled and takes these frames too.
    Waiting,
}

impl VideoPace {
    pub fn frames_ready(&mut self, now: Instant) -> PaceStep {
        if self.due.is_some() {
            return PaceStep::Waiting;
        }
        match self.last.map(|last| last + VIDEO_REDRAW_INTERVAL) {
            Some(due) if now < due => {
                self.due = Some(due);
                PaceStep::After(due - now)
            }
            _ => {
                self.last = Some(now);
                PaceStep::Now
            }
        }
    }

    /// Counts the redraw at the time it was due, not when the timer fired:
    /// a late timer must not push every later redraw back.
    pub fn timer_fired(&mut self) {
        if let Some(due) = self.due.take() {
            self.last = Some(due);
        }
    }
}

const RATE_WINDOW: Duration = Duration::from_secs(1);

/// Redraws per second of one window, summarised for the diagnostics log.
#[derive(Debug, Default)]
pub struct RedrawRate {
    first: Option<Instant>,
    window_start: Option<Instant>,
    in_window: u32,
    peak: u32,
    total: u64,
}

impl RedrawRate {
    pub fn note(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        let start = *self.window_start.get_or_insert(now);
        if now.saturating_duration_since(start) >= RATE_WINDOW {
            self.peak = self.peak.max(self.in_window);
            self.window_start = Some(now);
            self.in_window = 0;
        }
        self.in_window += 1;
        self.total += 1;
    }

    /// `None` before the first redraw.
    pub fn summary(&self, now: Instant) -> Option<String> {
        let first = self.first?;
        let seconds = now.saturating_duration_since(first).as_secs_f64().max(1.);
        Some(format!(
            "redraws_per_s mean={:.1} peak={} total={} over_s={seconds:.0}",
            self.total as f64 / seconds,
            self.peak.max(self.in_window),
            self.total,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn two_streams_out_of_phase_redraw_at_the_stream_rate() {
        let start = Instant::now();
        let mut pace = VideoPace::default();
        let mut redraws = 0;
        let mut timer_at: Option<Instant> = None;
        // Two 30 fps streams, 16 ms apart, for one second.
        let mut arrivals: Vec<Instant> = (0..30)
            .flat_map(|frame| {
                let at = start + ms(frame * 33);
                [at, at + ms(16)]
            })
            .collect();
        arrivals.sort();
        for at in arrivals {
            if timer_at.is_some_and(|due| due <= at) {
                pace.timer_fired();
                redraws += 1;
                timer_at = None;
            }
            match pace.frames_ready(at) {
                PaceStep::Now => redraws += 1,
                PaceStep::After(wait) => timer_at = Some(at + wait),
                PaceStep::Waiting => {}
            }
        }
        assert!((30..=38).contains(&redraws), "{redraws} redraws");
    }

    /// Two 30 fps streams 16 ms apart through a hub that keeps the newest
    /// frame per stream, with every timer firing `late`. Returns the redraws
    /// and the frames of each stream that reached the screen.
    fn shown_with_late_timers(late: Duration) -> (u32, [u32; 2]) {
        let start = Instant::now();
        let period = Duration::from_secs(1) / 30;
        let mut arrivals: Vec<(Instant, usize)> = (0..30)
            .flat_map(|frame| {
                let at = start + period * frame;
                [(at, 0), (at + ms(16), 1)]
            })
            .collect();
        arrivals.sort();
        let mut pace = VideoPace::default();
        let (mut hub, mut pending, mut timer) = ([false; 2], false, None::<Instant>);
        let (mut redraws, mut shown) = (0, [0; 2]);
        let mut drain = |hub: &mut [bool; 2], pending: &mut bool| {
            *pending = false;
            redraws += 1;
            for (stream, waiting) in hub.iter_mut().enumerate() {
                if std::mem::take(waiting) {
                    shown[stream] += 1;
                }
            }
        };
        for (at, stream) in arrivals {
            if timer.is_some_and(|fires| fires <= at) {
                timer = None;
                pace.timer_fired();
                drain(&mut hub, &mut pending);
            }
            hub[stream] = true;
            if std::mem::replace(&mut pending, true) {
                continue;
            }
            match pace.frames_ready(at) {
                PaceStep::Now => drain(&mut hub, &mut pending),
                PaceStep::After(wait) => timer = Some(at + wait + late),
                PaceStep::Waiting => {}
            }
        }
        (redraws, shown)
    }

    #[test]
    fn late_timers_do_not_slow_the_streams_down() {
        for late in [ms(0), ms(5), ms(15)] {
            let (redraws, shown) = shown_with_late_timers(late);
            assert!(redraws <= 38, "{redraws} redraws with {late:?} late");
            assert!(
                shown.iter().all(|frames| *frames >= 28),
                "{shown:?} with {late:?} late"
            );
        }
    }

    #[test]
    fn a_frame_after_a_quiet_spell_draws_at_once() {
        let start = Instant::now();
        let mut pace = VideoPace::default();
        assert_eq!(pace.frames_ready(start), PaceStep::Now);
        assert_eq!(pace.frames_ready(start + ms(200)), PaceStep::Now);
    }

    #[test]
    fn frames_inside_the_interval_wait_for_one_timer() {
        let start = Instant::now();
        let mut pace = VideoPace::default();
        assert_eq!(pace.frames_ready(start), PaceStep::Now);
        let PaceStep::After(wait) = pace.frames_ready(start + ms(10)) else {
            panic!("expected a wait");
        };
        assert_eq!(wait, VIDEO_REDRAW_INTERVAL - ms(10));
        assert_eq!(pace.frames_ready(start + ms(20)), PaceStep::Waiting);
        pace.timer_fired();
        assert_eq!(pace.frames_ready(start + ms(40)), PaceStep::Now);
    }

    #[test]
    fn the_rate_keeps_the_busiest_second() {
        let start = Instant::now();
        let mut rate = RedrawRate::default();
        assert_eq!(rate.summary(start), None);
        for frame in 0..60 {
            rate.note(start + ms(frame * 16));
        }
        for frame in 0..10 {
            rate.note(start + ms(2000 + frame * 100));
        }
        assert_eq!(
            rate.summary(start + ms(3000)).as_deref(),
            Some("redraws_per_s mean=23.3 peak=60 total=70 over_s=3")
        );
    }
}
