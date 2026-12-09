use crate::input::InputState;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    Empty, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement,
    Interactivity, IntoElement, KeyBinding, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, Render, RenderOnce, Rgba, Role, SharedString, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Toggled, Window, div, hsla, prelude::FluentBuilder as _,
};
use smallvec::SmallVec;

use crate::{
    RoleOverride, StyledExt as _,
    actions::{Cancel, Confirm},
    element_ext::ElementExt as _,
    input::InputEvent,
};

const CONTEXT: &str = "ColorPicker";

/// The hex values this picker's text field accepts while being typed. The
/// picker is opaque, so there is no alpha pair.
const HEX_PATTERN: &str = r"^#[0-9a-fA-F]{0,6}$";
/// Typed digits that form a whole colour, applied while typing.
const FULL_HEX_DIGITS: usize = 6;

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
    ]);
}

/// Parses `#rgb` and `#rrggbb`, with or without the `#`. The picker is
/// opaque, so the alpha forms `#rgba` and `#rrggbbaa` are refused.
fn parse_hex(value: &str) -> Option<Hsla> {
    let value = value.strip_prefix('#').unwrap_or(value);
    // `from_str_radix` accepts a leading sign, so reject anything that is not
    // purely hexadecimal before slicing components out of it.
    if !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }

    let width = match value.len() {
        3 => 1,
        6 => 2,
        _ => return None,
    };

    let component = |index: usize| {
        let start = index * width;
        let raw = u8::from_str_radix(&value[start..start + width], 16).ok()?;
        // A single digit repeats itself rather than scaling, so `#fff` is white.
        let raw = if width == 1 { raw * 0x11 } else { raw };
        Some(raw as f32 / 255.0)
    };

    Some(
        Rgba {
            r: component(0)?,
            g: component(1)?,
            b: component(2)?,
            a: 1.0,
        }
        .into(),
    )
}

/// `color` with full alpha: the picker has no transparency.
fn opaque(color: Hsla) -> Hsla {
    Hsla { a: 1., ..color }
}

/// Formats a color as `#RRGGBB`, rounding each channel; the picker is opaque,
/// so alpha is left out.
fn hex_string(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    format!(
        "#{:02X}{:02X}{:02X}",
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b)
    )
}

/// Events emitted by a [`ColorPickerState`].
#[derive(Clone)]
pub enum ColorPickerEvent {
    /// The committed color changed.
    Change(Option<Hsla>),
    /// The user picked another panel with [`ColorPickerState::select_tab`].
    TabChange(usize),
}

/// A color as hue, saturation and value, each in `0..=1`: the axes of the
/// saturation/value square and the hue strip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    /// The HSV form of `color`. Hue and saturation are not defined for every
    /// color (greys have no hue, black has no saturation), so those come from
    /// `previous`, which keeps the marker where the user left it.
    pub fn from_hsla(color: Hsla, previous: Hsv) -> Hsv {
        let (l, s) = (color.l.clamp(0., 1.), color.s.clamp(0., 1.));
        let v = l + s * l.min(1. - l);
        let saturation = if v <= f32::EPSILON {
            previous.s
        } else {
            2. * (1. - l / v)
        };
        let hue = if saturation <= f32::EPSILON || v <= f32::EPSILON {
            previous.h
        } else {
            color.h.rem_euclid(1.)
        };
        Hsv {
            h: hue,
            s: saturation.clamp(0., 1.),
            v: v.clamp(0., 1.),
        }
    }

    /// The opaque color at this point.
    pub fn to_hsla(self) -> Hsla {
        let (s, v) = (self.s.clamp(0., 1.), self.v.clamp(0., 1.));
        let l = v * (1. - s / 2.);
        let saturation = if l <= f32::EPSILON || l >= 1. - f32::EPSILON {
            0.
        } else {
            (v - l) / l.min(1. - l)
        };
        hsla(self.h.clamp(0., 1.), saturation.clamp(0., 1.), l, 1.)
    }
}

