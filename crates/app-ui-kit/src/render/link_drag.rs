//! Dragging a link out of a message into another app, as a browser does: a press on a link
//! that moves past the system drag distance hands the link's URL to the system drag loop.
//! Windows only; elsewhere a press on a link selects text as before.

use gpui_kit::{Hitbox, HitboxBehavior, IntoElement, Pixels, Point, Styled as _, Window, canvas};

/// An overlay for a `relative` parent that is a link as a whole (a link preview card): a press
/// on it that turns into a drag hands `url` to another app. A click still reaches the parent.
pub fn link_drag_area(url: String) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| listen(&hitbox, move |_| Some(url.clone()), window),
    )
    .absolute()
    .size_full()
}

/// Registers this frame's listeners that start a link drag from text in `hitbox`.
/// `url_at` answers the link under a window position.
#[cfg(windows)]
pub(super) fn listen(
    hitbox: &Hitbox,
    url_at: impl Fn(Point<Pixels>) -> Option<String> + 'static,
    window: &mut Window,
) {
    windows_drag::listen(hitbox, url_at, window)
}

#[cfg(not(windows))]
pub(super) fn listen(
    _hitbox: &Hitbox,
    _url_at: impl Fn(Point<Pixels>) -> Option<String> + 'static,
    _window: &mut Window,
) {
}

/// Whether a left release is not a click on a link: the press it ends turned into a link
/// drag. That covers the mouse-up GPUI makes for a drop onto this window during the drag, the
/// release after Escape cancelled a drag, and one still queued when a quick flick began it.
pub(super) fn suppress_click() -> bool {
    #[cfg(windows)]
    {
        windows_drag::DRAGGED.get()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod windows_drag {
    use std::cell::{Cell, RefCell};

    use gpui_kit::base::TextSelection;
    use gpui_kit::*;

    struct Press {
        origin: Point<Pixels>,
        url: String,
    }

    thread_local! {
        static PRESS: RefCell<Option<Press>> = const { RefCell::new(None) };
        /// Set when a press turns into a drag, cleared by the next left press: any left release
        /// before that ends this press. Not cleared on that release: its listeners run in
        /// paint order, and another link's click listener may run after the one clearing it.
        pub(super) static DRAGGED: Cell<bool> = const { Cell::new(false) };
    }

    /// Far outside every window: a release there hits no element.
    const NOWHERE: Point<Pixels> = Point {
        x: px(-100_000.),
        y: px(-100_000.),
    };

    pub(super) fn listen(
        hitbox: &Hitbox,
        url_at: impl Fn(Point<Pixels>) -> Option<String> + 'static,
        window: &mut Window,
    ) {
        let hitbox = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            if phase.capture() {
                PRESS.set(None);
                if event.button == MouseButton::Left {
                    DRAGGED.set(false);
                }
                return;
            }
            // Alt+drag selects a link's text instead, as in a browser.
            if event.button != MouseButton::Left
                || event.click_count != 1
                || event.modifiers.alt
                || !hitbox.is_hovered(window)
            {
                return;
            }
            // The URL a click opens, and only web and mail links.
            if let Some(url) =
                url_at(event.position).and_then(|url| app_base::link_drag::draggable_url(&url))
            {
                PRESS.set(Some(Press {
                    origin: event.position,
                    url,
                }));
            }
        });
        window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() || PRESS.with_borrow(Option::is_none) {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                PRESS.set(None);
                return;
            }
            let rect = app_base::link_drag::drag_rect();
            let scale = window.scale_factor();
            let started = PRESS.with_borrow_mut(|press| {
                press.take_if(|press| {
                    app_base::link_drag::past_drag_distance(
                        press.origin,
                        event.position,
                        rect,
                        scale,
                    )
                })
            });
            if let Some(press) = started {
                DRAGGED.set(true);
                start(press.url, window, cx);
            }
        });
        window.on_mouse_event(|_: &MouseUpEvent, phase, _, _| {
            if phase.bubble() {
                PRESS.set(None);
            }
        });
    }

    /// The drag loop is modal and pumps this window's messages, so it runs from a task,
    /// outside the event that asked for it.
    fn start(url: String, window: &mut Window, cx: &mut App) {
        window
            .spawn(cx, async move |cx| {
                let still_pressed = cx
                    .update(|window, cx| {
                        TextSelection::clear(window, cx);
                        // The drag loop keeps the button-up from the window. Release the press
                        // now, where nothing is, so no element stays pressed or clicks later.
                        let release = MouseUpEvent {
                            button: MouseButton::Left,
                            position: NOWHERE,
                            modifiers: window.modifiers(),
                            click_count: 1,
                        };
                        window.dispatch_event(release.to_platform_input(), cx);
                        // Released already (its mouse-up may still be queued): no drag, and
                        // `DRAGGED` keeps that mouse-up from opening the link.
                        app_base::link_drag::left_button_down()
                    })
                    .unwrap_or(false);
                if still_pressed {
                    app_base::link_drag::drag_url(&url);
                }
                cx.update(|window, cx| {
                    // GPUI still has the pointer where the release above put it: move it back
                    // to where it is, so hover and the cursor follow it again. Not when another
                    // window is under it: GPUI's pointer stays outside, so nothing hovers.
                    if let Some(position) = app_base::link_drag::cursor_position(window) {
                        let moved = MouseMoveEvent {
                            position,
                            pressed_button: None,
                            modifiers: window.modifiers(),
                        };
                        window.dispatch_event(moved.to_platform_input(), cx);
                    }
                    window.refresh();
                })
                .ok();
            })
            .detach();
    }
}
