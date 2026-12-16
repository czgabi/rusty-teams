//! A new time for an existing Outlook event, picked by dragging it on the hour grid.

use chatsvc::{CalendarEvent, SaveError, ShowAs};
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use gpui_kit::Context;
use tokio::sync::oneshot;

use super::meeting_edit::{EditScope, LoadedEdit};
use super::schedule::MeetingDraft;
use crate::app_state::AppState;

/// Why a change was not saved, in the user's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFailure {
    pub message: String,
    /// The same request may be sent again.
    pub retry: bool,
}

impl From<String> for SaveFailure {
    fn from(message: String) -> Self {
        SaveFailure {
            message,
            retry: true,
        }
    }
}

impl From<SaveError> for SaveFailure {
    fn from(error: SaveError) -> Self {
        let retry = !matches!(
            error,
            SaveError::Changed | SaveError::NotOwn | SaveError::Unclear(_)
        );
        if let SaveError::Unclear(reason) = &error {
            crate::diagnostics::record(format!("calendar edit: result unclear: {reason}"));
        }
        SaveFailure {
            message: problem_text(&error),
            retry,
        }
    }
}

pub fn problem_text(error: &SaveError) -> String {
    let key = match error {
        SaveError::Changed => "calls.meeting.err_changed",
        SaveError::NotOwn => "calls.meeting.err_not_own",
        SaveError::AllDay => "calls.meeting.err_all_day",
        SaveError::TimeZone => "calls.meeting.err_time_zone",
        SaveError::OtherDay => "calls.meeting.err_other_day",
        SaveError::ClockChange => "calls.meeting.err_clock_change",
        SaveError::Neighbour => "calls.meeting.err_neighbour",
        SaveError::Unclear(_) => "calls.meeting.err_unclear",
        SaveError::Refused(reason) => {
            return app_base::ui_locale::tr_with(
                "calls.meeting.err_not_saved",
                &[("reason", reason.as_str())],
            );
        }
    };
    app_base::ui_locale::tr(key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventMove {
    pub old: (DateTime<Utc>, DateTime<Utc>),
    pub new: (DateTime<Utc>, DateTime<Utc>),
}

/// Why the whole series cannot take this change. Its events share a time of day, so there is no
/// such thing as "the series, on the day this one was dragged to".
pub fn series_move_problem(change: &EventMove, zone: &impl TimeZone) -> Option<SaveError> {
    let wall = |moment: DateTime<Utc>| moment.with_timezone(zone).naive_local();
    let (old_start, new_start) = (wall(change.old.0), wall(change.new.0));
    if old_start.date() != new_start.date() {
        return Some(SaveError::OtherDay);
    }
    let same_shift = new_start - old_start == change.new.0 - change.old.0
        && wall(change.new.1) - wall(change.old.1) == change.new.1 - change.old.1
        // A night with a switch in it is longer or shorter than the others.
        && wall(change.new.1) - new_start == change.new.1 - change.new.0;
    (!same_shift).then_some(SaveError::ClockChange)
}

/// "Tue, 15 Dec · 08:30 - 09:00" in local time.
pub fn move_label(start: DateTime<Utc>, end: DateTime<Utc>) -> String {
    let day = start.with_timezone(&Local).date_naive();
    format!(
        "{} · {}",
        app_base::format::weekday_date_label(day),
        clock_range(start, end)
    )
}

/// "08:30 - 09:00" in local time.
pub fn clock_range(start: DateTime<Utc>, end: DateTime<Utc>) -> String {
    let clock = app_base::format::clock_format();
    format!(
        "{} - {}",
        start.with_timezone(&Local).format(clock),
        end.with_timezone(&Local).format(clock)
    )
}

/// A saved change, applied to the events already on screen until the reload brings them in.
#[derive(Debug, Clone)]
pub struct EventChange {
    target: ChangeTarget,
    shift: Duration,
    length: Duration,
    content: Option<ChangedContent>,
}

#[derive(Debug, Clone)]
enum ChangeTarget {
    /// One event, while it is still at its old time: a reload may bring the new one first.
    Event { id: String, start: DateTime<Utc> },
    /// The events of a series at its old time of day; ones moved on their own are left alone.
    Series { master_id: String, time: NaiveTime },
}

#[derive(Debug, Clone)]
struct ChangedContent {
    subject: String,
    details: String,
    show_as: ShowAs,
}

impl EventChange {
    pub fn of_event(event_id: &str, change: &EventMove) -> Self {
        let (id, start) = (event_id.to_owned(), change.old.0);
        Self::new(ChangeTarget::Event { id, start }, change)
    }

    pub fn of_series(master_id: &str, change: &EventMove) -> Self {
        let time = change.old.0.with_timezone(&Local).time();
        let master_id = master_id.to_owned();
        Self::new(ChangeTarget::Series { master_id, time }, change)
    }

    fn new(target: ChangeTarget, change: &EventMove) -> Self {
        EventChange {
            target,
            shift: change.new.0 - change.old.0,
            length: change.new.1 - change.new.0,
            content: None,
        }
    }

    pub fn with_content(mut self, draft: &MeetingDraft) -> Self {
        self.content = Some(ChangedContent {
            subject: draft.subject.clone(),
            details: draft.details.clone(),
            show_as: draft.show_as,
        });
        self
    }

    fn concerns(&self, event: &CalendarEvent) -> bool {
        match &self.target {
            ChangeTarget::Event { id, start } => event.object_id == *id && event.start == *start,
            ChangeTarget::Series { master_id, time } => {
                event.series_master_id.as_ref() == Some(master_id)
                    && event.start.with_timezone(&Local).time() == *time
            }
        }
    }

    fn apply(&self, event: &mut CalendarEvent) {
        event.start += self.shift;
        event.end = event.start + self.length;
        if let Some(content) = &self.content {
            event.subject = content.subject.clone();
            event.show_as = content.show_as;
            event.body_html = Some(format!("<div>{}</div>", content.details));
        }
    }
}

pub(crate) fn apply_all(changes: &[EventChange], events: &mut [CalendarEvent]) {
    for change in changes {
        for event in events.iter_mut().filter(|event| change.concerns(event)) {
            change.apply(event);
        }
    }
}

impl AppState {
    /// Shows a saved change at once. The server's list can lag behind the write.
    fn show_event_change(&mut self, change: EventChange, cx: &mut Context<Self>) {
        let change = std::slice::from_ref(&change);
        apply_all(change, &mut self.calendar_week.events);
        apply_all(change, &mut self.calendar_events);
        self.meeting_toasts.recheck();
        self.calls_list.invalidate();
        self.save_calendar_cache();
        cx.emit(crate::app_state::AppEvent::CallHistory);
        cx.notify();
    }

    /// Demo edits are kept and put on again whenever the demo events are built.
    pub(super) fn keep_demo_change(&mut self, change: EventChange, cx: &mut Context<Self>) {
        self.demo_edits.push(change);
        self.refresh_calendar(cx);
    }

    /// Saves the time `loaded` was dragged to, for it alone or for its whole series.
    pub fn change_event_time(
        &mut self,
        loaded: &LoadedEdit,
        scope: EditScope,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), SaveFailure>> {
        let event = &loaded.event.event;
        let change = EventMove {
            old: (event.start, event.end),
            new: (start, end),
        };
        let series = loaded
            .series
            .as_ref()
            .filter(|_| scope == EditScope::WholeSeries);
        let shown = match series {
            Some(series) => EventChange::of_series(&series.event.object_id, &change),
            None => EventChange::of_event(&event.object_id, &change),
        };
        let (sender, receiver) = oneshot::channel();
        let refusal = if scope == EditScope::WholeSeries {
            match series {
                Some(_) => series_move_problem(&change, &Local),
                None => Some(SaveError::Changed),
            }
        } else {
            None
        };
        if let Some(problem) = refusal {
            let _ = sender.send(Err(problem.into()));
            return receiver;
        }
        if self.mode.demo {
            self.keep_demo_change(shown, cx);
            let _ = sender.send(Ok(()));
            return receiver;
        }
        let Some(seen) = loaded.event.seen.clone() else {
            let _ = sender.send(Err(SaveError::Changed.into()));
            return receiver;
        };
        let seen_series = series.and_then(|series| series.seen.clone());
        if series.is_some() && seen_series.is_none() {
            let _ = sender.send(Err(SaveError::Changed.into()));
            return receiver;
        }
        let saved = self.spawn_calendar_write(
            "calls.meeting.err_edit_read_only",
            move |launcher| async move {
                launcher
                    .change_event_time(&seen, seen_series.as_ref(), start, end)
                    .await
                    .map_err(SaveFailure::from)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let outcome = saved
                .await
                .unwrap_or_else(|_| Err(SaveFailure::from(SaveError::Unclear("task lost".into()))));
            if outcome.is_ok() {
                this.update(cx, |state, cx| state.show_event_change(shown, cx))
                    .ok();
            }
            let _ = sender.send(outcome);
        })
        .detach();
        receiver
    }
}

#[cfg(test)]
pub(super) mod tests {
    use chrono::{FixedOffset, NaiveDate};

    use super::*;

    fn utc(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, hour, minute, 0)
            .unwrap()
    }

    fn change(old: DateTime<Utc>, new: DateTime<Utc>, minutes: i64) -> EventMove {
        EventMove {
            old: (old, old + Duration::minutes(15)),
            new: (new, new + Duration::minutes(minutes)),
        }
    }

    fn event(id: &str, start: DateTime<Utc>) -> CalendarEvent {
        CalendarEvent {
            object_id: id.into(),
            start,
            end: start + Duration::minutes(15),
            series: true,
            series_master_id: Some("master".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_series_takes_a_new_time_but_not_another_day() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let longer = change(utc(15, 7, 30), utc(15, 7, 30), 30);
        assert_eq!(series_move_problem(&longer, &zone), None);
        let later = change(utc(15, 7, 30), utc(15, 9, 0), 15);
        assert_eq!(series_move_problem(&later, &zone), None);
        let tomorrow = change(utc(15, 7, 30), utc(16, 7, 30), 15);
        assert_eq!(
            series_move_problem(&tomorrow, &zone),
            Some(SaveError::OtherDay)
        );
        // 23:30 UTC is already the next day in this zone.
        let over_midnight = change(utc(15, 22, 30), utc(15, 23, 30), 15);
        assert_eq!(
            series_move_problem(&over_midnight, &zone),
            Some(SaveError::OtherDay)
        );
    }

    /// Germany's 2026 rules: UTC+2 until the last Sunday in October at 01:00 UTC, then UTC+1.
    #[derive(Debug, Clone, Copy)]
    pub(in crate::call) struct Switching;

    impl TimeZone for Switching {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Switching
        }
        fn offset_from_local_date(&self, date: &NaiveDate) -> chrono::MappedLocalTime<FixedOffset> {
            chrono::MappedLocalTime::Single(
                self.offset_from_utc_datetime(&date.and_time(NaiveTime::MIN)),
            )
        }
        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::MappedLocalTime<FixedOffset> {
            // At 03:00 summer time the clocks go back to 02:00.
            let hours_into_the_day = *local
                - NaiveDate::from_ymd_opt(2026, 10, 25)
                    .unwrap()
                    .and_time(NaiveTime::MIN);
            let offset = |hours: i32| FixedOffset::east_opt(hours * 3600).unwrap();
            if hours_into_the_day < Duration::hours(2) {
                chrono::MappedLocalTime::Single(offset(2))
            } else if hours_into_the_day < Duration::hours(3) {
                chrono::MappedLocalTime::Ambiguous(offset(2), offset(1))
            } else {
                chrono::MappedLocalTime::Single(offset(1))
            }
        }
        fn offset_from_utc_date(&self, date: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&date.and_time(NaiveTime::MIN))
        }
        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> FixedOffset {
            let switch = NaiveDate::from_ymd_opt(2026, 10, 25)
                .unwrap()
                .and_hms_opt(1, 0, 0)
                .unwrap();
            let hours = if *utc < switch { 2 } else { 1 };
            FixedOffset::east_opt(hours * 3600).unwrap()
        }
    }

    #[test]
    fn a_move_across_the_clock_change_is_not_offered_for_the_series() {
        let at = |hour: u32| Utc.with_ymd_and_hms(2026, 10, 25, hour, 0, 0).unwrap();
        assert_eq!(
            series_move_problem(&change(at(0), at(3), 15), &Switching),
            Some(SaveError::ClockChange)
        );
        assert_eq!(
            series_move_problem(&change(at(6), at(8), 15), &Switching),
            None
        );
        // Over the switch the night is an hour longer than its clock times say.
        let evening = Utc.with_ymd_and_hms(2026, 10, 24, 20, 0, 0).unwrap();
        let night = EventMove {
            old: (evening, at(5)),
            new: (evening - Duration::hours(1), at(5)),
        };
        assert_eq!(
            series_move_problem(&night, &Switching),
            Some(SaveError::ClockChange)
        );
    }

    #[test]
    fn a_changed_occurrence_leaves_the_others() {
        let mut events = [event("a", utc(14, 7, 30)), event("b", utc(15, 7, 30))];
        let longer = change(utc(15, 7, 30), utc(15, 7, 30), 30);
        apply_all(&[EventChange::of_event("b", &longer)], &mut events);
        assert_eq!(events[0].end, utc(14, 7, 45));
        assert_eq!(events[1].end, utc(15, 8, 0));
    }

    #[test]
    fn a_changed_series_moves_its_events_except_those_at_another_time() {
        let mut events = [
            event("a", utc(14, 7, 30)),
            event("b", utc(15, 7, 30)),
            event("moved", utc(16, 10, 0)),
            CalendarEvent {
                series_master_id: None,
                ..event("other", utc(17, 7, 30))
            },
        ];
        let later = change(utc(15, 7, 30), utc(15, 9, 0), 30);
        apply_all(&[EventChange::of_series("master", &later)], &mut events);
        assert_eq!(
            (events[0].start, events[0].end),
            (utc(14, 9, 0), utc(14, 9, 30))
        );
        assert_eq!(
            (events[1].start, events[1].end),
            (utc(15, 9, 0), utc(15, 9, 30))
        );
        assert_eq!(events[2].start, utc(16, 10, 0));
        assert_eq!(events[3].start, utc(17, 7, 30));
    }

    #[test]
    fn only_a_clear_refusal_may_be_sent_again() {
        assert!(SaveFailure::from(SaveError::Refused("denied".into())).retry);
        for error in [
            SaveError::Changed,
            SaveError::NotOwn,
            SaveError::Unclear("HTTP 504".into()),
        ] {
            assert!(!SaveFailure::from(error).retry);
        }
    }
}