/// The two pointer areas of a picker: the saturation/value square and the
/// hue strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorArea {
    /// Saturation grows to the right, value grows upwards.
    SaturationValue,
    /// Hue grows to the right.
    Hue,
}

/// State and interaction model for a color picker.
///
/// This owns the committed color, the transient preview shown while the user
/// hovers or edits, the controlled open state, the active panel, and the hex
/// field and pointer areas that stay in sync with all of them. The
/// application owns the palette, popup, layout, and every visual decision.
pub struct ColorPickerState {
    focus_handle: FocusHandle,
    value: Option<Hsla>,
    preview: Option<Hsla>,
    open: bool,
    active_tab: usize,
    hex_input: Entity<InputState>,
    /// The committed color as hue, saturation and value, kept apart from
    /// `value` so a grey or black does not lose the hue the user picked.
    hsv: Hsv,
    /// Where the pointer areas were painted, to map a pointer to a color.
    area_bounds: [Bounds<Pixels>; 2],
    /// A builder-supplied value cannot reach the hex field without a
    /// `Window`, so the first render flushes it through
    /// [`Self::sync_pending_value`].
    needs_hex_sync: bool,
    suppress_input_change: bool,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerState {
    /// Creates an empty, closed picker.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hex_input = cx
            .new(|cx| InputState::new(window, cx).pattern(regex::Regex::new(HEX_PATTERN).unwrap()));

        let subscriptions = vec![cx.subscribe_in(
            &hex_input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if this.suppress_input_change {
                        this.suppress_input_change = false;
                        return;
                    }
                    let value = input.read(cx).value();
                    this.type_hex(value.as_str(), window, cx);
                }
                InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value();
                    this.commit_hex(value.as_str(), window, cx);
                }
                _ => {}
            },
        )];

        Self {
            focus_handle: cx.focus_handle(),
            value: None,
            preview: None,
            open: false,
            active_tab: 0,
            hex_input,
            hsv: Hsv::default(),
            area_bounds: [Bounds::default(); 2],
            needs_hex_sync: false,
            suppress_input_change: false,
            _subscriptions: subscriptions,
        }
    }

    /// Seeds the hue and saturation a grey or black keeps, as remembered from
    /// an earlier picker for the same color. Call before
    /// [`Self::default_value`]; a color with its own hue ignores it.
    pub fn previous_hsv(mut self, hsv: Hsv) -> Self {
        self.hsv = hsv;
        self
    }

    /// Sets the initial committed and previewed color.
    pub fn default_value(mut self, value: impl Into<Hsla>) -> Self {
        let value = value.into();
        self.value = Some(value);
        self.preview = Some(value);
        self.hsv = Hsv::from_hsla(value, self.hsv);
        self.needs_hex_sync = true;
        self
    }

    /// Returns the committed color.
    pub fn value(&self) -> Option<Hsla> {
        self.value
    }

    /// Returns the color currently being previewed.
    pub fn preview(&self) -> Option<Hsla> {
        self.preview
    }

    /// Returns the previewed color, falling back to the committed color.
    pub fn displayed_color(&self) -> Option<Hsla> {
        self.preview.or(self.value)
    }

    /// The hex text field. Render it with an application-owned input element.
    pub fn hex_input(&self) -> &Entity<InputState> {
        &self.hex_input
    }

    /// The committed color as hue, saturation and value.
    pub fn hsv(&self) -> Hsv {
        self.hsv
    }

    /// Records where a pointer area was painted; [`ColorAreaTarget`] calls
    /// this on every prepaint.
    pub fn set_area_bounds(&mut self, area: ColorArea, bounds: Bounds<Pixels>) {
        self.area_bounds[area as usize] = bounds;
    }

    /// Commits the color under `position` in `area`, keeping the picker open
    /// as a drag goes on. Positions outside the area clamp to its edge, so a
    /// drag may leave it.
    pub fn pick_at(
        &mut self,
        area: ColorArea,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.area_bounds[area as usize];
        let fraction = |offset: Pixels, length: Pixels| {
            if length <= Pixels::ZERO {
                0.
            } else {
                (offset / length).clamp(0., 1.)
            }
        };
        let x = fraction(position.x - bounds.left(), bounds.size.width);
        let y = fraction(position.y - bounds.top(), bounds.size.height);
        let hsv = match area {
            ColorArea::SaturationValue => Hsv {
                s: x,
                v: 1. - y,
                ..self.hsv
            },
            ColorArea::Hue => Hsv { h: x, ..self.hsv },
        };
        self.pick_hsv(hsv, window, cx);
    }

    /// Commits a color given as hue, saturation and value without closing.
    pub fn pick_hsv(&mut self, hsv: Hsv, window: &mut Window, cx: &mut Context<Self>) {
        if hsv == self.hsv && self.value.is_some() {
            return;
        }
        self.hsv = hsv;
        let color = hsv.to_hsla();
        self.needs_hex_sync = false;
        self.value = Some(color);
        self.preview = Some(color);
        self.write_hex_input(Some(color), window, cx);
        cx.emit(ColorPickerEvent::Change(Some(color)));
        cx.notify();
    }

    /// Replaces the committed color without emitting a change.
    pub fn set_value(
        &mut self,
        value: impl Into<Hsla>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_value(Some(value.into()), false, window, cx);
    }

    /// Clears the committed color without emitting a change.
    pub fn clear_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_value(None, false, window, cx);
    }

    /// Applies a value supplied to [`Self::default_value`] to the hex field.
    /// Call this from render; it is a no-op once nothing is pending.
    pub fn sync_pending_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.needs_hex_sync {
            self.update_value(self.value, false, window, cx);
        }
    }

    /// Follows the hex field as it is typed: a whole `#rrggbb` applies at
    /// once without closing; anything shorter only previews until Enter.
    /// Only an applied color moves the gradient markers, so a dropped preview
    /// leaves them where the committed color is.
    fn type_hex(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.preview_hex(text, window, cx) {
            return;
        }
        let Some(color) = self.preview else {
            return;
        };
        let digits = text.trim_start_matches('#').len();
        if digits == FULL_HEX_DIGITS && self.value != Some(color) {
            // Not through `update_value`: rewriting the field would move the
            // caret under the user's fingers.
            self.value = Some(color);
            self.hsv = Hsv::from_hsla(color, self.hsv);
            cx.emit(ColorPickerEvent::Change(Some(color)));
        }
    }

    /// Updates the transient preview color and the hex field that shows it.
    pub fn preview_color(&mut self, value: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = Some(value);
        self.write_hex_input(Some(value), window, cx);
        cx.notify();
    }

    /// Drops the transient preview, restoring the committed color.
    pub fn clear_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview == self.value {
            return;
        }
        self.preview = self.value;
        self.write_hex_input(self.value, window, cx);
        cx.notify();
    }

    /// Parses a hex color into the transient preview.
    ///
    /// Invalid or incomplete input leaves the current preview unchanged. This
    /// does not write the hex field, so it is safe to call while typing in it.
    pub fn preview_hex(&mut self, value: &str, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(value) = parse_hex(value).map(opaque) else {
            return false;
        };
        self.preview = Some(value);
        cx.notify();
        true
    }

    /// Parses and commits a hex color, closing the picker on success.
    pub fn commit_hex(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Hsla> {
        let value = parse_hex(value).map(opaque)?;
        self.select_color(value, window, cx);
        Some(value)
    }

    /// Commits a color and closes the picker, as a palette selection does.
    pub fn select_color(&mut self, value: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.update_value(Some(value), true, window, cx);
    }

    /// Commits a color without changing the open state.
    pub fn update_color(&mut self, value: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        self.update_value(Some(value), true, window, cx);
    }

    /// Sets whether the picker popup is open.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        cx.notify();
    }

    /// Toggles the picker popup.
    pub fn toggle_open(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    /// Returns whether the picker popup is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Selects the application-defined picker panel without an event, as an
    /// application restoring a remembered panel does.
    pub fn set_active_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        cx.notify();
    }

    /// Selects a panel for the user and reports it with
    /// [`ColorPickerEvent::TabChange`], so the application can remember it.
    pub fn select_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.set_active_tab(tab, cx);
        cx.emit(ColorPickerEvent::TabChange(tab));
    }

    /// Returns the selected application-defined picker panel.
    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    fn update_value(
        &mut self,
        value: Option<Hsla>,
        emit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.needs_hex_sync = false;
        self.value = value;
        self.preview = value;
        self.write_hex_input(value, window, cx);
        if let Some(value) = value {
            self.hsv = Hsv::from_hsla(value, self.hsv);
        }
        if emit {
            cx.emit(ColorPickerEvent::Change(value));
        }
        cx.notify();
    }

    /// Writes the hex field, suppressing the change it would otherwise feed
    /// back through `Hsla` → hex → `Hsla` and lose precision to.
    fn write_hex_input(&mut self, value: Option<Hsla>, window: &mut Window, cx: &mut App) {
        self.suppress_input_change = true;
        let text = value.map(hex_string).unwrap_or_default();
        self.hex_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }
}

