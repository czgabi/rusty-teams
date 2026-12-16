use chatsvc::{
    CalendarEvent, CalendarSource, EditKind, Repeat, ResponseType, SaveError, SeenEvent,
    WantedEvent, split_event_body,
};
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use gpui_kit::Context;
use tokio::sync::oneshot;

use super::event_change::{EventChange, EventMove, SaveFailure, problem_text};
use super::schedule::{FormValues, Invitee, MeetingDraft};
use crate::app_state::AppState;
use crate::runtime;

/// What an edit of a repeating event changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditScope {
    #[default]
    ThisEvent,
    WholeSeries,
}

/// One event, or the master of a series, as it was read for an edit.
#[derive(Debug, Clone)]
pub struct EditSubject {
    pub event: CalendarEvent,
    pub kind: EditKind,
    /// Somebody else is invited and gets an update.
    pub invites: bool,
    /// See [`SeenEvent::own_changes`].
    pub own_changes: Option<Vec<NaiveDate>>,
    pub repeats_in_utc: bool,
    /// What the save compares with and writes to. None in the demo.
    pub(super) seen: Option<SeenEvent>,
}

#[derive(Debug, Clone)]
pub struct LoadedEdit {
    pub event: EditSubject,
    /// Set when the event is part of a series.
    pub series: Option<EditSubject>,
}

impl LoadedEdit {
    pub fn subject(&self, scope: EditScope) -> &EditSubject {
        match (scope, &self.series) {
            (EditScope::WholeSeries, Some(series)) => series,
            _ => &self.event,
        }
    }

    fn from_server(event: &CalendarEvent, seen: SeenEvent, series: Option<SeenEvent>) -> Self {
        let subject = |seen: SeenEvent| {
            let mut event = event.clone();
            seen.apply_to(&mut event);
            EditSubject {
                event,
                kind: seen.kind,
                invites: seen.invites,
                own_changes: seen.own_changes.clone(),
                repeats_in_utc: seen.repeats_in_utc(),
                seen: Some(seen),
            }
        };
        LoadedEdit {
            event: subject(seen),
            series: series.map(subject),
        }
    }

    fn for_demo(event: CalendarEvent) -> Self {
        let subject = |event: CalendarEvent, kind: EditKind| EditSubject {
            invites: !invited(&event).is_empty(),
            event,
            kind,
            own_changes: Some(Vec::new()),
            repeats_in_utc: false,
            seen: None,
        };
        match event.series_master_id.clone().filter(|_| event.series) {
            Some(master_id) => {
                let master = CalendarEvent {
                    object_id: master_id,
                    ..event.clone()
                };
                LoadedEdit {
                    event: subject(event, EditKind::Occurrence),
                    series: Some(subject(master, EditKind::Series)),
                }
            }
            None => LoadedEdit {
                event: subject(event, EditKind::Single),
                series: None,
            },
        }
    }
}

/// An Outlook meeting the organizer opened in the meeting form.
#[derive(Debug, Clone)]
pub struct MeetingEdit {
    pub subject: EditSubject,
    /// The event whose times the form shows: for a series the occurrence it was opened on, since
    /// the series' first day can lie on the other side of a daylight saving switch.
    reference: Option<SeenEvent>,
    pub original: FormValues,
    pub original_start: DateTime<Utc>,
    pub original_end: DateTime<Utc>,
}

impl MeetingEdit {
    pub fn is_series(&self) -> bool {
        self.subject.kind == EditKind::Series
    }

    /// Only a single event can start to repeat here.
    pub fn can_repeat(&self) -> bool {
        self.subject.kind == EditKind::Single && !self.is_all_day()
    }

    pub fn is_all_day(&self) -> bool {
        self.subject.event.all_day
    }

    /// The form asks for the last day only when the event ends on another one than it starts.
    pub fn shows_end_date(&self) -> bool {
        !self.is_series() && !self.is_all_day() && self.original.end_date != self.original.date
    }

