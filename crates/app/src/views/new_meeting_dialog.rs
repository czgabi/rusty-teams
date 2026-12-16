use chatsvc::{Repeat, SaveError, ShowAs};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::time_field::{TimeField, TimeFieldState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::new_chat::{NewChatDraft, Pick};
use super::series_scope::{note, series_warnings};
use super::widgets::icon;
use crate::app_state::AppState;
use crate::call::{
    EditScope, FormValues, Invitee, LoadedEdit, MeetingEdit, SaveFailure, default_window,
    draft_from_form, edit_for,
};
use crate::i18n::tr;
use crate::theme;

const DIALOG_WIDTH: f32 = 520.;
const FIELD_GAP: f32 = 12.;
const LABEL_SIZE: f32 = 12.;
const DATE_FORMAT: &str = "%a, %b %-d, %Y";
const DETAILS_MIN_ROWS: usize = 3;
const DETAILS_MAX_ROWS: usize = 6;
const TIME_FIELD_WIDTH: f32 = 96.;
const DATE_FIELD_WIDTH: f32 = 176.;
const OPTION_WIDTH: f32 = 180.;

struct MeetingForm {
    state: Entity<AppState>,
    title: Entity<InputState>,
    people: Entity<NewChatDraft>,
    date: Entity<DatePickerState>,
    start: Entity<TimeFieldState>,
    /// Shown only for an event that ends on another day than it starts.
    end_date: Entity<DatePickerState>,
    end: Entity<TimeFieldState>,
    details: Entity<TextareaState>,
    repeat: Repeat,
    show_as: ShowAs,
    edit: Option<MeetingEdit>,
    error: Option<String>,
    sending: bool,
    /// The event is no longer what the form opened with, or the last save may have arrived:
    /// sending again could overwrite something or write twice.
    stale: bool,
    /// The day the form starts on, so a new one takes the last day along.
    start_day: NaiveDate,
    _date_changes: Subscription,
}

impl MeetingForm {
    fn new(
        state: Entity<AppState>,
        when: Option<(NaiveDateTime, NaiveDateTime)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (start_moment, end_moment) = when.unwrap_or_else(|| default_window(Utc::now(), &Local));
        let title = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("calls.meeting.title_placeholder"))
        });
        let people_state = state.clone();
        let people = cx.new(|cx| NewChatDraft::new(people_state, window, cx).compact());
        let date = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).date_format(DATE_FORMAT);
            picker.set_date(start_moment.date(), window, cx);
            picker
        });
        let end_date = cx.new(|cx| {
            let mut picker = DatePickerState::new(window, cx).date_format(DATE_FORMAT);
            picker.set_date(end_moment.date(), window, cx);
            picker
        });
        let date_changes = cx.subscribe_in(
            &date,
            window,
            |form, date, _: &DatePickerEvent, window, cx| {
                let Some(day) = date.read(cx).date().start() else {
                    return;
                };
                let moved = day - std::mem::replace(&mut form.start_day, day);
                form.end_date.update(cx, |picker, cx| {
                    if let Some(last) = picker.date().start() {
                        picker.set_date(last + moved, window, cx);
                    }
                });
            },
        );
        let start = cx.new(|cx| {
            let mut field = TimeFieldState::new(window, cx);
            field.set_time(start_moment.time(), window, cx);
            field
        });
        let end = cx.new(|cx| {
            let mut field = TimeFieldState::new(window, cx);
            field.set_time(end_moment.time(), window, cx);
            field
        });
        let details = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(DETAILS_MIN_ROWS, DETAILS_MAX_ROWS)
                .placeholder(tr("calls.meeting.details_placeholder"))
        });
        MeetingForm {
            state,
            title,
            people,
            date,
            start,
            end_date,
            end,
            details,
            repeat: Repeat::Never,
            show_as: ShowAs::Busy,
            edit: None,
            error: None,
            sending: false,
            stale: false,
            start_day: start_moment.date(),
            _date_changes: date_changes,
        }
    }

    fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        self.repeat = repeat;
        cx.notify();
    }

    fn can_repeat(&self) -> bool {
        self.edit.as_ref().is_none_or(MeetingEdit::can_repeat)
    }

    fn edits_a_series(&self) -> bool {
        self.edit.as_ref().is_some_and(MeetingEdit::is_series)
    }

    /// Editing never adds a Teams link, so the line only shows for an event that has one.
    fn has_teams_link(&self) -> bool {
        self.edit
            .as_ref()
            .is_none_or(|edit| edit.subject.event.online)
    }

    fn set_show_as(&mut self, show_as: ShowAs, cx: &mut Context<Self>) {
        self.show_as = show_as;
        cx.notify();
    }

    fn is_all_day(&self) -> bool {
        self.edit.as_ref().is_some_and(MeetingEdit::is_all_day)
    }

    fn shows_end_date(&self) -> bool {
        self.edit.as_ref().is_some_and(MeetingEdit::shows_end_date)
    }

    /// The day the meeting ends on. None: the day it starts on.
    fn last_day(
        &self,
        date: Option<NaiveDate>,
        start: NaiveTime,
        end: NaiveTime,
        cx: &App,
    ) -> Option<NaiveDate> {
        let edit = self.edit.as_ref()?;
        if edit.is_all_day() {
            edit.original.end_date
        } else if edit.is_series() {
            edit.series_end_date(date?, start, end)
        } else if edit.shows_end_date() {
            self.end_date.read(cx).date().start()
        } else {
            None
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending || self.stale {
            return;
        }
        let people = self
            .people
            .read(cx)
            .chips()
            .iter()
            .map(|pick| Invitee {
                user_id: pick.user_id.clone(),
                name: pick.name.clone(),
                mail: pick.mail.clone(),
            })
            .collect();
        let date = self.date.read(cx).date().start();
        let (start, end) = (self.start.read(cx).time(), self.end.read(cx).time());
        let values = FormValues {
            subject: self.title.read(cx).value().to_string(),
            date,
            start,
            end_date: self.last_day(date, start, end, cx),
            end,
            repeat: self.repeat,
            details: self.details.read(cx).value().to_string(),
            show_as: self.show_as,
            people,
        };
        let time_zone_name = self.state.read(cx).own_time_zone.clone();
        let original = self.edit.as_ref().map(|edit| edit.original_draft(None));
        let draft = match draft_from_form(values, original.as_ref(), &Local, time_zone_name) {
            Ok(draft) => draft,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        self.error = None;
        self.sending = true;
        let edit = self.edit.clone();
        let created = self.state.update(cx, |state, cx| match edit {
            Some(edit) => state.update_meeting(edit, draft, cx),
            None => state.create_meeting(draft, cx),
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = created
                .await
                .unwrap_or_else(|_| Err(SaveError::Unclear("task lost".into()).into()));
            this.update_in(cx, |form, window, cx| match outcome {
                Ok(()) => {
                    // Another dialog on top closes instead; this one can be closed by hand then,
                    // but not sent again.
                    form.sending = false;
                    form.stale = true;
                    cx.notify();
                    window.close_dialog(cx);
                }
                Err(SaveFailure { message, retry }) => {
                    form.sending = false;
                    form.stale = !retry;
                    form.error = Some(message);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

impl MeetingForm {
    /// Day, start and end in one row, or a row each for start and end when they need a day each.
    fn when_rows(&self) -> Vec<Div> {
        let row = || h_flex().gap(px(8.)).items_end();
        let day = |label: &str, picker: &Entity<DatePickerState>| {
            div().w(px(DATE_FIELD_WIDTH)).child(labeled(
                &tr(label),
                DatePicker::new(picker).cleanable(false),
            ))
        };
        let time = |label: &str, field: &Entity<TimeFieldState>| {
            div()
                .w(px(TIME_FIELD_WIDTH))
                .child(labeled(&tr(label), TimeField::new(field)))
        };
        let start = row()
            .debug_selector(|| "new-meeting/when".into())
            .when(!self.edits_a_series(), |row| {
                row.child(day("calls.meeting.date", &self.date))
            })
            .child(time("calls.meeting.start", &self.start));
        let end = time("calls.meeting.end", &self.end);
        if self.shows_end_date() {
            let end_day = day("calls.meeting.end_date", &self.end_date);
            vec![start, row().child(end_day).child(end)]
        } else {
            vec![start.child(end)]
        }
    }
}

fn show_as_label(show_as: ShowAs) -> String {
    tr(match show_as {
        ShowAs::Free => "calls.meeting.show_as_free",
        ShowAs::WorkingElsewhere => "calls.meeting.show_as_working_elsewhere",
        ShowAs::Tentative => "calls.meeting.show_as_tentative",
        ShowAs::Busy => "calls.meeting.show_as_busy",
        ShowAs::OutOfOffice => "calls.meeting.show_as_out_of_office",
    })
}

pub(super) fn labeled(label: &str, field: impl IntoElement) -> Div {
    v_flex()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(LABEL_SIZE))
                .text_color(theme::text_muted())
                .child(label.to_owned()),
        )
        .child(field)
}

fn repeat_label(repeat: Repeat) -> String {
    tr(match repeat {
        Repeat::Never => "calls.meeting.repeat_never",
        Repeat::Daily => "calls.meeting.repeat_daily",
        Repeat::Weekdays => "calls.meeting.repeat_weekdays",
        Repeat::Weekly => "calls.meeting.repeat_weekly",
    })
}

impl Render for MeetingForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repeat_form = cx.entity();
        let show_as_form = repeat_form.clone();
        let current_repeat = self.repeat;
        let repeat_button = Button::new("meeting-repeat")
            .outline()
            .w(px(OPTION_WIDTH))
            .label(repeat_label(current_repeat))
            .icon(IconName::ChevronDown)
            .dropdown_menu(move |menu, _, _| {
                Repeat::ALL.into_iter().fold(menu, |menu, repeat| {
                    let form = repeat_form.clone();
                    menu.item(
                        PopupMenuItem::new(repeat_label(repeat))
                            .checked(repeat == current_repeat)
                            .on_click(move |_, _, cx| {
                                form.update(cx, |form, cx| form.set_repeat(repeat, cx))
                            }),
                    )
                })
            })
            .listbox();
        let current_show_as = self.show_as;
        let show_as_button = Button::new("meeting-show-as")
            .outline()
            .w(px(OPTION_WIDTH))
            .label(show_as_label(current_show_as))
            .icon(IconName::ChevronDown)
            .dropdown_menu(move |menu, _, _| {
                ShowAs::ALL.into_iter().fold(menu, |menu, show_as| {
                    let form = show_as_form.clone();
                    menu.item(
                        PopupMenuItem::new(show_as_label(show_as))
                            .checked(show_as == current_show_as)
                            .on_click(move |_, _, cx| {
                                form.update(cx, |form, cx| form.set_show_as(show_as, cx))
                            }),
                    )
                })
            })
            .listbox();
        v_flex()
            .debug_selector(|| "new-meeting".into())
            .gap(px(FIELD_GAP))
            .child(labeled(
                &tr("calls.meeting.title_label"),
                Input::new(&self.title),
            ))
            .child(labeled(
                &tr("calls.meeting.people"),
                div()
                    .debug_selector(|| "new-meeting/people".into())
                    .rounded(theme::radius(6.))
                    .border_1()
                    .border_color(theme::border())
                    .child(self.people.clone()),
            ))
            .map(|form| {
                if self.is_all_day() {
                    form.child(note(tr("calls.meeting.all_day_stays")))
                } else {
                    form.children(self.when_rows())
                }
            })
            .when_some(
                self.edit
                    .as_ref()
                    .filter(|edit| edit.is_series() && !edit.is_all_day()),
                |form, edit| {
                    form.child(note(tr("calls.meeting.series_days_stay")))
                        .child(series_warnings(&edit.subject))
                },
            )
            .child(
                h_flex()
                    .debug_selector(|| "new-meeting/options".into())
                    .gap(px(8.))
                    .when(self.can_repeat(), |row| {
                        row.child(labeled(&tr("calls.meeting.repeat"), repeat_button))
                    })
                    .child(labeled(&tr("calls.meeting.show_as"), show_as_button)),
            )
            .child(labeled(
                &tr("calls.meeting.details"),
                Textarea::new(&self.details),
            ))
            .when(self.has_teams_link(), |form| {
                form.child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .text_size(px(LABEL_SIZE))
                        .text_color(theme::text_muted())
                        .child(icon(IconName::Video, 14., theme::text_muted()))
                        .child(tr("calls.meeting.teams_link_added")),
                )
            })
            .when_some(self.error.clone(), |form, error| {
                form.child(
                    div()
                        .text_size(px(LABEL_SIZE))
                        .text_color(theme::red_soft())
                        .child(error),
                )
            })
    }
}

pub fn open_new_meeting(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    open_new_meeting_with(state, Vec::new(), window, cx);
}

/// New meeting with the date and times already set, e.g. from a block picked on the grid.
pub fn open_new_meeting_at(
    state: Entity<AppState>,
    date: NaiveDate,
    start: NaiveTime,
    end: NaiveTime,
    window: &mut Window,
    cx: &mut App,
) {
    let when = (date.and_time(start), date.and_time(end));
    open_meeting_form(state, Vec::new(), Some(when), None, window, cx);
}

pub fn open_edit_meeting(
    state: Entity<AppState>,
    loaded: &LoadedEdit,
    scope: EditScope,
    window: &mut Window,
    cx: &mut App,
) {
    let edit = edit_for(loaded, scope, &Local);
    let values = edit.original.clone();
    let date = values
        .date
        .unwrap_or_else(|| edit.original_start.with_timezone(&Local).date_naive());
    let end_date = values.end_date.unwrap_or(date);
    let when = (date.and_time(values.start), end_date.and_time(values.end));
    let people = values
        .people
        .iter()
        .map(|invitee| Pick {
            user_id: invitee.user_id.clone(),
            name: invitee.name.clone(),
            mail: invitee.mail.clone(),
            organization: None,
        })
        .collect();
    open_meeting_form(state, people, Some(when), Some(edit), window, cx);
}

pub fn open_new_meeting_with(
    state: Entity<AppState>,
    people: Vec<Pick>,
    window: &mut Window,
    cx: &mut App,
) {
    open_meeting_form(state, people, None, None, window, cx);
}

fn open_meeting_form(
    state: Entity<AppState>,
    people: Vec<Pick>,
    when: Option<(NaiveDateTime, NaiveDateTime)>,
    edit: Option<MeetingEdit>,
    window: &mut Window,
    cx: &mut App,
) {
    let editing = edit.is_some();
    let form = cx.new(|cx| {
        let mut form = MeetingForm::new(state, when, window, cx);
        if let Some(edit) = edit {
            let values = &edit.original;
            form.title.update(cx, |input, cx| {
                input.set_value(values.subject.clone(), window, cx)
            });
            form.details.update(cx, |input, cx| {
                input.set_value(values.details.clone(), window, cx)
            });
            form.show_as = values.show_as;
            form.repeat = values.repeat;
            form.edit = Some(edit);
        }
        form
    });
    if !people.is_empty() {
        let draft = form.read(cx).people.clone();
        draft.update(cx, |draft, cx| draft.set_chips(people, cx));
    }
    let first_field = form.read(cx).title.clone();
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let (submit_form, cancelled) = (form.clone(), form.clone());
        let (sending, stale) = (form.read(cx).sending, form.read(cx).stale);
        let has_people = !form.read(cx).people.read(cx).chips().is_empty()
            || form
                .read(cx)
                .edit
                .as_ref()
                .is_some_and(|edit| !edit.original.people.is_empty());
        let send_label = match (sending, editing, has_people) {
            (true, _, _) => tr("common.sending"),
            (false, true, true) => tr("calls.meeting.send_update"),
            (false, true, false) => tr("common.save"),
            (false, false, _) => tr("common.send"),
        };
        let footer = DialogFooter::new()
            .child(
                Button::new("meeting-cancel")
                    .label(tr("common.cancel"))
                    .disabled(sending)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("meeting-send")
                    .primary()
                    .label(send_label)
                    .disabled(stale)
                    .on_click(move |_, window, cx| {
                        submit_form.update(cx, |form, cx| form.submit(window, cx));
                    }),
            );
        dialog
            .title(if editing {
                tr("calls.meeting.edit_title")
            } else {
                tr("calls.meeting.new_title")
            })
            .w(px(DIALOG_WIDTH))
            .child(form.clone())
            .footer(footer)
            // Closed while sending, the form could not show how the save ended.
            .close_button(!sending)
            .overlay_closable(!sending)
            .on_cancel(move |_, _, cx| !cancelled.read(cx).sending)
            // The default closes the dialog on Enter and drops what was typed.
            .on_ok(|_, _, _| false)
    });
    window.defer(cx, move |window, cx| {
        first_field.update(cx, |input, cx| input.focus(window, cx));
    });
}