impl EventEmitter<ColorPickerEvent> for ColorPickerState {}

impl Focusable for ColorPickerState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ColorPickerState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.hex_input.clone()
    }
}

type OpenChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// An unstyled controlled color-picker root.
///
/// Applications own the trigger, palette, popup, and every visual decision.
/// This root owns focus, accessibility semantics, and the keyboard behavior
/// that opens and dismisses the picker.
#[derive(IntoElement)]
pub struct ColorPicker {
    base: Stateful<Div>,
    open: bool,
    disabled: bool,
    focus_handle: Option<FocusHandle>,
    accessibility_label: Option<SharedString>,
    style: StyleRefinement,
    children: SmallVec<[AnyElement; 2]>,
    on_open_change: Option<OpenChangeHandler>,
    key_context: &'static str,
    role: RoleOverride,
}

impl ColorPicker {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div().id(id),
            open: false,
            disabled: false,
            focus_handle: None,
            accessibility_label: None,
            style: StyleRefinement::default(),
            children: SmallVec::new(),
            on_open_change: None,
            key_context: CONTEXT,
            role: RoleOverride::Implicit,
        }
    }

    /// Sets the application-controlled open state.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Prevents keyboard interaction and removes the trigger from tab traversal.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Supplies the focus handle for the picker trigger.
    pub fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle.clone());
        self
    }

    /// Sets the accessible name exposed by the controlled root.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Overrides the accessibility role. The default is [`Role::Button`].
    pub fn role(mut self, role: impl Into<RoleOverride>) -> Self {
        self.role = role.into();
        self
    }

    /// Handles requests to update the controlled open state.
    ///
    /// Confirm toggles the picker and Cancel dismisses an open one.
    pub fn on_open_change(
        mut self,
        handler: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    #[doc(hidden)]
    pub fn key_context(mut self, key_context: &'static str) -> Self {
        self.key_context = key_context;
        self
    }
}