    /// The day a series' event ends on. The form shows its times alone, so an event that ran over
    /// midnight still does when the end is not after the start.
    pub fn series_end_date(
        &self,
        date: NaiveDate,
        start: NaiveTime,
        end: NaiveTime,
    ) -> Option<NaiveDate> {
        let days = self.original.end_date? - self.original.date?;
        let length = self.original_end - self.original_start;
        if days >= Duration::days(1) && length < Duration::days(1) {
            Some(date + Duration::days(i64::from(end <= start)))
        } else {
            Some(date + days)
        }
    }

    /// The meeting as it was, without the form's checks: an untitled meeting is still editable.
    pub fn original_draft(&self, time_zone_name: Option<String>) -> MeetingDraft {
        let values = &self.original;
        let date = values
            .date
            .unwrap_or_else(|| self.original_start.date_naive());
        let end_date = values.end_date.unwrap_or(date);
        MeetingDraft {
            subject: values.subject.clone(),
            start: self.original_start,
            end: self.original_end,
            local_start: date.and_time(values.start),
            local_end: end_date.and_time(values.end),
            time_zone_name,
            repeat: values.repeat,
            details: values.details.clone(),
            show_as: values.show_as,
            people: values.people.clone(),
        }
    }
}

/// What Graph needs to find an event of the calendar list, also when it does not know the list's id.
pub(super) fn wanted_event(event: &CalendarEvent) -> WantedEvent {
    WantedEvent {
        id: event.object_id.clone(),
        ical_uid: event.ical_uid.clone(),
        series_master_id: event.series_master_id.clone(),
        occurrence_start: event.series.then_some(event.start),
    }
}

/// Why an event cannot be changed, or not by dragging it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditLock {
    ReadOnlyMode,
    /// Not an Outlook event.
    OtherSource,
    Cancelled,
    SomebodyElses,
    /// Nothing has said yet who organizes it. A guess would offer a change the server refuses.
    OrganizerUnknown,
    DragAllDay,
    DragSeveralDays,
    /// Other calendars show it too: a drag would only reach the Outlook copy.
    DragSeveralCalendars,
}

impl EditLock {
    pub fn text(self) -> String {
        app_base::ui_locale::tr(match self {
            EditLock::ReadOnlyMode => "calls.meeting.err_edit_read_only",
            EditLock::OtherSource => "calls.meeting.lock_other_source",
            EditLock::Cancelled => "calls.meeting.lock_cancelled",
            EditLock::SomebodyElses => "calls.meeting.err_not_own",
            EditLock::OrganizerUnknown => "calls.meeting.lock_organizer_unknown",
            EditLock::DragAllDay => "calls.meeting.lock_drag_all_day",
            EditLock::DragSeveralDays => "calls.meeting.lock_drag_several_days",
            EditLock::DragSeveralCalendars => "calls.meeting.lock_drag_several_calendars",
        })
    }
}

/// Whether the user organizes the event: what Graph said, else what the list itself proves. An
/// address that is not the user's main one can still be an alias, so it proves nothing.
fn organizes(event: &CalendarEvent, own_email: &str) -> Option<bool> {
    let own_address = event
        .organizer_address
        .as_deref()
        .is_some_and(|address| !own_email.is_empty() && address.eq_ignore_ascii_case(own_email));
    event
        .is_organizer
        .or((event.response == ResponseType::Organizer || own_address).then_some(true))
}

/// Why the event cannot be opened in the meeting form.
fn edit_lock(event: &CalendarEvent, own_email: &str) -> Option<EditLock> {
    if event.source != CalendarSource::Outlook {
        return Some(EditLock::OtherSource);
    }
    if event.cancelled {
        return Some(EditLock::Cancelled);
    }
    match organizes(event, own_email) {
        Some(true) => None,
        Some(false) => Some(EditLock::SomebodyElses),
        None => Some(EditLock::OrganizerUnknown),
    }
}

