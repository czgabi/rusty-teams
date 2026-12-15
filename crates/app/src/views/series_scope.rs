//! "Only this event" or "All events in the series", asked before an event of a series changes.

use std::rc::Rc;

use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::new_meeting_dialog::open_edit_meeting;
use crate::app_state::AppState;
use crate::call::{EditScope, LoadedEdit, can_edit};
use crate::i18n::tr;
use crate::theme;

const DIALOG_WIDTH: f32 = 400.;
const OPTION_GAP: f32 = 8.;
const NOTE_SIZE: f32 = 12.;

pub(super) fn note(text: String) -> Div {
    div()
        .text_size(px(NOTE_SIZE))
        .text_color(theme::text_muted())
        .child(text)
}

/// `series_problem` says why the whole series is not available for this change.
pub(super) fn scope_options(
    scope: EditScope,
    series_problem: Option<String>,
    locked: bool,
    on_choose: impl Fn(EditScope, &mut App) + 'static,
) -> Div {
    let on_choose = Rc::new(on_choose);
    let option = |id: &'static str, key: &str, value: EditScope, disabled: bool| {
        let on_choose = on_choose.clone();
        Radio::new(id)
            .label(tr(key))
            .checked(scope == value)
            .disabled(disabled)
            .on_click(move |_, _, cx| on_choose(value, cx))
    };
    v_flex()
        .debug_selector(|| "series-scope".into())
        .gap(px(OPTION_GAP))
        .child(option(
            "series-scope-event",
            "calls.meeting.scope_event",
            EditScope::ThisEvent,
            locked,
        ))
        .child(option(
            "series-scope-all",
            "calls.meeting.scope_series",
            EditScope::WholeSeries,
            locked || series_problem.is_some(),
        ))
        .when_some(series_problem, |options, problem| {
            options.child(note(problem))
        })
}

/// Opens the meeting form, for a series after asking what the edit is for.
pub fn open_edit(state: Entity<AppState>, loaded: LoadedEdit, window: &mut Window, cx: &mut App) {
    if loaded.series.is_none() {
        open_form(state, &loaded, EditScope::ThisEvent, window, cx);
        return;
    }
    let scope = cx.new(|_| EditScope::default());
    let loaded = Rc::new(loaded);
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let chosen = scope.clone();
        let current = *scope.read(cx);
        let confirm = {
            let (state, loaded, scope) = (state.clone(), loaded.clone(), scope.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let scope = *scope.read(cx);
                window.close_dialog(cx);
                open_form(state.clone(), &loaded, scope, window, cx);
            })
        };
        let on_enter = confirm.clone();
        let footer = DialogFooter::new()
            .child(
                Button::new("series-scope-cancel")
                    .label(tr("common.cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("series-scope-edit")
                    .primary()
                    .label(tr("calendar.peek.edit"))
                    .on_click(move |_, window, cx| confirm(window, cx)),
            );
        dialog
            .title(tr("calls.meeting.scope_title"))
            .w(px(DIALOG_WIDTH))
            .child(scope_options(current, None, false, move |value, cx| {
                chosen.update(cx, |scope, cx| {
                    *scope = value;
                    cx.notify();
                })
            }))
            .footer(footer)
            .on_ok(move |_, window, cx| {
                on_enter(window, cx);
                false
            })
    });
}

fn open_form(
    state: Entity<AppState>,
    loaded: &LoadedEdit,
    scope: EditScope,
    window: &mut Window,
    cx: &mut App,
) {
    let subject = loaded.subject(scope);
    // The event may have become an all-day or longer one since the calendar was loaded.
    if can_edit(&subject.event, &state.read(cx).own_email, &Local) {
        open_edit_meeting(state, subject, window, cx);
    } else {
        state.update(cx, |state, cx| {
            state.raise_notice(tr("calls.meeting.err_changed"), None, cx)
        });
    }
}
