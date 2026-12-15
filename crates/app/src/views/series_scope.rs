//! "Only this event" or "All events in the series", asked before an event of a series changes.

use std::rc::Rc;

use app_base::format::date_label;
use chrono::{Local, NaiveDate};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::new_meeting_dialog::open_edit_meeting;
use crate::app_state::AppState;
use crate::call::{EditScope, EditSubject, LoadedEdit, starts_and_ends_on_one_day};
use crate::i18n::{tr, tr_with};
use crate::theme;

const DIALOG_WIDTH: f32 = 400.;
const OPTION_GAP: f32 = 8.;
const NOTE_SIZE: f32 = 12.;
const NAMED_DAYS: usize = 4;

pub(super) fn note(text: String) -> Div {
    div()
        .text_size(px(NOTE_SIZE))
        .text_color(theme::text_muted())
        .child(text)
}

/// What a new time does to the rest of a series beyond the obvious.
pub(super) fn series_warnings(series: &EditSubject) -> Div {
    let days = match series.own_changes.as_deref() {
        Some([]) => None,
        Some(days) => {
            let dates = day_list(days, Local::now().date_naive());
            let text = tr_with("calls.meeting.series_reset_days", &[("dates", &dates)]);
            Some(note(text).text_color(theme::red_soft()))
        }
        None => Some(note(tr("calls.meeting.series_reset"))),
    };
    v_flex()
        .gap(px(OPTION_GAP))
        .children(days)
        .when(series.repeats_in_utc, |notes| {
            notes.child(note(tr("calls.meeting.series_in_utc")))
        })
}

/// The next days first, then the latest past ones, and how many more there are.
fn day_list(days: &[NaiveDate], today: NaiveDate) -> String {
    let coming = days.iter().filter(|day| **day >= today);
    let past = days.iter().rev().filter(|day| **day < today);
    let named: Vec<String> = coming
        .chain(past)
        .take(NAMED_DAYS)
        .map(|day| date_label(*day))
        .collect();
    let list = named.join(", ");
    if days.len() <= NAMED_DAYS {
        return list;
    }
    let more = (days.len() - NAMED_DAYS).to_string();
    format!(
        "{list} {}",
        tr_with("calendar.view.more", &[("count", &more)])
    )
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
        let (state, loaded, confirmed) = (state.clone(), loaded.clone(), scope.clone());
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
                    .on_click(move |_, window, cx| {
                        let scope = *confirmed.read(cx);
                        window.close_dialog(cx);
                        open_form(state.clone(), &loaded, scope, window, cx);
                    }),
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
            // Enter reaches this before the focused button, so it must not decide anything.
            .on_ok(|_, _, _| false)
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
    // The server has confirmed the organizer, but the event may have become a longer one.
    if starts_and_ends_on_one_day(&subject.event, &Local) {
        open_edit_meeting(state, loaded, scope, window, cx);
    } else {
        let key = match scope {
            EditScope::ThisEvent => "calls.meeting.err_changed",
            EditScope::WholeSeries => "calls.meeting.err_series_form",
        };
        state.update(cx, |state, cx| state.raise_notice(tr(key), None, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{NaiveDate, date_label, day_list};

    #[test]
    fn the_coming_days_are_named_before_the_past_ones() {
        let day = |day: u32| NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
        let list = day_list(&[day(1), day(8), day(17), day(24)], day(15));
        let expected = [17, 24, 8, 1].map(|number| date_label(day(number)));
        assert_eq!(list, expected.join(", "));
    }
}