/// Why the event cannot be moved on the hour grid.
fn drag_lock(event: &CalendarEvent, own_email: &str) -> Option<EditLock> {
    let several_calendars = || {
        event
            .sources
            .iter()
            // A group's copy follows the organizer's own event.
            .any(|source| {
                !matches!(
                    source,
                    CalendarSource::Outlook | CalendarSource::OutlookOther
                )
            })
    };
    edit_lock(event, own_email).or_else(|| {
        if event.all_day {
            Some(EditLock::DragAllDay)
        } else if event.end - event.start >= Duration::days(1) {
            Some(EditLock::DragSeveralDays)
        } else if several_calendars() {
            Some(EditLock::DragSeveralCalendars)
        } else {
            None
        }
    })
}

/// Everyone on the attendee list except the organizer.
fn invited(event: &CalendarEvent) -> Vec<Invitee> {
    let organizer = event.organizer_address.as_deref().unwrap_or_default();
    event
        .attendees
        .iter()
        .filter_map(|attendee| {
            let address = attendee.address.clone()?;
            (!address.eq_ignore_ascii_case(organizer)).then(|| Invitee {
                user_id: String::new(),
                name: attendee.name.clone(),
                mail: Some(address),
            })
        })
        .collect()
}

/// The form for `loaded`, which carries body and attendees, see [`AppState::load_event_for_edit`].
pub fn edit_for(loaded: &LoadedEdit, scope: EditScope, zone: &impl TimeZone) -> MeetingEdit {
    let subject = loaded.subject(scope);
    let event = &subject.event;
    // An occurrence moved on its own says nothing about the series' time.
    let timed = match loaded.event.kind {
        EditKind::Occurrence => &loaded.event,
        _ => subject,
    };
    let (original_start, original_end) = (timed.event.start, timed.event.end);
    let start = original_start.with_timezone(zone).naive_local();
    let end = original_end.with_timezone(zone).naive_local();
    let details = event
        .body_html
        .as_deref()
        .map(|html| split_event_body(html).0)
        .unwrap_or_default();
    MeetingEdit {
        original: FormValues {
            subject: event.subject.clone(),
            date: Some(start.date()),
            start: start.time(),
            end_date: Some(end.date()),
            end: end.time(),
            repeat: Repeat::Never,
            details,
            show_as: event.show_as,
            people: invited(event),
        },
        original_start,
        original_end,
        reference: timed.seen.clone(),
        subject: subject.clone(),
    }
}

impl AppState {
    pub fn event_edit_lock(&self, event: &CalendarEvent) -> Option<EditLock> {
        if self.mode.read_only {
            return Some(EditLock::ReadOnlyMode);
        }
        edit_lock(event, &self.own_email)
    }

    pub fn event_drag_lock(&self, event: &CalendarEvent) -> Option<EditLock> {
        if self.mode.read_only {
            return Some(EditLock::ReadOnlyMode);
        }
        drag_lock(event, &self.own_email)
    }

