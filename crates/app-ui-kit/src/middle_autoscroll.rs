//! Middle-click autoscroll, as in the Teams client and Chromium on Windows.
//!
//! A middle press over a view that can scroll anchors there. Holding the
//! button and moving away scrolls while held (release ends it); a press and
//! release without moving toggles the mode on until any button, any key, the
//! wheel or a lost window focus ends it. The press or key that ends it does
//! nothing else. The speed grows with the distance from the anchor past a
//! dead zone.
//!
//! A root plugin, so every window has it: its listeners run before the rest of
//! the window's, text selection included, and its bubble listeners after them.
//! Each frame it sends a wheel event at the anchor, so whichever view is under
//! the anchor scrolls the way it scrolls for the wheel, with no per-view code.
//!
//! A middle press something else takes stays theirs: links, link cards and
//! editable fields stop it, so the mode never starts. An element that only
//! takes the middle release (an aux click) stops the release before it
//! reaches the window, and the press is dropped then.

use std::time::{Duration, Instant};

use app_base::{theme, user_activity};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::*;

/// Pointer travel from the anchor that does not scroll yet.
const DEAD_ZONE: f32 = 15.;
/// Fastest scroll, in pixels per second.
const MAX_SPEED: f32 = 6000.;
/// The frame time assumed for the first frame and the longest one counted.
const FRAME: Duration = Duration::from_millis(16);
const INDICATOR: f32 = 26.;

/// Gives every window opened after this middle-click autoscroll.
pub fn install(cx: &mut App) {
    Root::register_plugin(cx, Autoscroll::new);
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
enum Mode {
    #[default]
    Idle,
    /// The middle button is down; `dragged` once it left the dead zone.
    Held {
        anchor: Point<Pixels>,
        dragged: bool,
    },
    /// Released without moving; waits for the release to reach the window
    /// unclaimed (an aux click stops it on the way).
    Released { anchor: Point<Pixels> },
    /// Toggled on by a middle click.
    Toggled { anchor: Point<Pixels> },
}

impl Mode {
    /// The anchor while the mode scrolls.
    fn anchor(self) -> Option<Point<Pixels>> {
        match self {
            Mode::Idle | Mode::Released { .. } => None,
            Mode::Held { anchor, .. } | Mode::Toggled { anchor } => Some(anchor),
        }
    }

    fn shows_indicator(self) -> bool {
        matches!(
            self,
            Mode::Held { dragged: true, .. } | Mode::Toggled { .. }
        )
    }

    /// The mode after the middle button went up; `swallow` when the release
    /// ended a held scroll and must reach nothing else.
    fn on_middle_release(self) -> (Mode, bool) {
        match self {
            Mode::Held { dragged: true, .. } => (Mode::Idle, true),
            Mode::Held { anchor, .. } => (Mode::Released { anchor }, false),
            other => (other, false),
        }
    }
}

pub struct Autoscroll {
    this: WeakEntity<Self>,
    mode: Mode,
    /// The real pointer: the window's own position jumps to the anchor with
    /// each wheel event sent there.
    pointer: Point<Pixels>,
    /// A wheel event went to the anchor since the mode started, so the
    /// window's pointer is there and not at `pointer`.
    pointer_moved: bool,
    /// The button whose press ended the mode: its release is swallowed too.
    swallow_release: Option<MouseButton>,
    last_tick: Option<Instant>,
    /// Tells this mode's frame loop from an earlier one still scheduled.
    generation: u64,
    _keys: Subscription,
}

impl RootPlugin for Autoscroll {
    fn decorate(
        &self,
        surface: AnyElement,
        _root: &Root,
        _window: &mut Window,
        _cx: &mut App,
    ) -> impl IntoElement {
        // Painted before the surface: the capture listeners run before every
        // other one, the text selection's too, and the bubble ones last.
        let this = self.this.clone();
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| paint_listeners(this.clone(), window),
                )
                .absolute()
                .size_0(),
            )
            .child(surface)
    }
}