impl Styled for ColorPicker {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ColorPicker {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for ColorPicker {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for ColorPicker {}

impl RenderOnce for ColorPicker {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let open = self.open;
        let disabled = self.disabled;
        let handler = self.on_open_change;

        self.base
            .when_some(self.role.resolve(|| Role::Button), |this, role| {
                this.role(role)
            })
            .aria_expanded(open)
            .when_some(self.accessibility_label, |this, label| {
                this.aria_label(label)
            })
            .key_context(self.key_context)
            .when_some(
                self.focus_handle.filter(|_| !disabled),
                |this, focus_handle| this.track_focus(&focus_handle.tab_stop(true)),
            )
            .on_action({
                let handler = handler.clone();
                move |_: &Confirm, window, cx| {
                    if disabled {
                        cx.propagate();
                        return;
                    }
                    if let Some(handler) = handler.as_ref() {
                        handler(!open, window, cx);
                    }
                }
            })
            .on_action(move |_: &Cancel, window, cx| {
                if !open {
                    cx.propagate();
                    return;
                }
                cx.stop_propagation();
                if let Some(handler) = handler.as_ref() {
                    handler(false, window, cx);
                }
            })
            .children(self.children)
            .refine_style(&self.style)
    }
}

/// The drag payload of a pointer area; it draws nothing.
#[derive(Clone)]
struct DragColorArea(EntityId, ColorArea);

impl Render for DragColorArea {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// An unstyled pointer area of a picker: a press anywhere in it picks the
/// color under the pointer and a drag keeps picking, also outside it.
///
/// The application paints the gradient and the marker as children.
#[derive(IntoElement)]
pub struct ColorAreaTarget {
    state: Entity<ColorPickerState>,
    area: ColorArea,
    base: Stateful<Div>,
    children: SmallVec<[AnyElement; 2]>,
}

impl ColorAreaTarget {
    pub fn new(state: &Entity<ColorPickerState>, area: ColorArea) -> Self {
        let id = match area {
            ColorArea::SaturationValue => "color-area-saturation-value",
            ColorArea::Hue => "color-area-hue",
        };
        Self {
            state: state.clone(),
            area,
            base: div().id(id),
            children: SmallVec::new(),
        }
    }
}

impl Styled for ColorAreaTarget {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for ColorAreaTarget {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ColorAreaTarget {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let area = self.area;
        let entity_id = self.state.entity_id();
        let bounds_state = self.state.clone();
        self.base
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(
                    &self.state,
                    move |state, event: &MouseDownEvent, window, cx| {
                        state.pick_at(area, event.position, window, cx);
                    },
                ),
            )
            .on_drag(DragColorArea(entity_id, area), |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
            .on_drag_move(window.listener_for(
                &self.state,
                move |state, event: &DragMoveEvent<DragColorArea>, window, cx| {
                    let DragColorArea(id, dragged) = event.drag(cx);
                    if *id == entity_id && *dragged == area {
                        state.pick_at(area, event.event.position, window, cx);
                    }
                },
            ))
            .children(self.children)
            .on_prepaint(move |bounds, _, cx| {
                bounds_state.update(cx, |state, _| state.set_area_bounds(area, bounds))
            })
    }
}

type SwatchClickHandler = Rc<dyn Fn(Hsla, &ClickEvent, &mut Window, &mut App)>;
type SwatchHoverHandler = Rc<dyn Fn(Hsla, bool, &mut Window, &mut App)>;

/// An unstyled selectable color in a picker's palette.
///
/// The application paints the color; this part carries the radio semantics,
/// the accessible hex name, and the hover and activation callbacks a picker
/// uses to preview and commit a color.
#[derive(IntoElement)]
pub struct ColorSwatch {
    id: ElementId,
    base: Stateful<Div>,
    color: Hsla,
    selected: bool,
    disabled: bool,
    style: StyleRefinement,
    children: SmallVec<[AnyElement; 1]>,
    accessibility_label: Option<SharedString>,
    on_click: Option<SwatchClickHandler>,
    on_hover: Option<SwatchHoverHandler>,
    tab_index: isize,
    tab_stop: bool,
    role: RoleOverride,
}

impl ColorSwatch {
    pub fn new(id: impl Into<ElementId>, color: Hsla) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            color,
            selected: false,
            disabled: false,
            style: StyleRefinement::default(),
            children: SmallVec::new(),
            accessibility_label: None,
            on_click: None,
            on_hover: None,
            tab_index: 0,
            tab_stop: true,
            role: RoleOverride::Implicit,
        }
    }

