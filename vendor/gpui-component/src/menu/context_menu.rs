use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    Anchor, AnyElement, AnyWindowHandle, App, Bounds, Context, DismissEvent, Element, ElementId,
    Entity, FocusHandle, Focusable, Global, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Position, Style, StyleRefinement, Styled,
    Subscription, Window, anchored, deferred, div, point, px,
};

use crate::menu::PopupMenu;

/// A extension trait for adding a context menu to an element.
pub trait ContextMenuExt: InteractiveElement + ParentElement + Styled {
    /// Add a context menu to the element.
    ///
    /// This will changed the element to be `relative` positioned, and add a child `ContextMenu` element.
    /// Because the `ContextMenu` element is positioned `absolute`, it will not affect the layout of the parent element.
    #[track_caller]
    fn context_menu(
        mut self,
        f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> ContextMenu<Self>
    where
        Self: Sized,
    {
        // The ID must be stable across renders, otherwise the element state
        // (open menu) is lost on every re-render.
        let caller = std::panic::Location::caller();
        let id = self
            .interactivity()
            .element_id
            .as_ref()
            .map(menu_id)
            .unwrap_or_else(|| ElementId::CodeLocation(*caller));
        ContextMenu::new(id, self).menu(f)
    }
}

impl<E: InteractiveElement + ParentElement + Styled> ContextMenuExt for E {}

fn menu_id(trigger: &ElementId) -> ElementId {
    ElementId::Name(format!("context-menu-{:?}", trigger).into())
}

/// Opens the context menu of the trigger with the element ID `trigger` from
/// the keyboard (Shift+F10, the Menu key), at the trigger rather than the
/// pointer. The first of `triggers` visible on the next frame opens, at the
/// visible part of the trigger; a trigger that is not drawn or is clipped out
/// of view (scrolled away, another page) opens nothing, and the request is
/// dropped. Only triggers with their own `ElementId` can be named.
pub fn open_context_menu_from_keyboard(
    triggers: impl IntoIterator<Item = ElementId>,
    window: &mut Window,
    cx: &mut App,
) {
    let generation = {
        let request = cx.default_global::<KeyboardMenuRequest>();
        request.generation += 1;
        request.pending = Some((
            window.window_handle(),
            triggers.into_iter().map(|id| menu_id(&id)).collect(),
        ));
        request.generation
    };
    // On-next-frame callbacks run before that frame draws: the nested one
    // drops this request if no trigger took it, before the frame after. A
    // later request has its own generation and is left alone.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |_, cx| drop_keyboard_request(generation, cx));
    });
    window.refresh();
}

#[derive(Default)]
struct KeyboardMenuRequest {
    generation: u64,
    pending: Option<(AnyWindowHandle, Vec<ElementId>)>,
}

impl Global for KeyboardMenuRequest {}

/// Drops the pending request if it is still the one of `generation`.
fn drop_keyboard_request(generation: u64, cx: &mut App) {
    if let Some(request) = cx.try_global::<KeyboardMenuRequest>()
        && request.generation == generation
    {
        cx.global_mut::<KeyboardMenuRequest>().pending = None;
    }
}

/// Takes a pending keyboard request naming `id` in this window and returns
/// where its menu opens: inside the part of `bounds` that `visible` shows.
/// A trigger clipped out of view leaves the request to another trigger.
fn take_keyboard_request(
    id: &ElementId,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    window: &Window,
    cx: &mut App,
) -> Option<Point<Pixels>> {
    let handle = window.window_handle();
    let request = cx.try_global::<KeyboardMenuRequest>()?;
    let named = request
        .pending
        .as_ref()
        .is_some_and(|(window, ids)| *window == handle && ids.contains(id));
    let shown = bounds.intersect(&visible);
    if !named || shown.size.width <= px(0.) || shown.size.height <= px(0.) {
        return None;
    }
    cx.global_mut::<KeyboardMenuRequest>().pending = None;
    Some(keyboard_position(shown))
}

