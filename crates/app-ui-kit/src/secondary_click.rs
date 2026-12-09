use gpui_kit::*;

/// Whether right-click menus open on the right release over the pressed element (Windows, like
/// Explorer and the vendored `ContextMenu`) or on the right press (macOS and Linux, like their
/// native menus).
pub const SECONDARY_ON_RELEASE: bool = cfg!(target_os = "windows");

pub trait SecondaryClickExt: StatefulInteractiveElement + Sized {
    /// Runs `action` with the pointer position on a right-click, when the platform's menus open:
    /// see [`SECONDARY_ON_RELEASE`]. With `stop_press` the right press does not reach ancestors.
    fn on_secondary_click(
        self,
        stop_press: bool,
        action: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        if SECONDARY_ON_RELEASE {
            self.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                if stop_press {
                    cx.stop_propagation();
                }
            })
            .on_aux_click(move |event, window, cx| {
                if let Some(at) = event.mouse_position().filter(|_| event.is_right_click()) {
                    action(at, window, cx);
                }
            })
        } else {
            self.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                if stop_press {
                    cx.stop_propagation();
                }
                action(event.position, window, cx);
            })
        }
    }
}

impl<E: StatefulInteractiveElement> SecondaryClickExt for E {}