    /// The color this swatch represents.
    pub fn color(&self) -> Hsla {
        self.color
    }

    /// Marks this swatch as the picker's current color.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Sets whether pointer and keyboard activation are ignored.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Overrides the accessible name. The default is the color's hex value.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Overrides the accessibility role. The default is [`Role::RadioButton`].
    pub fn role(mut self, role: impl Into<RoleOverride>) -> Self {
        self.role = role.into();
        self
    }

    /// Handles activation with the swatch's color.
    pub fn on_click(
        mut self,
        handler: impl Fn(Hsla, &ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Handles hover enter and exit with the swatch's color.
    pub fn on_hover(
        mut self,
        handler: impl Fn(Hsla, bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_hover = Some(Rc::new(handler));
        self
    }

    /// Sets the focus traversal index. The default is `0`.
    pub fn tab_index(mut self, tab_index: isize) -> Self {
        self.tab_index = tab_index;
        self
    }

    /// Sets whether this swatch participates in keyboard focus traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }
}

impl Styled for ColorSwatch {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ColorSwatch {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for ColorSwatch {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for ColorSwatch {}

impl RenderOnce for ColorSwatch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color;
        let disabled = self.disabled;
        let selected = self.selected;
        let label = self
            .accessibility_label
            .unwrap_or_else(|| hex_string(color).into());
        let focus_handle = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();

        self.base
            .when_some(self.role.resolve(|| Role::RadioButton), |this, role| {
                this.role(role)
            })
            .aria_label(label)
            // A palette color is both "toggled" and "selected"; assistive
            // technology reads one or the other, so state both.
            .aria_toggled(if selected {
                Toggled::True
            } else {
                Toggled::False
            })
            .aria_selected(selected)
            .when(!disabled, |this| {
                this.track_focus(
                    &focus_handle
                        .tab_index(self.tab_index)
                        .tab_stop(self.tab_stop),
                )
            })
            .when_some(
                (!disabled).then_some(self.on_hover).flatten(),
                |this, on_hover| {
                    this.on_hover(move |entered, window, cx| on_hover(color, *entered, window, cx))
                },
            )
            .when_some(
                (!disabled).then_some(self.on_click).flatten(),
                |this, on_click| {
                    this.on_click(move |event, window, cx| on_click(color, event, window, cx))
                },
            )
            .children(self.children)
            .refine_style(&self.style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, TestAppContext, hsla, px};
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn parses_every_supported_hex_width() {
        let white = parse_hex("#fff").unwrap();
        assert_eq!(hex_string(white), "#FFFFFF");
        assert_eq!(parse_hex("ffffff"), Some(white));
    }

    #[test]
    fn rejects_malformed_and_alpha_hex() {
        for value in [
            "#nope",
            "#12",
            "#1234567",
            "",
            "#+f0000",
            "#-fffff",
            "#f008",
            "#ff000080",
        ] {
            assert_eq!(parse_hex(value), None, "{value} should not parse");
        }
    }

    #[test]
    fn hsv_round_trips_and_keeps_the_hue_of_greys() {
        for color in [
            hsla(0., 1., 0.5, 1.),
            hsla(0.6, 0.4, 0.3, 1.),
            hsla(0.33, 0.9, 0.8, 1.),
        ] {
            let (back, color) = (
                Rgba::from(Hsv::from_hsla(color, Hsv::default()).to_hsla()),
                Rgba::from(color),
            );
            for (back, color) in [(back.r, color.r), (back.g, color.g), (back.b, color.b)] {
                assert!((back - color).abs() < 1e-4, "{back} vs {color}");
            }
        }
        let picked = Hsv {
            h: 0.6,
            s: 0.8,
            v: 0.7,
        };
        let black = Hsv::from_hsla(hsla(0., 0., 0., 1.), picked);
        assert_eq!((black.h, black.s, black.v), (0.6, 0.8, 0.));
        let grey = Hsv::from_hsla(hsla(0., 0., 0.5, 1.), picked);
        assert_eq!((grey.h, grey.s), (0.6, 0.));
        assert_eq!(
            hex_string(
                Hsv {
                    s: 0.,
                    v: 1.,
                    h: 0.3
                }
                .to_hsla()
            ),
            "#FFFFFF"
        );
    }

    #[test]
    fn formats_opaque_hex_and_rounds() {
        assert_eq!(hex_string(hsla(0., 1., 0.5, 1.)), "#FF0000");
        assert_eq!(hex_string(hsla(0., 1., 0.5, 0.5)), "#FF0000");
        // Channels pass through HSL and back as floats; rounding keeps every
        // value a typed hex gave.
        for hex in ["#808080", "#123456", "#CE6A3B", "#0F0F10"] {
            assert_eq!(hex_string(parse_hex(hex).unwrap()), hex);
        }
    }

    fn state(cx: &mut TestAppContext) -> (Entity<ColorPickerState>, &mut gpui::VisualTestContext) {
        let (state, cx) = cx.add_window_view(ColorPickerState::new);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (state, cx)
    }

    #[gpui::test]
    fn default_value_reaches_the_hex_field_and_the_marker(cx: &mut TestAppContext) {
        let (state, cx) = cx.add_window_view(|window, cx| {
            ColorPickerState::new(window, cx).default_value(hsla(0., 1., 0.5, 1.))
        });
        cx.update(|window, cx| {
            state.update(cx, |state, cx| state.sync_pending_value(window, cx));
        });

        state.read_with(cx, |state, cx| {
            assert_eq!(state.hex_input().read(cx).value().as_str(), "#FF0000");
            assert_eq!(state.hsv().v, 1.);
            assert_eq!(state.hsv().s, 1.);
        });
    }

    #[gpui::test]
    fn preview_does_not_change_the_committed_value(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        let committed = hsla(0.1, 0.2, 0.3, 1.);
        let previewed = hsla(0.6, 0.7, 0.8, 1.);

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_value(committed, window, cx);
                state.preview_color(previewed, window, cx);
            });
        });

        state.read_with(cx, |state, _| {
            assert_eq!(state.value(), Some(committed));
            assert_eq!(state.displayed_color(), Some(previewed));
        });

        cx.update(|window, cx| {
            state.update(cx, |state, cx| state.clear_preview(window, cx));
        });
        state.read_with(cx, |state, _| {
            assert_eq!(state.displayed_color(), Some(committed));
        });
    }

    #[gpui::test]
    fn invalid_hex_leaves_preview_and_value_alone(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        let color = hsla(0.1, 0.2, 0.3, 1.);

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_value(color, window, cx);
                assert!(!state.preview_hex("#nope", window, cx));
                assert_eq!(state.commit_hex("#12", window, cx), None);
            });
        });