/// Where a menu opened from the keyboard sits: inside the trigger near its
/// top-left corner, so `prepaint` sees the trigger as the one that draws it.
fn keyboard_position(bounds: Bounds<Pixels>) -> Point<Pixels> {
    let inset = |extent: Pixels| (extent / 2.).min(px(24.));
    bounds.origin + point(inset(bounds.size.width), inset(bounds.size.height))
}

/// A context menu that can be shown on right-click.
pub struct ContextMenu<E: ParentElement + Styled + Sized> {
    id: ElementId,
    element: Option<E>,
    menu: Option<Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>>,
    // This is not in use, just for style refinement forwarding.
    _ignore_style: StyleRefinement,
    anchor: Anchor,
}

impl<E: ParentElement + Styled> ContextMenu<E> {
    /// Create a new context menu with the given ID.
    pub fn new(id: impl Into<ElementId>, element: E) -> Self {
        Self {
            id: id.into(),
            element: Some(element),
            menu: None,
            anchor: Anchor::TopLeft,
            _ignore_style: StyleRefinement::default(),
        }
    }

    /// Build the context menu using the given builder function.
    #[must_use]
    fn menu<F>(mut self, builder: F) -> Self
    where
        F: Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    {
        self.menu = Some(Rc::new(builder));
        self
    }

    fn with_element_state<R>(
        &mut self,
        id: &GlobalElementId,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut Self, &mut ContextMenuState, &mut Window, &mut App) -> R,
    ) -> R {
        window.with_optional_element_state::<ContextMenuState, _>(
            Some(id),
            |element_state, window| {
                let mut element_state = element_state.unwrap().unwrap_or_default();
                let result = f(self, &mut element_state, window, cx);
                (result, Some(element_state))
            },
        )
    }
}

impl<E: ParentElement + Styled> ParentElement for ContextMenu<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if let Some(element) = &mut self.element {
            element.extend(elements);
        }
    }
}

impl<E: ParentElement + Styled> Styled for ContextMenu<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        if let Some(element) = &mut self.element {
            element.style()
        } else {
            &mut self._ignore_style
        }
    }
}

impl<E: ParentElement + Styled + IntoElement + 'static> IntoElement for ContextMenu<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

struct ContextMenuSharedState {
    menu_view: Option<Entity<PopupMenu>>,
    open: bool,
    position: Point<Pixels>,
    /// Where a right press over a trigger armed it. The menu opens on the
    /// release over the trigger that contains this point, so a press on one
    /// trigger and a release on another (even one sharing this state) opens
    /// nothing. Any later press drops it.
    armed_at: Option<Point<Pixels>>,
    /// Registered on this element's dispatch node every frame and never
    /// focused, so the menu can resolve its shortcut hints against the
    /// trigger's key contexts on the frame it opens: GPUI looks a handle up in
    /// the previously rendered frame, where the menu's own element is not yet.
    trigger_focus_handle: Option<FocusHandle>,
    _subscription: Option<Subscription>,
}

pub struct ContextMenuState {
    element: Option<AnyElement>,
    /// Whether this trigger draws the open menu this frame.
    ///
    /// Triggers without an `ElementId` fall back to their code location, so
    /// rows rendered from one call site share the element state and all see
    /// the menu as open. Only the trigger that was pressed draws it: stacked
    /// copies of one `PopupMenu` share an item's pending-click state, and the
    /// covered copies clear it on mouse up before the visible one fires.
    draws_menu: Rc<Cell<bool>>,
    shared_state: Rc<RefCell<ContextMenuSharedState>>,
}

impl Default for ContextMenuState {
    fn default() -> Self {
        Self {
            element: None,
            draws_menu: Rc::default(),
            shared_state: Rc::new(RefCell::new(ContextMenuSharedState {
                menu_view: None,
                open: false,
                position: Default::default(),
                armed_at: None,
                trigger_focus_handle: None,
                _subscription: None,
            })),
        }
    }
}

/// The deferred menu layer of one trigger.
///
/// Every trigger that shares the open state carries one, but only the trigger
/// whose bounds contain the press builds and lays out the menu, so an open
/// menu is rendered once per frame rather than once per row.
struct DeferredMenu {
    draws: Rc<Cell<bool>>,
    menu_view: Entity<PopupMenu>,
    position: Point<Pixels>,
    anchor: Anchor,
    menu: Option<AnyElement>,
}

