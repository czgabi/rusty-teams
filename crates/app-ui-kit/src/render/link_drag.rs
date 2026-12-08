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

/// Whether a link drag is running: the mouse-up a drop onto this window produces is not a click.
pub(super) fn dragging() -> bool {
    #[cfg(windows)]
    {
        windows_drag::DRAGGING.get()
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
        pub(super) static DRAGGING: Cell<bool> = const { Cell::new(false) };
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
                press.take_if(|press| left_drag_rect(press.origin, event.position, rect, scale))
            });
            if let Some(press) = started {
                start(press.url, window, cx);
            }
        });
        window.on_mouse_event(|_: &MouseUpEvent, phase, _, _| {
            if phase.bubble() {
                PRESS.set(None);
            }
        });
    }

    /// Whether the pointer moved more than the system drag distance (`rect`, physical
    /// pixels either side) away from the press, on either axis.
    pub(super) fn left_drag_rect(
        origin: Point<Pixels>,
        position: Point<Pixels>,
        rect: (i32, i32),
        scale: f32,
    ) -> bool {
        let moved = |from: Pixels, to: Pixels| ((to - from) / px(1.)).abs() * scale;
        moved(origin.x, position.x) > rect.0 as f32 || moved(origin.y, position.y) > rect.1 as f32
    }

    /// The drag loop is modal and pumps this window's messages, so it runs from a task,
    /// outside the event that asked for it.
    fn start(url: String, window: &mut Window, cx: &mut App) {
        window
            .spawn(cx, async move |cx| {
                let began = cx
                    .update(|window, cx| {
                        // Released before the task ran: no drag, the release was handled.
                        if !app_base::link_drag::left_button_down() {
                            return false;
                        }
                        DRAGGING.set(true);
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
                        true
                    })
                    .unwrap_or(false);
                if !began {
                    return;
                }
                app_base::link_drag::drag_url(&url);
                DRAGGING.set(false);
                cx.update(|window, _| window.refresh()).ok();
            })
            .detach();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use gpui_kit::{point, px};

    use super::windows_drag::left_drag_rect;

    #[test]
    fn a_drag_starts_only_past_the_system_distance_in_physical_pixels() {
        let origin = point(px(100.), px(100.));
        assert!(!left_drag_rect(
            origin,
            point(px(104.), px(96.)),
            (4, 4),
            1.
        ));
        assert!(left_drag_rect(
            origin,
            point(px(104.5), px(100.)),
            (4, 4),
            1.
        ));
        assert!(left_drag_rect(origin, point(px(100.), px(95.)), (4, 4), 1.));
        // At 200 % a logical pixel is two physical ones.
        assert!(!left_drag_rect(
            origin,
            point(px(102.), px(100.)),
            (4, 4),
            2.
        ));
        assert!(left_drag_rect(
            origin,
            point(px(102.5), px(100.)),
            (4, 4),
            2.
        ));
    }
}
