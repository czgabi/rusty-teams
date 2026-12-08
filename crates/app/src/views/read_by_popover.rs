use std::rc::Rc;

use app_base::ui_locale::tr;
use chrono::Local;
use gpui_kit::base::GlobalState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::avatar::person_avatar;
use crate::data::Directory;
use crate::reaction_model::reaction_time_label;
use crate::read_by::{ReadBy, ReadByPerson};
use crate::theme::{self, ElevatedSurface as _};

const WIDTH: f32 = 280.;
const LIST_MAX_HEIGHT: f32 = 220.;
const GAP: f32 = 4.;
const ENTRY_HEIGHT: f32 = 44.;
const AVATAR_SIZE: f32 = 28.;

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

/// Hangs below the bubble's bottom-right corner. Reads the row's lists each frame, so a receipt
/// change while it is open shows at once.
pub fn read_by_popover(
    lists: &ReadBy,
    directory: &Directory,
    close: Rc<dyn Fn(&mut App)>,
) -> AnyElement {
    let panel = v_flex()
        .id("read-by-popover")
        .w(px(WIDTH))
        .p(px(6.))
        .gap(px(4.))
        .rounded(px(10.))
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
    div()
        .absolute()
        .right_0()
        .bottom_0()
        .size_0()
        .child(
            deferred(
                anchored()
                    .anchor(Anchor::TopRight)
                    .offset(point(px(0.), px(GAP)))
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .with_priority(2),
        )
        .into_any_element()
}