impl DeferredMenu {
    fn build_menu(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        // Focus the menu, so that can be handle the action.
        let focus_handle = self.menu_view.focus_handle(cx);
        if !focus_handle.contains_focused(window, cx) {
            focus_handle.focus(window, cx);
        }

        deferred(
            anchored().child(
                div()
                    .w(window.bounds().size.width)
                    .h(window.bounds().size.height)
                    .on_scroll_wheel(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        anchored()
                            .position(self.position)
                            .snap_to_window_with_margin(px(8.))
                            .anchor(self.anchor)
                            .child(self.menu_view.clone()),
                    ),
            ),
        )
        .with_priority(gpui_base::POPUP_PRIORITY)
        .into_any()
    }
}

impl IntoElement for DeferredMenu {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for DeferredMenu {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // An empty absolute placeholder, where the menu's `anchored` root used
        // to sit, so the trigger's own layout is unchanged.
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.draws.get() {
            return;
        }
        let mut menu = self.build_menu(window, cx);
        menu.prepaint_as_root(bounds.origin, window.viewport_size().into(), window, cx);
        self.menu = Some(menu);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(menu) = &mut self.menu {
            menu.paint(window, cx);
        }
    }
}

impl<E: ParentElement + Styled + IntoElement + 'static> Element for ContextMenu<E> {
    type RequestLayoutState = ContextMenuState;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let anchor = self.anchor;

        self.with_element_state(
            id.unwrap(),
            window,
            cx,
            |this, state: &mut ContextMenuState, window, cx| {
                let (position, open) = {
                    let shared_state = state.shared_state.borrow();
                    (shared_state.position, shared_state.open)
                };
                state
                    .shared_state
                    .borrow_mut()
                    .trigger_focus_handle
                    .get_or_insert_with(|| cx.focus_handle());
                let menu_view = state.shared_state.borrow().menu_view.clone();
                let draws_menu = Rc::new(Cell::new(false));
                let menu_element = menu_view
                    .filter(|menu| open && !menu.read(cx).is_empty())
                    .map(|menu_view| DeferredMenu {
                        draws: draws_menu.clone(),
                        menu_view,
                        position,
                        anchor,
                        menu: None,
                    });

                let mut element = this
                    .element
                    .take()
                    .expect("Element should exists.")
                    .children(menu_element)
                    .into_any_element();

                let layout_id = element.request_layout(window, cx);

                (
                    layout_id,
                    ContextMenuState {
                        element: Some(element),
                        draws_menu,
                        shared_state: state.shared_state.clone(),
                    },
                )
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(trigger_focus) = request_layout
            .shared_state
            .borrow()
            .trigger_focus_handle
            .as_ref()
        {
            window.set_focus_handle(trigger_focus, cx);
        }
        let position = request_layout.shared_state.borrow().position;
        request_layout.draws_menu.set(bounds.contains(&position));
        if let Some(element) = &mut request_layout.element {
            element.prepaint(window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(element) = &mut request_layout.element {
            element.paint(window, cx);
        }

        // Take the builder before setting up element state to avoid borrow issues
        let builder = self.menu.clone();
        let visible = window.content_mask().bounds;
        let keyboard_open = take_keyboard_request(&self.id, hitbox.bounds, visible, window, cx);

        self.with_element_state(
            id.unwrap(),
            window,
            cx,
            |_view, state: &mut ContextMenuState, window, cx| {
                let shared_state = state.shared_state.clone();
                if let Some(position) = keyboard_open {
                    open_menu(&shared_state, builder.clone(), position, window, cx);
                }
                // A window left with the button held never sees the release.
                if !window.is_window_active() {
                    shared_state.borrow_mut().armed_at = None;
                }

                let hitbox = hitbox.clone();
                window.on_mouse_event({
                    let shared_state = shared_state.clone();
                    let hitbox = hitbox.clone();
                    let builder = builder.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase.capture() {
                            // Any press drops an arm a lost release left
                            // behind; the pressed trigger arms itself again in
                            // the bubble phase.
                            shared_state.borrow_mut().armed_at = None;
                        } else if phase.bubble()
                            && event.button == MouseButton::Right
                            && hitbox.is_hovered(window)
                        {
                            if OPEN_ON_RELEASE {
                                shared_state.borrow_mut().armed_at = Some(event.position);
                            } else {
                                open_menu(
                                    &shared_state,
                                    builder.clone(),
                                    event.position,
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                });
                if OPEN_ON_RELEASE {
                    // Open on the right release over the trigger that was
                    // pressed, at the release position.
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        let armed_here = shared_state
                            .borrow()
                            .armed_at
                            .is_some_and(|at| hitbox.bounds.contains(&at));
                        if phase.bubble()
                            && event.button == MouseButton::Right
                            && armed_here
                            && hitbox.is_hovered(window)
                        {
                            shared_state.borrow_mut().armed_at = None;
                            open_menu(&shared_state, builder.clone(), event.position, window, cx);
                        }
                    });
                }
            },
        );
    }
}

/// Opens the menu at `position`: on Windows on the right release over the
/// trigger that was pressed (like Explorer and the app's other right-click
/// actions), on macOS and Linux on the right press, as their native menus do.
const OPEN_ON_RELEASE: bool = cfg!(target_os = "windows");

type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

fn open_menu(
    shared_state: &Rc<RefCell<ContextMenuSharedState>>,
    builder: Option<MenuBuilder>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    // Capture the focused element to restore focus to on dismiss.
    // If focus is still on the previous menu, keep its captured focus.
    let previous_focus_handle = window.focused(cx).and_then(|focused| {
        let shared_state = shared_state.borrow();
        match shared_state.menu_view.as_ref() {
            Some(menu) if menu.read(cx).focus_handle == focused => {
                menu.read(cx).previous_focus_handle.clone()
            }
            _ => Some(focused),
        }
    });

    {
        let mut shared_state = shared_state.borrow_mut();
        // Clear any existing menu view to allow immediate replacement
        // Set the new position and open the menu
        shared_state.menu_view = None;
        shared_state._subscription = None;
        shared_state.position = position;
        shared_state.open = true;
    }

    // Use defer to build the menu in the next frame, avoiding race conditions
    window.defer(cx, {
        let shared_state = shared_state.clone();
        move |window, cx| {
            let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                let Some(build) = &builder else {
                    return menu;
                };
                build(menu, window, cx)
            });
            let trigger_focus_handle = shared_state.borrow().trigger_focus_handle.clone();
            menu.update(cx, |menu, cx| {
                menu.set_trigger_focus(trigger_focus_handle, cx);
                menu.set_previous_focus(previous_focus_handle, cx);
            });

            // Set up the subscription for dismiss handling.
            // Hold a Weak here, not a strong clone: the closure
            // would otherwise close the cycle
            // `shared_state -> _subscription -> closure ->
            // shared_state`, so a menu left open when the window
            // closes leaks its PopupMenu entity.
            let _subscription = window.subscribe(&menu, cx, {
                let shared_state = Rc::downgrade(&shared_state);
                move |_, _: &DismissEvent, window, _cx| {
                    if let Some(shared_state) = shared_state.upgrade() {
                        shared_state.borrow_mut().open = false;
                        window.refresh();
                    }
                }
            });

            // Update the shared state with the built menu and subscription
            {
                let mut state = shared_state.borrow_mut();
                state.menu_view = Some(menu.clone());
                state._subscription = Some(_subscription);
                window.refresh();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::PopupMenuItem;
    use crate::theme::Theme;
    use gpui::{
        Context, FocusHandle, IntoElement, KeyBinding, Render, TestAppContext, VisualTestContext,
        actions, point, px,
    };
    use std::cell::Cell;

    actions!(context_menu_test, [RemoveTab, CopyText]);

    /// The regression shape: the action handler lives on the trigger's
    /// ancestor (like an action bar), which is NOT on the focus path while
    /// focus is in the content area.
    struct TestRoot {
        content_focus: FocusHandle,
        received: Rc<Cell<bool>>,
    }

    impl Render for TestRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let received = self.received.clone();
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(40.))
                        .track_focus(&self.content_focus),
                )
                .child(
                    div()
                        .id("action-bar")
                        .h(px(60.))
                        .on_action(move |_: &RemoveTab, _, _| received.set(true))
                        .child(
                            div()
                                .id("tab")
                                .size_full()
                                .context_menu(|menu, _, _| menu.menu("Close", Box::new(RemoveTab))),
                        ),
                )
        }
    }

    #[gpui::test]
    fn action_bubbles_from_trigger_and_focus_restores_on_dismiss(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::default());
            super::super::popup_menu::init(cx);
        });

        let received = Rc::new(Cell::new(false));
        let (root, cx) = cx.add_window_view({
            let received = received.clone();
            move |window, cx| {
                let content_focus = cx.focus_handle();
                content_focus.focus(window, cx);
                TestRoot {
                    content_focus,
                    received,
                }
            }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        // Right-click inside the tab to open the context menu.
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Right,
            position: point(px(50.), px(70.)),
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Right,
            position: point(px(50.), px(70.)),
            modifiers: Default::default(),
            click_count: 1,
        });
        // The menu entity is built in a deferred callback, then rendered
        // (which also focuses it) on the next draw.
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        // Select "Close" and confirm. Keyboard confirm and mouse click share
        // the same `confirm` path in `PopupMenu`.
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();

        // The action must reach the handler on the trigger's ancestor chain,
        // even though the action bar was never on the focus path.
        assert!(received.get());
        // And dismiss must restore focus to where it was before the menu
        // opened, keeping the dangling-focus fix (#2614).
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });
    }

    /// Rows with their own IDs, so the keyboard can name one.
    struct NamedRowsRoot {
        content_focus: FocusHandle,
        clicked: Rc<Cell<usize>>,
    }

    impl Render for NamedRowsRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(40.))
                        .track_focus(&self.content_focus),
                )
                .children((0..3usize).map(|row| {
                    let clicked = self.clicked.clone();
                    div()
                        .id(("row", row))
                        .w(px(100.))
                        .h(px(30.))
                        .context_menu(move |menu, _, _| {
                            let clicked = clicked.clone();
                            menu.item(
                                PopupMenuItem::new("Favorite")
                                    .on_click(move |_, _, _| clicked.set(clicked.get() + row)),
                            )
                        })
                }))
        }
    }

    #[gpui::test]
    fn keyboard_opens_the_named_trigger_and_escape_restores_focus(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let clicked = Rc::new(Cell::new(0));
        let (root, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |window, cx| {
                let content_focus = cx.focus_handle();
                content_focus.focus(window, cx);
                NamedRowsRoot {
                    content_focus,
                    clicked,
                }
            }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(cx);

        // Open the third row's menu without the pointer; confirm its item.
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 2usize))], window, cx)
        });
        draw(cx);
        draw(cx);
        cx.update(|window, cx| {
            assert_ne!(
                window.focused(cx).as_ref(),
                Some(&content_focus),
                "the menu takes focus"
            );
        });
        cx.simulate_keystrokes("down enter");
        draw(cx);
        assert_eq!(clicked.get(), 2, "the named row's menu opened, once");
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });

        // Escape closes it and focus returns to where it was.
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 0usize))], window, cx)
        });
        draw(cx);
        draw(cx);
        cx.simulate_keystrokes("escape");
        draw(cx);
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });
        assert_eq!(clicked.get(), 2);

        // A request no drawn trigger takes opens nothing.
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 9usize))], window, cx)
        });
        draw(cx);
        draw(cx);
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });
    }

    /// Rows in a 40px viewport: the second row shows its top 10px, the third
    /// none.
    struct ClippedRoot {
        content_focus: FocusHandle,
        clicked: Rc<Cell<usize>>,
    }

    impl Render for ClippedRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("content")
                        .h(px(10.))
                        .track_focus(&self.content_focus),
                )
                .child(
                    div()
                        .id("viewport")
                        .h(px(40.))
                        .overflow_hidden()
                        .children((0..3usize).map(|row| {
                            let clicked = self.clicked.clone();
                            div()
                                .id(("row", row))
                                .flex_none()
                                .w(px(100.))
                                .h(px(30.))
                                .context_menu(move |menu, _, _| {
                                    let clicked = clicked.clone();
                                    menu.item(
                                        PopupMenuItem::new("Favorite").on_click(move |_, _, _| {
                                            clicked.set(clicked.get() + row)
                                        }),
                                    )
                                })
                        })),
                )
        }
    }

    #[gpui::test]
    fn keyboard_skips_a_clipped_trigger_and_opens_in_the_visible_part(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let clicked = Rc::new(Cell::new(0));
        let (root, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |window, cx| {
                let content_focus = cx.focus_handle();
                content_focus.focus(window, cx);
                ClippedRoot {
                    content_focus,
                    clicked,
                }
            }
        });
        let content_focus = root.read_with(cx, |root, _| root.content_focus.clone());
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(cx);

        // The third row is clipped out of view: its menu does not open.
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 2usize))], window, cx)
        });
        draw(cx);
        draw(cx);
        cx.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&content_focus));
        });

        // The second shows 10px: its menu opens there, not 15px down its row.
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 1usize))], window, cx)
        });
        draw(cx);
        draw(cx);
        let item = point(px(24.) + px(30.), px(45.) + px(17.));
        cx.simulate_mouse_move(item, None, Default::default());
        cx.simulate_click(item, Default::default());
        draw(cx);
        assert_eq!(
            clicked.get(),
            1,
            "the second row's menu opened at its visible top"
        );
    }

    #[gpui::test]
    fn a_newer_request_outlives_the_cleanup_of_an_older_one(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let (_, cx) = cx.add_window_view(|_, _| RowsRoot {
            clicked: Rc::new(Cell::new(0)),
        });
        cx.update(|window, cx| {
            open_context_menu_from_keyboard([ElementId::from(("row", 0usize))], window, cx);
            open_context_menu_from_keyboard([ElementId::from(("row", 1usize))], window, cx);
            let newest = cx.global::<KeyboardMenuRequest>().generation;
            drop_keyboard_request(newest - 1, cx);
            assert!(
                cx.global::<KeyboardMenuRequest>().pending.is_some(),
                "the first request's cleanup leaves the second"
            );
            drop_keyboard_request(newest, cx);
            assert!(cx.global::<KeyboardMenuRequest>().pending.is_none());
        });
    }

    const CONTEXT: &str = "context_menu_test";

    /// The story shape: nothing is focused, the key binding lives in the key
    /// context of the trigger's ancestor, and other content outside that
    /// context paints after the trigger.
    struct UnfocusedRoot {
        frames: Rc<Cell<usize>>,
    }

    impl Render for UnfocusedRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.frames.set(self.frames.get() + 1);
            div()
                .size_full()
                .child(
                    div()
                        .key_context(CONTEXT)
                        .on_action(|_: &CopyText, _, _| {})
                        .child(
                            div()
                                .id("tab")
                                .w(px(100.))
                                .h(px(30.))
                                .context_menu(|menu, _, _| menu.menu("Copy", Box::new(CopyText))),
                        ),
                )
                .child(div().child("Status"))
        }
    }

    /// The issue shape (#3134): rows rendered from one call site without an
    /// `ElementId` share the context menu's element state.
    struct RowsRoot {
        clicked: Rc<Cell<usize>>,
    }

    impl Render for RowsRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children((0..3).map(|_| {
                let clicked = self.clicked.clone();
                div()
                    .w(px(100.))
                    .h(px(30.))
                    .context_menu(move |menu, _, _| {
                        let clicked = clicked.clone();
                        menu.item(
                            PopupMenuItem::new("Favorite")
                                .on_click(move |_, _, _| clicked.set(clicked.get() + 1)),
                        )
                    })
            }))
        }
    }

    #[gpui::test]
    fn item_click_fires_once_from_rows_without_an_id(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let clicked = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |_, _| RowsRoot { clicked }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Right-click the second row; the menu opens where it was clicked.
        let press = point(px(10.), px(40.));
        cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Click the first item, which sits inside the menu's content padding.
        let item = point(press.x + px(30.), press.y + px(17.));
        cx.simulate_mouse_move(item, None, Default::default());
        cx.simulate_click(item, Default::default());
        cx.run_until_parked();

        assert_eq!(
            clicked.get(),
            1,
            "the item's on_click must fire exactly once"
        );
    }

    /// Opening a context menu and closing the window without dismissing the
    /// menu must release the `PopupMenu` entity (#3223): the dismiss
    /// subscription used to capture a strong `Rc` clone of `shared_state`,
    /// and the app-global listener registry kept that clone alive even after
    /// the window (and its element state) was gone, so the menu entity
    /// survived the window. The subscription now holds a `Weak` instead.
    #[gpui::test]
    fn open_without_dismiss_releases_the_menu_entity(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let before = cx.update(|cx| cx.leak_detector_snapshot());

        {
            let (_, cx) = cx.add_window_view(|_, _| RowsRoot {
                clicked: Rc::new(Cell::new(0)),
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });

            // Right-click the first row; the menu opens and is left open.
            let press = point(px(10.), px(10.));
            cx.simulate_mouse_down(press, MouseButton::Right, Default::default());
            cx.simulate_mouse_up(press, MouseButton::Right, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });

            // Close the window without dismissing the menu.
            cx.update(|window, _| window.remove_window());
            cx.run_until_parked();
        }

        // The app itself is still alive here, so the global listener registry
        // (which held the subscription's strong `Rc` clone) is too: any entity
        // leaked by the old cycle is still reachable and detected.
        cx.update(|cx| cx.assert_no_new_leaks(&before));
    }

    /// On Windows the menu opens on the right release over the pressed
    /// trigger only: a press alone, or a press on one row and a release on
    /// another (rows from one call site share the open state), opens nothing.
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn opens_on_release_over_the_pressed_trigger_only(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx));
        let clicked = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let clicked = clicked.clone();
            move |_, _| RowsRoot { clicked }
        });
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(cx);

        let (row_a, row_b) = (point(px(10.), px(10.)), point(px(10.), px(40.)));
        cx.simulate_mouse_down(row_a, MouseButton::Right, Default::default());
        draw(cx);
        // Nothing is focused before a menu opens; an open menu takes focus.
        assert!(
            cx.update(|window, cx| window.focused(cx).is_none()),
            "a press alone opens nothing"
        );

        cx.simulate_mouse_up(row_b, MouseButton::Right, Default::default());
        draw(cx);
        assert!(
            cx.update(|window, cx| window.focused(cx).is_none()),
            "a release on another row opens nothing"
        );

        cx.simulate_mouse_down(row_b, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(row_b, MouseButton::Right, Default::default());
        draw(cx);
        assert!(
            cx.update(|window, cx| window.focused(cx).is_some()),
            "press and release on one row open its menu"
        );
    }

    #[gpui::test]
    fn shortcut_hint_is_painted_on_the_frame_the_menu_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-c", CopyText, Some(CONTEXT))]);
        });
        let frames = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let frames = frames.clone();
            move |_, _| UnfocusedRoot { frames }
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.focused(cx).is_none());
        });
        let at = point(px(10.), px(10.));
        // The event that opens the menu (Windows: the release, else the
        // press) builds it in a deferred callback and draws it on the frame
        // that follows.
        if OPEN_ON_RELEASE {
            cx.simulate_mouse_down(at, MouseButton::Right, Default::default());
        }
        let frames_before_open = frames.get();
        if OPEN_ON_RELEASE {
            cx.simulate_mouse_up(at, MouseButton::Right, Default::default());
        } else {
            cx.simulate_mouse_down(at, MouseButton::Right, Default::default());
        }

        assert_eq!(
            frames.get(),
            frames_before_open + 1,
            "the opening event must be followed by exactly one frame for this to test the first one"
        );
        assert!(
            cx.debug_bounds("kbd:ctrl-c").is_some(),
            "the shortcut hint must be painted on the same frame as its item"
        );
    }
}
