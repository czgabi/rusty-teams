//! Middle-click autoscroll, as in the Teams client and Chromium on Windows.
//!
//! A middle press over a scroll view anchors there. Holding the button and
//! moving away scrolls while held (release ends it); a press and release
//! without moving toggles the mode on until any button, any key or a lost
//! window focus ends it. The speed grows with the distance from the anchor
//! past a dead zone.
//!
//! One window-level listener drives every scroll view: each frame it sends a
//! wheel event at the anchor, so whichever view is under the anchor scrolls
//! the way it scrolls for the wheel, with no per-view code.
//!
//! A middle click that something else takes stays theirs: a link opens on
//! the release and stops it there, so the mode never starts.

use std::time::{Duration, Instant};

use app_base::theme;
use gpui_kit::*;

/// Pointer travel from the anchor that does not scroll yet.
const DEAD_ZONE: f32 = 10.;
/// Fastest scroll, in pixels per second.
const MAX_SPEED: f32 = 6000.;
/// Pixels per wheel line: the line height lists assume for wheel lines.
const LINE: f32 = 20.;
const FRAME: Duration = Duration::from_millis(16);
const INDICATOR: f32 = 26.;

#[derive(Default)]
enum Mode {
    #[default]
    Idle,
    /// The middle button is down; `dragged` once it left the dead zone.
    Held {
        anchor: Point<Pixels>,
        dragged: bool,
    },
    /// Released without moving; waits for the release to reach the window
    /// unclaimed (a link stops it on the way).
    Released { anchor: Point<Pixels> },
    /// Toggled on by a middle click.
    Toggled { anchor: Point<Pixels> },
}

#[derive(Default)]
pub struct Autoscroll {
    mode: Mode,
    /// The real pointer: the window's own position jumps to the anchor with
    /// each wheel event sent there.
    pointer: Point<Pixels>,
    last_tick: Option<Instant>,
    ticker: Option<Task<()>>,
}

impl Autoscroll {
    fn anchor(&self) -> Option<Point<Pixels>> {
        match self.mode {
            Mode::Idle | Mode::Released { .. } => None,
            Mode::Held { anchor, .. } | Mode::Toggled { anchor } => Some(anchor),
        }
    }

    fn shows_indicator(&self) -> bool {
        matches!(
            self.mode,
            Mode::Held { dragged: true, .. } | Mode::Toggled { .. }
        )
    }

    fn stop(&mut self) {
        self.mode = Mode::Idle;
        self.ticker = None;
        self.last_tick = None;
    }
}

/// Speed along one axis, in pixels per second, for a pointer `distance`
/// pixels from the anchor (signed; positive is down or right).
pub fn autoscroll_speed(distance: f32) -> f32 {
    let past = (distance.abs() - DEAD_ZONE).max(0.);
    let speed = (past * 6. + past * past * 0.05).min(MAX_SPEED);
    speed.copysign(distance)
}

/// The listeners and the anchor mark. Place the first before the window's
/// content, so its bubble-phase listeners run after every view under the
/// pointer had its turn, and the second after it, so the mark is on top.
pub fn middle_click_autoscroll(
    window: &mut Window,
    cx: &mut App,
) -> (impl IntoElement + use<>, impl IntoElement + use<>) {
    let state = window.use_keyed_state("middle-click-autoscroll", cx, |_, _| Autoscroll::default());
    let listeners = canvas(|_, _, _| {}, {
        let state = state.clone();
        move |_, _, window, _| paint_listeners(state, window)
    })
    .absolute()
    .size_0();
    let indicator = canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let autoscroll = state.read(cx);
            let Some(anchor) = autoscroll.anchor().filter(|_| autoscroll.shows_indicator()) else {
                return;
            };
            window.set_window_cursor_style(CursorStyle::ResizeUpDown);
            let half = px(INDICATOR / 2.);
            let ring = Bounds::new(
                anchor - point(half, half),
                size(px(INDICATOR), px(INDICATOR)),
            );
            window.paint_quad(quad(
                ring,
                half,
                theme::surface_raised(),
                px(1.5),
                theme::text_muted(),
                BorderStyle::Solid,
            ));
            let dot = px(4.);
            window.paint_quad(
                fill(
                    Bounds::new(anchor - point(dot / 2., dot / 2.), size(dot, dot)),
                    theme::text_muted(),
                )
                .corner_radii(dot / 2.),
            );
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    (listeners, indicator)
}