        state.read_with(cx, |state, _| {
            assert_eq!(state.preview(), Some(color));
            assert_eq!(state.value(), Some(color));
        });
    }

    #[gpui::test]
    fn palette_selection_closes_but_a_drag_update_stays_open(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|_, cx| {
            let changes = changes.clone();
            cx.subscribe(&state, move |_, event: &ColorPickerEvent, _| {
                if let ColorPickerEvent::Change(color) = event {
                    changes.borrow_mut().push(*color);
                }
            })
        });

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_open(true, cx);
                state.update_color(hsla(0.2, 0.3, 0.4, 1.), window, cx);
            });
        });
        assert!(state.read_with(cx, |state, _| state.is_open()));

        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.select_color(hsla(0.5, 0.6, 0.7, 1.), window, cx);
            });
        });
        assert!(!state.read_with(cx, |state, _| state.is_open()));
        assert_eq!(changes.borrow().len(), 2);
    }

    #[gpui::test]
    fn picking_in_an_area_maps_the_pointer_and_clamps(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                let bounds =
                    Bounds::new(gpui::point(px(10.), px(20.)), gpui::size(px(100.), px(50.)));
                state.set_area_bounds(ColorArea::SaturationValue, bounds);
                state.set_area_bounds(ColorArea::Hue, bounds);
                state.pick_at(ColorArea::Hue, gpui::point(px(60.), px(0.)), window, cx);
                state.pick_at(
                    ColorArea::SaturationValue,
                    gpui::point(px(500.), px(-40.)),
                    window,
                    cx,
                );
            });
        });
        state.read_with(cx, |state, _| {
            assert_eq!(
                state.hsv(),
                Hsv {
                    h: 0.5,
                    s: 1.,
                    v: 1.
                }
            );
            assert_eq!(state.value().map(hex_string).as_deref(), Some("#00FFFF"));
        });
    }

    #[gpui::test]
    fn a_typed_full_hex_applies_without_closing(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_open(true, cx);
                state.type_hex("#12", window, cx);
                assert_eq!(state.value(), None);
                state.type_hex("#123456", window, cx);
            });
        });
        state.read_with(cx, |state, _| {
            assert_eq!(state.value().map(hex_string).as_deref(), Some("#123456"));
            assert!(state.is_open());
        });
    }

    #[gpui::test]
    fn a_dropped_hex_preview_leaves_the_markers_alone(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_value(hsla(0.6, 0.5, 0.4, 1.), window, cx);
                let committed = state.hsv();
                state.type_hex("#f00", window, cx);
                assert_eq!(state.hsv(), committed);
                state.clear_preview(window, cx);
                assert_eq!(state.hsv(), committed);
                assert_eq!(state.displayed_color(), state.value());
            });
        });
    }

    #[gpui::test]
    fn a_remembered_hue_survives_for_a_grey(cx: &mut TestAppContext) {
        let (state, cx) = cx.add_window_view(|window, cx| {
            ColorPickerState::new(window, cx)
                .previous_hsv(Hsv {
                    h: 0.6,
                    s: 0.8,
                    v: 0.7,
                })
                .default_value(hsla(0., 0., 0.5, 1.))
        });
        state.read_with(cx, |state, _| {
            assert_eq!((state.hsv().h, state.hsv().s), (0.6, 0.));
        });
    }

    #[gpui::test]
    fn only_a_user_tab_change_is_reported(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);
        let tabs = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|_, cx| {
            let tabs = tabs.clone();
            cx.subscribe(&state, move |_, event: &ColorPickerEvent, _| {
                if let ColorPickerEvent::TabChange(tab) = event {
                    tabs.borrow_mut().push(*tab);
                }
            })
        });
        cx.update(|_, cx| {
            state.update(cx, |state, cx| {
                state.set_active_tab(1, cx);
                state.select_tab(0, cx);
                state.select_tab(0, cx);
            });
        });
        assert_eq!(&*tabs.borrow(), &[0]);
    }

    #[gpui::test]
    fn committing_hex_updates_the_value_and_closes(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);

        let committed = cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_open(true, cx);
                state.commit_hex("#ff0000", window, cx)
            })
        });

        state.read_with(cx, |state, _| {
            assert_eq!(state.value(), committed);
            assert_eq!(state.preview(), committed);
            assert!(!state.is_open());
        });
    }

    #[gpui::test]
    fn open_and_active_panel_are_controlled(cx: &mut TestAppContext) {
        let (state, cx) = state(cx);

        cx.update(|_, cx| {
            state.update(cx, |state, cx| {
                state.toggle_open(cx);
                state.set_active_tab(1, cx);
            });
        });

        state.read_with(cx, |state, _| {
            assert!(state.is_open());
            assert_eq!(state.active_tab(), 1);
        });
    }

    struct PickerHarness {
        open: bool,
        focus_handle: FocusHandle,
        changes: Rc<RefCell<Vec<bool>>>,
    }

    impl Render for PickerHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let entity = cx.entity();
            let changes = self.changes.clone();
            ColorPicker::new("picker")
                .open(self.open)
                .track_focus(&self.focus_handle)
                .size(px(20.))
                .on_open_change(move |open, _, cx| {
                    changes.borrow_mut().push(open);
                    entity.update(cx, |this, cx| {
                        this.open = open;
                        cx.notify();
                    });
                })
        }
    }

    #[gpui::test]
    fn confirm_toggles_and_cancel_dismisses(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let (state, cx) = cx.add_window_view({
            let changes = changes.clone();
            move |_, cx| PickerHarness {
                open: false,
                focus_handle: cx.focus_handle(),
                changes,
            }
        });
        cx.update(|window, cx| {
            state.read(cx).focus_handle.clone().focus(window, cx);
            window.draw(cx).clear(cx);
        });

        cx.simulate_keystrokes("enter");
        assert!(state.read_with(cx, |state, _| state.open));

        cx.simulate_keystrokes("enter");
        assert!(!state.read_with(cx, |state, _| state.open));

        cx.simulate_keystrokes("enter escape");
        assert!(!state.read_with(cx, |state, _| state.open));
        assert_eq!(&*changes.borrow(), &[true, false, true, false]);
    }
}