    /// The event and its series, read fresh from the server with full body and attendee list, so
    /// an edit never starts from a truncated preview. Fails for an event the user cannot change.
    pub fn load_event_for_edit(
        &mut self,
        event: CalendarEvent,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<LoadedEdit, String>> {
        let (sender, receiver) = oneshot::channel();
        if self.mode.demo {
            let _ = sender.send(Ok(LoadedEdit::for_demo(event)));
            return receiver;
        }
        let Some(launcher) = self.call_launcher.clone() else {
            let _ = sender.send(Err(app_base::ui_locale::tr("calls.notice.not_connected")));
            return receiver;
        };
        let loaded = runtime::spawn(async move {
            let wanted = wanted_event(&event);
            let (seen, series) = launcher.event_for_edit(&wanted).await?;
            if !seen.editable || series.as_ref().is_some_and(|series| !series.editable) {
                return Err(problem_text(&SaveError::NotOwn));
            }
            Ok(LoadedEdit::from_server(&event, seen, series))
        });
        cx.spawn(async move |_, _| {
            let outcome = loaded
                .await
                .unwrap_or_else(|_| Err(app_base::ui_locale::tr("calls.meeting.err_cancelled")));
            let _ = sender.send(outcome);
        })
        .detach();
        receiver
    }

    pub fn update_meeting(
        &mut self,
        edit: MeetingEdit,
        edited: MeetingDraft,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), SaveFailure>> {
        if self.mode.demo {
            let (sender, receiver) = oneshot::channel();
            let change = EventMove {
                old: (edit.original_start, edit.original_end),
                new: (edited.start, edited.end),
            };
            let id = &edit.subject.event.object_id;
            let change = if edit.is_series() {
                EventChange::of_series(id, &change)
            } else {
                EventChange::of_event(id, &change)
            };
            self.keep_demo_change(change.with_content(&edited), cx);
            let _ = sender.send(Ok(()));
            return receiver;
        }
        let original = edit.original_draft(self.own_time_zone.clone());
        self.spawn_calendar_write(
            "calls.meeting.err_edit_read_only",
            move |launcher| async move {
                let (Some(seen), Some(reference)) = (&edit.subject.seen, &edit.reference) else {
                    return Err(SaveError::Changed.into());
                };
                launcher
                    .save_meeting_edit(seen, reference, original, edited)
                    .await
                    .map_err(SaveFailure::from)
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use chatsvc::{EventAttendee, ShowAs};
    use chrono::FixedOffset;

    use super::*;

    fn plus_one() -> FixedOffset {
        FixedOffset::east_opt(3600).unwrap()
    }

    const ME: &str = "me@example.invalid";

    fn demo_edit(event: CalendarEvent) -> LoadedEdit {
        LoadedEdit::for_demo(event)
    }

    fn own_meeting() -> CalendarEvent {
        CalendarEvent {
            object_id: "AAMk".into(),
            ical_uid: Some("uid-1".into()),
            subject: "Planning".into(),
            start: Utc.with_ymd_and_hms(2026, 12, 14, 14, 0, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2026, 12, 14, 15, 0, 0).unwrap(),
            response: ResponseType::Organizer,
            organizer_address: Some("me@example.invalid".into()),
            show_as: ShowAs::OutOfOffice,
            body_html: Some(
                "<div>Agenda</div><div><span>________________</span></div><div>Join</div>".into(),
            ),
            attendees: vec![
                EventAttendee {
                    name: "Me".into(),
                    address: Some("ME@example.invalid".into()),
                    response: ResponseType::Organizer,
                    required: true,
                },
                EventAttendee {
                    name: "Mara Lindqvist".into(),
                    address: Some("mara@example.invalid".into()),
                    response: ResponseType::Accepted,
                    required: true,
                },
            ],
            ..Default::default()
        }
    }

    /// What the Teams list has for an event, the user's own ones included: a name, no address.
    fn listed(response: ResponseType) -> CalendarEvent {
        CalendarEvent {
            response,
            organizer_name: Some("Me".into()),
            organizer_address: None,
            attendees: Vec::new(),
            ..own_meeting()
        }
    }

    #[test]
    fn an_event_stays_locked_until_it_is_known_who_organizes_it() {
        for response in [ResponseType::NotResponded, ResponseType::Accepted] {
            let event = listed(response);
            assert_eq!(edit_lock(&event, ME), Some(EditLock::OrganizerUnknown));
            assert_eq!(drag_lock(&event, ME), Some(EditLock::OrganizerUnknown));
            let own = CalendarEvent {
                is_organizer: Some(true),
                ..event.clone()
            };
            assert_eq!((edit_lock(&own, ME), drag_lock(&own, ME)), (None, None));
            let invited = CalendarEvent {
                is_organizer: Some(false),
                ..event
            };
            assert_eq!(edit_lock(&invited, ME), Some(EditLock::SomebodyElses));
        }
    }

    #[test]
    fn a_series_the_list_itself_calls_own_is_free_without_an_address() {
        let event = CalendarEvent {
            series: true,
            ..listed(ResponseType::Organizer)
        };
        assert_eq!((edit_lock(&event, ME), drag_lock(&event, ME)), (None, None));
    }

    #[test]
    fn the_own_address_counts_until_graph_says_otherwise() {
        let own = CalendarEvent {
            organizer_address: Some("Me@Example.invalid".into()),
            ..listed(ResponseType::NotResponded)
        };
        assert_eq!(edit_lock(&own, ME), None);
        assert_eq!(edit_lock(&own, ""), Some(EditLock::OrganizerUnknown));
        let alias = CalendarEvent {
            organizer_address: Some("alias@example.invalid".into()),
            ..own.clone()
        };
        assert_eq!(edit_lock(&alias, ME), Some(EditLock::OrganizerUnknown));
        let not_own = CalendarEvent {
            is_organizer: Some(false),
            ..own
        };
        assert_eq!(edit_lock(&not_own, ME), Some(EditLock::SomebodyElses));
    }

    #[test]
    fn other_sources_and_cancelled_events_stay_locked() {
        let google = CalendarEvent {
            source: CalendarSource::Google,
            ..own_meeting()
        };
        assert_eq!(edit_lock(&google, ME), Some(EditLock::OtherSource));
        let cancelled = CalendarEvent {
            cancelled: true,
            ..own_meeting()
        };
        assert_eq!(edit_lock(&cancelled, ME), Some(EditLock::Cancelled));
    }

    #[test]
    fn shared_and_group_calendars_stay_locked_even_for_an_organizer() {
        // There `isOrganizer` speaks about the calendar's owner, and the app only reads them.
        let shared = CalendarEvent {
            source: CalendarSource::OutlookOther,
            sources: vec![CalendarSource::OutlookOther],
            is_organizer: Some(true),
            organizer_address: Some(ME.into()),
            ..own_meeting()
        };
        assert_eq!(edit_lock(&shared, ME), Some(EditLock::OtherSource));
        assert_eq!(drag_lock(&shared, ME), Some(EditLock::OtherSource));
        // The user's own event that a group calendar shows as well.
        let own_with_group_copy = CalendarEvent {
            sources: vec![CalendarSource::Outlook, CalendarSource::OutlookOther],
            ..own_meeting()
        };
        assert_eq!(drag_lock(&own_with_group_copy, ME), None);
    }

    #[test]
    fn the_form_opens_with_the_meeting_in_local_time() {
        let edit = edit_for(&demo_edit(own_meeting()), EditScope::ThisEvent, &plus_one());
        assert_eq!(edit.original.subject, "Planning");
        assert_eq!(edit.original.start.to_string(), "15:00:00");
        assert_eq!(edit.original.end.to_string(), "16:00:00");
        assert_eq!(edit.original.date.unwrap().to_string(), "2026-12-14");
        assert_eq!(edit.original.show_as, ShowAs::OutOfOffice);
        assert_eq!(edit.original.details, "Agenda");
        assert_eq!(edit.original.people.len(), 1);
        assert_eq!(
            edit.original.people[0].mail.as_deref(),
            Some("mara@example.invalid")
        );
        assert!(edit.can_repeat() && !edit.is_series());
    }

    #[test]
    fn long_and_shared_events_are_edited_but_not_dragged() {
        let merged = CalendarEvent {
            sources: vec![CalendarSource::Outlook, CalendarSource::Google],
            ..own_meeting()
        };
        let all_day = CalendarEvent {
            all_day: true,
            ..own_meeting()
        };
        let two_days = CalendarEvent {
            end: own_meeting().start + Duration::days(2),
            ..own_meeting()
        };
        for (event, lock) in [
            (merged, EditLock::DragSeveralCalendars),
            (all_day, EditLock::DragAllDay),
            (two_days, EditLock::DragSeveralDays),
        ] {
            assert_eq!(edit_lock(&event, ME), None);
            assert_eq!(drag_lock(&event, ME), Some(lock));
        }
        let overnight = CalendarEvent {
            end: own_meeting().start + Duration::hours(12),
            ..own_meeting()
        };
        assert_eq!(drag_lock(&overnight, ME), None);
    }

    #[test]
    fn an_event_that_ends_at_midnight_or_later_shows_its_last_day() {
        let until = |hour: u32| CalendarEvent {
            end: Utc.with_ymd_and_hms(2026, 12, 14, hour, 0, 0).unwrap(),
            ..own_meeting()
        };
        let edit = |event| edit_for(&demo_edit(event), EditScope::ThisEvent, &plus_one());
        assert!(!edit(until(22)).shows_end_date());
        // 23:00 UTC is midnight in this zone.
        let midnight = edit(until(23));
        assert!(midnight.shows_end_date());
        assert_eq!(
            midnight.original.end_date.unwrap().to_string(),
            "2026-12-15"
        );
        assert_eq!(
            midnight.original_draft(None).local_end.to_string(),
            "2026-12-15 00:00:00"
        );
    }

    #[test]
    fn a_series_over_midnight_keeps_crossing_it_only_while_its_times_say_so() {
        let time = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let ends = |event, start, end| {
            edit_for(&demo_edit(event), EditScope::ThisEvent, &plus_one())
                .series_end_date(date, time(start), time(end))
                .unwrap()
        };
        let overnight = CalendarEvent {
            end: own_meeting().start + Duration::hours(12),
            ..own_meeting()
        };
        assert_eq!(ends(overnight.clone(), 22, 2), date + Duration::days(1));
        assert_eq!(ends(overnight, 20, 23), date);
        // A one-day event with its times the wrong way round stays a mistake the form reports.
        assert_eq!(ends(own_meeting(), 16, 15), date);
    }

    #[test]
    fn the_scope_picks_the_occurrence_or_its_series() {
        let loaded = demo_edit(CalendarEvent {
            series: true,
            series_master_id: Some("master".into()),
            ..own_meeting()
        });
        assert_eq!(EditScope::default(), EditScope::ThisEvent);
        let occurrence = edit_for(&loaded, EditScope::ThisEvent, &plus_one());
        assert_eq!(occurrence.subject.event.object_id, "AAMk");
        assert!(!occurrence.can_repeat() && !occurrence.is_series());
        let series = edit_for(&loaded, EditScope::WholeSeries, &plus_one());
        assert_eq!(series.subject.event.object_id, "master");
        assert!(!series.can_repeat() && series.is_series());
    }

    #[test]
    fn a_series_form_shows_the_opened_occurrence_unless_that_was_moved() {
        let mut loaded = demo_edit(CalendarEvent {
            series: true,
            series_master_id: Some("master".into()),
            ..own_meeting()
        });
        if let Some(series) = &mut loaded.series {
            series.event.start -= Duration::days(150) - Duration::hours(1);
            series.event.end -= Duration::days(150) - Duration::hours(1);
        }
        let edit = edit_for(&loaded, EditScope::WholeSeries, &plus_one());
        assert_eq!(edit.original.start.to_string(), "15:00:00");
        loaded.event.kind = EditKind::Exception;
        let edit = edit_for(&loaded, EditScope::WholeSeries, &plus_one());
        assert_eq!(edit.original.start.to_string(), "16:00:00");
    }

    #[test]
    fn an_untitled_meeting_keeps_its_original_without_the_form_checks() {
        let untitled = CalendarEvent {
            subject: String::new(),
            ..own_meeting()
        };
        let draft = edit_for(
            &demo_edit(untitled.clone()),
            EditScope::ThisEvent,
            &plus_one(),
        )
        .original_draft(None);
        assert_eq!(draft.subject, "");
        assert_eq!(draft.start, untitled.start);
        assert_eq!(draft.local_start.to_string(), "2026-12-14 15:00:00");
    }
}
