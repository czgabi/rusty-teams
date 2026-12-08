use std::cell::Cell;
use std::rc::Rc;

use app_base::ui_locale::tr;
use chrono::Local;
use gpui_kit::base::GlobalState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::avatar::person_avatar;
use super::toolbar_placement::TimelineBounds;
use crate::data::Directory;
use crate::reaction_model::reaction_time_label;
use crate::read_by::{ReadBy, ReadByPerson};
use crate::theme::{self, ElevatedSurface as _};

const WIDTH: f32 = 280.;
const LIST_MAX_HEIGHT: f32 = 220.;
const GAP: f32 = 4.;
const WINDOW_MARGIN: f32 = 8.;
const ENTRY_HEIGHT: f32 = 44.;
const AVATAR_SIZE: f32 = 28.;

/// The open "Read by" popover of one own message.
pub struct OpenReadBy {
    pub key: String,
    /// Built when it opens and on a rebuild of the rows, for this message only.
    pub lists: Rc<ReadBy>,
    /// Where the bubble was when the popover first showed. It closes once the bubble moves.
    pub placed: Rc<Cell<Option<Point<Pixels>>>>,
    /// The list's top row at opening. A jump moves it even when the bubble is no longer laid out.
    pub top_item: usize,
}

#[derive(Clone)]
pub struct ReadByPopover {
    pub lists: Rc<ReadBy>,
    pub placed: Rc<Cell<Option<Point<Pixels>>>>,
    pub close: Rc<dyn Fn(&mut App)>,
}

impl OpenReadBy {
    pub fn popover(&self, close: Rc<dyn Fn(&mut App)>) -> ReadByPopover {
        ReadByPopover {
            lists: self.lists.clone(),
            placed: self.placed.clone(),
            close,
        }
    }
}

fn heading(label: String, count: usize) -> Div {
    div()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(2.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(format!("{label} ({count})"))
}

fn entry(person: &ReadByPerson, directory: &Directory) -> Div {
    h_flex()
        .h(px(ENTRY_HEIGHT))
        .flex_none()
        .px(px(8.))
        .gap(px(8.))
        .items_center()
        .child(person_avatar(
            directory,
            person.user_id.as_deref(),
            &person.name,
            AVATAR_SIZE,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(theme::text())
                        .truncate()
                        .child(person.name.clone()),
                )
                .children(person.at.map(|time| {
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(reaction_time_label(time, &Local::now()))
                })),
        )
}

fn section(id: &'static str, label: String, people: &[ReadByPerson], directory: &Directory) -> Div {
    v_flex().child(heading(label, people.len())).child(
        v_flex()
            .id(id)
            .max_h(px(LIST_MAX_HEIGHT))
            .overflow_y_scrollbar()
            .children(people.iter().map(|person| entry(person, directory))),
    )
}

/// Below the bubble's right edge, above it when only that side fits the timeline, kept inside the window.
pub fn read_by_popover(
    popover: ReadByPopover,
    directory: &Directory,
    timeline: TimelineBounds,
) -> AnyElement {
    let lists = &popover.lists;
    let close = popover.close.clone();
    let panel = v_flex()
        .id("read-by-popover")
        .absolute()
        .top_0()
        .left_0()
        .w(px(WIDTH))
        .p(px(6.))
        .gap(px(4.))
        .rounded(theme::radius(10.))
        .flyout_surface()
        .occlude()
        .on_mouse_down_out(move |_, _, cx| close(cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            GlobalState::suppress_text_selection(cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .when(!lists.read.is_empty(), |panel| {
            panel.child(section(
                "read-by-read",
                tr("read_by.title"),
                &lists.read,
                directory,
            ))
        })
        .when(!lists.unread.is_empty(), |panel| {
            panel.child(section(
                "read-by-unread",
                tr("read_by.not_read"),
                &lists.unread,
                directory,
            ))
        });
    PlacedPopover {
        panel: Some(panel.into_any_element()),
        timeline,
        placed: popover.placed,
        close: popover.close,
    }
    .into_any_element()
}

/// Top-left of a panel of `size` next to `bubble`: below when it fits the timeline, else above when that fits, else
/// on the roomier side; then kept inside the window.
fn place(
    bubble: Bounds<Pixels>,
    size: Size<Pixels>,
    timeline: Option<Bounds<Pixels>>,
    window: Size<Pixels>,
) -> Point<Pixels> {
    let area = timeline.unwrap_or(Bounds {
        origin: Point::default(),
        size: window,
    });
    let below = bubble.bottom() + px(GAP);
    let above = bubble.top() - px(GAP) - size.height;
    let room_below = area.bottom() - below;
    let room_above = bubble.top() - px(GAP) - area.top();
    let top = if room_below >= size.height || (room_above < size.height && room_below >= room_above)
    {
        below
    } else {
        above
    };
    let margin = px(WINDOW_MARGIN);
    let top = top.min(window.height - margin - size.height).max(margin);
    let left = (bubble.right() - size.width)
        .min(window.width - margin - size.width)
        .max(margin);
    point(left, top)
}

/// Fills the bubble's wrapper and draws the panel deferred at [`place`], once the panel's size is known.
struct PlacedPopover {
    panel: Option<AnyElement>,
    timeline: TimelineBounds,
    placed: Rc<Cell<Option<Point<Pixels>>>>,
    close: Rc<dyn Fn(&mut App)>,
}

impl Element for PlacedPopover {
    type RequestLayoutState = Option<LayoutId>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Option<LayoutId>) {
        let panel = self
            .panel
            .as_mut()
            .map(|panel| panel.request_layout(window, cx));
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Style::default()
        };
        (window.request_layout(style, panel, cx), panel)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        panel_layout: &mut Option<LayoutId>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self.placed.get() {
            // Scrolled by wheel, keys, scrollbar or a jump, or the layout moved: the popover would drift.
            Some(origin) if origin != bounds.origin => {
                let close = self.close.clone();
                cx.defer(move |cx| close(cx));
                return;
            }
            Some(_) => {}
            None => self.placed.set(Some(bounds.origin)),
        }
        let (Some(panel), Some(panel_layout)) = (self.panel.take(), *panel_layout) else {
            return;
        };
        let panel_bounds = window.layout_bounds(panel_layout);
        let target = place(
            bounds,
            panel_bounds.size,
            self.timeline.get(),
            window.viewport_size(),
        );
        let offset = window.element_offset() + (target - panel_bounds.origin);
        window.defer_draw(panel, offset, 2, None);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Option<LayoutId>,
        _prepaint: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

impl IntoElement for PlacedPopover {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
