use chatsvc::{
    CalendarEvent, CalendarSource, EditKind, Repeat, ResponseType, SaveError, SeenEvent,
    WantedEvent, split_event_body,
};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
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
        self.subject.kind == EditKind::Single
    }

    /// The meeting as it was, without the form's checks: an untitled meeting is still editable.
    fn original_draft(&self, time_zone_name: Option<String>) -> MeetingDraft {
        let values = &self.original;
        let date = values
            .date
            .unwrap_or_else(|| self.original_start.date_naive());
        MeetingDraft {
            subject: values.subject.clone(),
            start: self.original_start,
            end: self.original_end,
            local_start: date.and_time(values.start),
            local_end: date.and_time(values.end),
            time_zone_name,
            repeat: values.repeat,
            details: values.details.clone(),
            show_as: values.show_as,
            people: values.people.clone(),
        }
    }
}

/// An event of the user's own Outlook calendar that has times and is not cancelled.
///
/// A personal event can come without an organizer. With nobody invited and no answer to give it
/// is the user's own; the save still asks the server, which knows the organizer.
fn is_own(event: &CalendarEvent, own_email: &str) -> bool {
    let organizes = match event.organizer_address.as_deref() {
        Some(address) => !own_email.is_empty() && address.eq_ignore_ascii_case(own_email),
        None => {
            event.response == ResponseType::NotResponded
                && event.organizer_name.is_none()
                && event.attendees.is_empty()
        }
    };
    event.source == CalendarSource::Outlook
        && !event.cancelled
        && !event.all_day
        && (event.response == ResponseType::Organizer || organizes)
}

/// The form shows one day with a start and an end time, so all-day and multi-day meetings stay
/// read-only here.
pub fn can_edit(event: &CalendarEvent, own_email: &str, zone: &impl TimeZone) -> bool {
    is_own(event, own_email) && starts_and_ends_on_one_day(event, zone)
}

pub fn starts_and_ends_on_one_day(event: &CalendarEvent, zone: &impl TimeZone) -> bool {
    event.start.with_timezone(zone).date_naive() == event.end.with_timezone(zone).date_naive()
}

/// Whether the event can be moved on the hour grid. One that other calendars show too stays: the
/// change would only reach the Outlook copy.
pub fn can_drag(event: &CalendarEvent, own_email: &str, zone: &impl TimeZone) -> bool {
    let last_moment = event.end - Duration::seconds(1);
    is_own(event, own_email)
        && event
            .sources
            .iter()
            .all(|source| *source == CalendarSource::Outlook)
        && event.start.with_timezone(zone).date_naive()
            == last_moment.with_timezone(zone).date_naive()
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
            let wanted = WantedEvent {
                id: event.object_id.clone(),
                ical_uid: event.ical_uid.clone(),
                series_master_id: event.series_master_id.clone(),
                occurrence_start: event.series.then_some(event.start),
            };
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

    #[test]
    fn only_the_organizer_edits_one_day_outlook_meetings() {
        assert!(can_edit(&own_meeting(), ME, &plus_one()));
        let invited = CalendarEvent {
            response: ResponseType::Accepted,
            organizer_address: Some("mara@example.invalid".into()),
            ..own_meeting()
        };
        assert!(!can_edit(&invited, ME, &plus_one()));
        let google = CalendarEvent {
            source: CalendarSource::Google,
            ..own_meeting()
        };
        assert!(!can_edit(&google, ME, &plus_one()));
        let all_day = CalendarEvent {
            all_day: true,
            ..own_meeting()
        };
        assert!(!can_edit(&all_day, ME, &plus_one()));
        let overnight = CalendarEvent {
            end: Utc.with_ymd_and_hms(2026, 12, 15, 9, 0, 0).unwrap(),
            ..own_meeting()
        };
        assert!(!can_edit(&overnight, ME, &plus_one()));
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
    fn a_personal_event_without_an_organizer_is_the_users_own() {
        let reminder = CalendarEvent {
            response: ResponseType::NotResponded,
            organizer_name: None,
            organizer_address: None,
            attendees: Vec::new(),
            ..own_meeting()
        };
        assert!(can_edit(&reminder, ME, &plus_one()));
        assert!(can_drag(&reminder, ME, &plus_one()));
        let from_someone = CalendarEvent {
            organizer_name: Some("Mara Lindqvist".into()),
            ..reminder.clone()
        };
        assert!(!can_edit(&from_someone, ME, &plus_one()));
        let own_address = CalendarEvent {
            organizer_address: Some("Me@Example.invalid".into()),
            ..from_someone
        };
        assert!(can_edit(&own_address, ME, &plus_one()));
        // Without a known own address no organizer counts as the user.
        assert!(!can_edit(&own_address, "", &plus_one()));
    }

    #[test]
    fn only_events_of_one_calendar_and_day_can_be_dragged() {
        assert!(can_drag(&own_meeting(), ME, &plus_one()));
        let merged = CalendarEvent {
            sources: vec![CalendarSource::Outlook, CalendarSource::Google],
            ..own_meeting()
        };
        assert!(!can_drag(&merged, ME, &plus_one()));
        let until_midnight = CalendarEvent {
            end: Utc.with_ymd_and_hms(2026, 12, 14, 23, 0, 0).unwrap(),
            ..own_meeting()
        };
        assert!(can_drag(&until_midnight, ME, &plus_one()));
        let overnight = CalendarEvent {
            end: Utc.with_ymd_and_hms(2026, 12, 15, 9, 0, 0).unwrap(),
            ..own_meeting()
        };
        assert!(!can_drag(&overnight, ME, &plus_one()));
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