impl Render for Autoscroll {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let anchor = self.mode.anchor().filter(|_| self.mode.shows_indicator());
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if let Some(anchor) = anchor {
                    paint_indicator(anchor, window);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl Autoscroll {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let own_window = window.window_handle();
        // Before key bindings and key listeners: the key that ends the mode
        // does nothing else (Escape does not also close a reply, Enter does
        // not send), as in Chromium.
        let keys = cx.intercept_keystrokes({
            let this = this.clone();
            move |_, window, cx| {
                if window.window_handle() != own_window {
                    return;
                }
                let ended = this
                    .update(cx, |this, cx| this.end(true, window, cx))
                    .unwrap_or(false);
                if ended {
                    cx.stop_propagation();
                }
            }
        });
        Autoscroll {
            this,
            mode: Mode::Idle,
            pointer: Point::default(),
            pointer_moved: false,
            swallow_release: None,
            last_tick: None,
            generation: 0,
            _keys: keys,
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    /// Ends a scrolling mode; false when none was on. `restore_pointer` when
    /// the event that ended it did not put the window's pointer back itself.
    fn end(&mut self, restore_pointer: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let active = self.mode.anchor().is_some();
        self.set_mode(Mode::Idle, cx);
        self.last_tick = None;
        if std::mem::take(&mut self.pointer_moved) && restore_pointer {
            let position = self.pointer;
            window.defer(cx, move |window, cx| {
                let moved = MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: window.modifiers(),
                };
                user_activity::synthetic(|| window.dispatch_event(moved.to_platform_input(), cx));
            });
        }
        active
    }

    fn start(&mut self, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(
            Mode::Held {
                anchor,
                dragged: false,
            },
            cx,
        );
        self.pointer = anchor;
        self.pointer_moved = false;
        self.last_tick = Some(Instant::now());
        self.generation = self.generation.wrapping_add(1);
        schedule(self.this.clone(), self.generation, window);
    }
}

/// Speed along one axis, in pixels per second, for a pointer `distance`
/// pixels from the anchor (signed; positive is down or right).
pub fn autoscroll_speed(distance: f32) -> f32 {
    let past = (distance.abs() - DEAD_ZONE).max(0.);
    let speed = (past * 6. + past * past * 0.05).min(MAX_SPEED);
    speed.copysign(distance)
}

fn paint_indicator(anchor: Point<Pixels>, window: &mut Window) {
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
}

fn paint_listeners(this: WeakEntity<Autoscroll>, window: &mut Window) {
    window.on_mouse_event({
        let this = this.clone();
        move |event: &MouseDownEvent, phase, window, cx| {
            let Some(state) = this.upgrade() else {
                return;
            };
            if phase == DispatchPhase::Capture {
                // Before anything can take this press, so no link keeps an
                // older press for its release.
                crate::render::link_click::forget_press();
                // Any press while on ends it and does nothing else, like
                // Chromium: no click, no selection change; nor does its release.
                let ended = state.update(cx, |state, cx| {
                    state.swallow_release = None;
                    let ended = state.end(false, window, cx);
                    if ended {
                        state.swallow_release = Some(event.button);
                    }
                    ended
                });
                if ended {
                    window.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
            // Not `default_prevented`: a focusable view under the pointer
            // prevents the default of every press it takes focus from.
            if event.button == MouseButton::Middle && window.scrollable_at(event.position) {
                state.update(cx, |state, cx| state.start(event.position, window, cx));
            }
        }
    });

    window.on_mouse_event({
        let this = this.clone();
        move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || user_activity::is_synthetic() {
                return;
            }
            let Some(state) = this.upgrade() else {
                return;
            };
            state.update(cx, |state, cx| {
                state.pointer = event.position;
                if let Mode::Held {
                    anchor,
                    dragged: false,
                } = state.mode
                    && (event.position - anchor).magnitude() > f64::from(DEAD_ZONE)
                {
                    state.set_mode(
                        Mode::Held {
                            anchor,
                            dragged: true,
                        },
                        cx,
                    );
                }
            });
        }
    });

    window.on_mouse_event({
        let this = this.clone();
        move |event: &MouseUpEvent, phase, window, cx| {
            let Some(state) = this.upgrade() else {
                return;
            };
            match phase {
                DispatchPhase::Capture => {
                    let swallow = state.update(cx, |state, cx| {
                        if state.swallow_release == Some(event.button) {
                            state.swallow_release = None;
                            return true;
                        }
                        if event.button != MouseButton::Middle {
                            return false;
                        }
                        let (mode, swallow) = state.mode.on_middle_release();
                        if mode == Mode::Idle {
                            state.end(false, window, cx);
                        } else {
                            state.set_mode(mode, cx);
                        }
                        swallow
                    });
                    if swallow {
                        window.prevent_default();
                        cx.stop_propagation();
                    } else if event.button == MouseButton::Middle {
                        // An element that took the click stopped the release
                        // before it reached the window: forget the press.
                        let state = state.downgrade();
                        window.defer(cx, move |window, cx| {
                            state
                                .update(cx, |state, cx| {
                                    if matches!(state.mode, Mode::Released { .. }) {
                                        state.end(true, window, cx);
                                    }
                                })
                                .ok();
                        });
                    }
                }
                DispatchPhase::Bubble => {
                    if event.button != MouseButton::Middle {
                        return;
                    }
                    state.update(cx, |state, cx| {
                        if let Mode::Released { anchor } = state.mode {
                            state.set_mode(Mode::Toggled { anchor }, cx);
                        }
                    });
                }
            }
        }
    });

    // The wheel ends it, as in Chromium and Firefox, and still scrolls.
    window.on_mouse_event(move |_: &ScrollWheelEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || user_activity::is_synthetic() {
            return;
        }
        if let Some(state) = this.upgrade() {
            state.update(cx, |state, cx| state.end(false, window, cx));
        }
    });
}

/// Runs one tick on the next frame, and the next one after it while the mode
/// lasts: one wheel event per drawn frame, however long a frame takes.
fn schedule(this: WeakEntity<Autoscroll>, generation: u64, window: &Window) {
    window.on_next_frame(move |window, cx| {
        if tick(&this, generation, window, cx) {
            schedule(this, generation, window);
        }
    });
}

/// Sends one frame's wheel event at the anchor. False once the mode ended.
fn tick(this: &WeakEntity<Autoscroll>, generation: u64, window: &mut Window, cx: &mut App) -> bool {
    let Some(state) = this.upgrade() else {
        return false;
    };
    let window_active = window.is_window_active();
    let step = state.update(cx, |state, cx| {
        if state.generation != generation || state.mode == Mode::Idle {
            return None;
        }
        if !window_active {
            state.end(true, window, cx);
            return None;
        }
        let now = Instant::now();
        let elapsed = state
            .last_tick
            .replace(now)
            .map_or(FRAME, |last| now - last)
            .min(FRAME * 4)
            .as_secs_f32();
        let anchor = state.mode.anchor()?;
        let offset = state.pointer - anchor;
        let dx = autoscroll_speed(offset.x.as_f32()) * elapsed;
        let dy = autoscroll_speed(offset.y.as_f32()) * elapsed;
        Some((dx != 0. || dy != 0.).then_some((anchor, dx, dy)))
    });
    let Some(step) = step else {
        // Released waits for its release to resolve; the loop goes on.
        return state.read(cx).generation == generation
            && matches!(state.read(cx).mode, Mode::Released { .. });
    };
    // Nothing under the anchor can scroll any more (content shrank, a dialog
    // opened over it): send nothing.
    if let Some((anchor, dx, dy)) = step
        && window.scrollable_at(anchor)
    {
        state.update(cx, |state, _| state.pointer_moved = true);
        // A wheel turned towards the user scrolls down, so the pointer below
        // the anchor sends a negative delta. Pixels, not lines: lists and
        // other scroll views count a line differently.
        let wheel = ScrollWheelEvent {
            position: anchor,
            delta: ScrollDelta::Pixels(point(px(-dx), px(-dy))),
            // Held Ctrl or Shift would turn the scroll into a zoom or a
            // sideways scroll in views that read them; autoscroll only scrolls.
            modifiers: Modifiers {
                control: false,
                shift: false,
                ..window.modifiers()
            },
            touch_phase: TouchPhase::Moved,
        };
        user_activity::synthetic(|| window.dispatch_event(PlatformInput::ScrollWheel(wheel), cx));
    }
    true
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};

    use super::{Mode, autoscroll_speed};

    #[test]
    fn speed_is_zero_in_the_dead_zone_and_grows_with_distance_up_to_a_cap() {
        assert_eq!(autoscroll_speed(0.), 0.);
        assert_eq!(autoscroll_speed(-10.), 0.);
        assert_eq!(autoscroll_speed(15.), 0.);
        assert!(autoscroll_speed(20.) > 0.);
        assert!(autoscroll_speed(-20.) < 0.);
        assert!(autoscroll_speed(200.) > autoscroll_speed(50.));
        assert_eq!(autoscroll_speed(5000.), 6000.);
    }

    #[test]
    fn a_held_drag_ends_on_release_and_a_still_click_waits_to_toggle() {
        let anchor = point(px(10.), px(10.));
        let dragged = Mode::Held {
            anchor,
            dragged: true,
        };
        assert_eq!(dragged.on_middle_release(), (Mode::Idle, true));
        let still = Mode::Held {
            anchor,
            dragged: false,
        };
        assert_eq!(
            still.on_middle_release(),
            (Mode::Released { anchor }, false)
        );
        let toggled = Mode::Toggled { anchor };
        assert_eq!(toggled.on_middle_release(), (toggled, false));
    }

    #[test]
    fn only_a_scrolling_mode_has_an_anchor_and_a_mark() {
        let anchor = point(px(1.), px(2.));
        assert_eq!(Mode::Idle.anchor(), None);
        assert_eq!(Mode::Released { anchor }.anchor(), None);
        assert_eq!(Mode::Toggled { anchor }.anchor(), Some(anchor));
        assert!(
            !Mode::Held {
                anchor,
                dragged: false
            }
            .shows_indicator()
        );
        assert!(Mode::Toggled { anchor }.shows_indicator());
    }
}