fn paint_listeners(state: Entity<Autoscroll>, window: &mut Window) {
    // Any press while on ends it and does nothing else, like Chromium.
    window.on_mouse_event({
        let state = state.clone();
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let active = state.update(cx, |state, _| {
                    let active = state.anchor().is_some();
                    if active || matches!(state.mode, Mode::Released { .. }) {
                        state.stop();
                    }
                    active
                });
                if active {
                    window.prevent_default();
                    cx.stop_propagation();
                    window.refresh();
                }
                return;
            }
            // Not `default_prevented`: a focusable view under the pointer
            // prevents the default of every press it takes focus from.
            if event.button != MouseButton::Middle {
                return;
            }
            state.update(cx, |state, _| {
                state.mode = Mode::Held {
                    anchor: event.position,
                    dragged: false,
                };
                state.pointer = event.position;
            });
            start_ticker(&state, window, cx);
        }
    });

    window.on_mouse_event({
        let state = state.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let now_shown = state.update(cx, |state, _| {
                state.pointer = event.position;
                if let Mode::Held { anchor, dragged } = &mut state.mode
                    && !*dragged
                    && (event.position - *anchor).magnitude() > f64::from(DEAD_ZONE)
                {
                    *dragged = true;
                    return true;
                }
                false
            });
            if now_shown {
                window.refresh();
            }
        }
    });

    window.on_mouse_event({
        let state = state.clone();
        move |event: &MouseUpEvent, phase, window, cx| {
            if event.button != MouseButton::Middle {
                return;
            }
            match phase {
                DispatchPhase::Capture => {
                    let swallow = state.update(cx, |state, _| match state.mode {
                        // Held and moved: the release ends the scroll, and
                        // no link under it opens.
                        Mode::Held { dragged: true, .. } => {
                            state.stop();
                            true
                        }
                        Mode::Held { anchor, .. } => {
                            state.mode = Mode::Released { anchor };
                            false
                        }
                        _ => false,
                    });
                    if swallow {
                        window.prevent_default();
                        cx.stop_propagation();
                        window.refresh();
                    } else {
                        // A view that took the click stopped the release
                        // before it reached the window: forget the press.
                        let state = state.clone();
                        window.defer(cx, move |window, cx| {
                            state.update(cx, |state, _| {
                                if matches!(state.mode, Mode::Released { .. }) {
                                    state.stop();
                                }
                            });
                            window.refresh();
                        });
                    }
                }
                DispatchPhase::Bubble => {
                    state.update(cx, |state, _| {
                        if let Mode::Released { anchor } = state.mode {
                            state.mode = Mode::Toggled { anchor };
                        }
                    });
                    window.refresh();
                }
            }
        }
    });

    // Any key ends it; Escape only ends it.
    window.on_key_event({
        let state = state.clone();
        move |event: &KeyDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let active = state.update(cx, |state, _| {
                let active = state.anchor().is_some();
                if active {
                    state.stop();
                }
                active
            });
            if active {
                window.refresh();
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
            }
        }
    });
}

fn start_ticker(state: &Entity<Autoscroll>, window: &mut Window, cx: &mut App) {
    let weak = state.downgrade();
    let task = window.spawn(cx, async move |cx| {
        loop {
            cx.background_executor().timer(FRAME).await;
            let Some(state) = weak.upgrade() else {
                return;
            };
            let keep = cx
                .update(|window, cx| tick(&state, window, cx))
                .unwrap_or(false);
            if !keep {
                return;
            }
        }
    });
    state.update(cx, |state, _| {
        state.ticker = Some(task);
        state.last_tick = Some(Instant::now());
    });
}

/// Sends one frame's wheel event at the anchor. False once the mode ended.
fn tick(state: &Entity<Autoscroll>, window: &mut Window, cx: &mut App) -> bool {
    if !window.is_window_active() {
        state.update(cx, |state, _| state.stop());
        window.refresh();
        return false;
    }
    let step = state.update(cx, |state, _| {
        let now = Instant::now();
        let elapsed = state
            .last_tick
            .replace(now)
            .map_or(FRAME, |last| now - last)
            .min(FRAME * 4)
            .as_secs_f32();
        match state.mode {
            Mode::Idle => None,
            Mode::Released { .. } => Some(None),
            Mode::Held { anchor, .. } | Mode::Toggled { anchor } => {
                let offset = state.pointer - anchor;
                let dx = autoscroll_speed(offset.x.as_f32()) * elapsed;
                let dy = autoscroll_speed(offset.y.as_f32()) * elapsed;
                Some((dx != 0. || dy != 0.).then_some((anchor, dx, dy)))
            }
        }
    });
    let Some(step) = step else {
        return false;
    };
    if let Some((anchor, dx, dy)) = step {
        // A wheel turned towards the user scrolls down, so the pointer below
        // the anchor sends a negative wheel delta.
        window.dispatch_event(
            PlatformInput::ScrollWheel(ScrollWheelEvent {
                position: anchor,
                delta: ScrollDelta::Lines(point(-dx / LINE, -dy / LINE)),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
            }),
            cx,
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::autoscroll_speed;

    #[test]
    fn speed_is_zero_in_the_dead_zone_and_grows_with_distance_up_to_a_cap() {
        assert_eq!(autoscroll_speed(0.), 0.);
        assert_eq!(autoscroll_speed(-10.), 0.);
        assert!(autoscroll_speed(20.) > 0.);
        assert!(autoscroll_speed(-20.) < 0.);
        assert!(autoscroll_speed(200.) > autoscroll_speed(50.));
        assert_eq!(autoscroll_speed(5000.), 6000.);
    }
}
