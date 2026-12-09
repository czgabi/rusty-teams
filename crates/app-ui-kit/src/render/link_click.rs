//! Opening a link in message text on a click, as a browser does: the press and the release
//! land on the same link. A middle click opens it too, as in Teams, and stays the link's: it
//! does not start middle-click autoscroll.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TextSelection;
use gpui_kit::*;

use super::hooks::{is_openable_link, open_link, open_profile_link};
use super::link_drag;

/// The link of one text element at a window position: its index among the element's links,
/// and its URL.
pub(super) type LinkAt = dyn Fn(Point<Pixels>) -> Option<(usize, String)>;

thread_local! {
    /// The button and position of the last press that landed on a link. Every press clears
    /// it first, so a press something else takes (the one ending autoscroll, a drag on a
    /// scrollbar or a resize edge) leaves its release no link to open.
    static PRESS: Cell<Option<(MouseButton, Point<Pixels>)>> = const { Cell::new(None) };
}

/// Forgets the last press on a link: called for a press before anything can take it.
pub fn forget_press() {
    PRESS.set(None);
}

/// Registers this frame's listeners that open a link of the text in `hitbox` on a left or
/// middle click.
pub(super) fn listen(hitbox: &Hitbox, link_at: Rc<LinkAt>, window: &mut Window) {
    window.on_mouse_event({
        let (hitbox, link_at) = (hitbox.clone(), link_at.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase.capture() {
                forget_press();
                return;
            }
            if !matches!(event.button, MouseButton::Left | MouseButton::Middle)
                || !hitbox.is_hovered(window)
            {
                return;
            }
            let Some((_, url)) = link_at(event.position) else {
                return;
            };
            if event.button == MouseButton::Middle {
                if !is_openable_link(&url) {
                    return;
                }
                cx.stop_propagation();
            }
            PRESS.set(Some((event.button, event.position)));
        }
    });
    let hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if !phase.bubble() || !hitbox.is_hovered(window) {
            return;
        }
        let Some((button, origin)) = PRESS.get() else {
            return;
        };
        if button != event.button || !hitbox.bounds.contains(&origin) {
            return;
        }
        let (Some((link, url)), Some((pressed, _))) = (link_at(event.position), link_at(origin))
        else {
            return;
        };
        if link != pressed {
            return;
        }
        if button == MouseButton::Middle {
            cx.stop_propagation();
            open_link(&url, cx);
            return;
        }
        if link_drag::suppress_click() || !TextSelection::selected_text(window, cx).is_empty() {
            return;
        }
        if !open_profile_link(&url, event.position, cx) {
            open_link(&url, cx);
        }
    });
}
