use std::time::{Duration, Instant};

use calling::video_frame::PERSON_FPS;

/// Video redraws are paced to the fastest stream rate: streams out of phase
/// would otherwise each trigger their own redraw of the whole call window.
pub const VIDEO_REDRAW_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / PERSON_FPS as u64);

/// When the call window may take the next batch of video frames.
#[derive(Debug, Default)]
pub struct VideoPace {
    last: Option<Instant>,
    waiting: bool,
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
        if self.waiting {
            return PaceStep::Waiting;
        }
        let since = self.last.map(|last| now.saturating_duration_since(last));
        match since {
            Some(since) if since < VIDEO_REDRAW_INTERVAL => {
                self.waiting = true;
                PaceStep::After(VIDEO_REDRAW_INTERVAL - since)
            }
            _ => {
                self.last = Some(now);
                PaceStep::Now
            }
        }
    }

    pub fn timer_fired(&mut self, now: Instant) {
        self.waiting = false;
        self.last = Some(now);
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
            if let Some(due) = timer_at.filter(|due| *due <= at) {
                pace.timer_fired(due);
                redraws += 1;
                timer_at = None;
            }
            match pace.frames_ready(at) {
                PaceStep::Now => redraws += 1,
                PaceStep::After(wait) => timer_at = Some(at + wait),
                PaceStep::Waiting => {}
            }
        }
        assert!((28..=31).contains(&redraws), "{redraws} redraws");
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
        pace.timer_fired(start + ms(10) + wait);
        assert!(matches!(
            pace.frames_ready(start + ms(40)),
            PaceStep::After(_)
        ));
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
