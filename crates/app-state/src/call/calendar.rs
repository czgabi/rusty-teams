use std::sync::OnceLock;

use chatsvc::CalendarEvent;
use chrono::{DateTime, Utc};
use gpui_kit::Context;

use super::agenda::{AgendaRow, demo_events};
use super::list::HistoryFilter;
use crate::app_state::{AppEvent, AppState, Selection, selection_for};

const NO_MEETING_CHAT_NOTICE: &str = "This meeting chat is not available";
static DEMO_ANCHOR: OnceLock<DateTime<Utc>> = OnceLock::new();
/// How far before its start or after its planned end a joined meeting still counts
/// as that occurrence: people join early and meetings run over.
const OCCURRENCE_SLACK_MINUTES: i64 = 30;

pub(crate) fn demo_anchor() -> DateTime<Utc> {
    *DEMO_ANCHOR.get_or_init(Utc::now)
}

/// Scheduled meetings outside a channel get their own meeting thread; a group chat or a
/// channel thread also hosts Meet now calls, which have no planned end.
const MEETING_THREAD_PREFIX: &str = "19:meeting_";

/// The planned end of the scheduled meeting joined on `thread_id` at `joined_at`: the
/// occurrence whose slot holds the join time, with slack for joining early or late.
/// Matching on the join time keeps one answer for the whole call, so a meeting that
/// runs over keeps showing when it was planned to end. `None` for calls on a chat or
/// channel thread (Meet now there has no calendar slot of its own), for ad-hoc
/// meetings, and when two occurrences fit equally well with different ends.
pub fn planned_meeting_end<'a>(
    events: impl IntoIterator<Item = &'a CalendarEvent>,
    thread_id: &str,
    joined_at: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if !thread_id.starts_with(MEETING_THREAD_PREFIX) {
        return None;
    }
    let slack = chrono::Duration::minutes(OCCURRENCE_SLACK_MINUTES);
    let distance = |event: &CalendarEvent| {
        if joined_at < event.start {
            event.start - joined_at
        } else if joined_at > event.end {
            joined_at - event.end
        } else {
            chrono::Duration::zero()
        }
    };
    let candidates: Vec<(chrono::Duration, DateTime<Utc>)> = events
        .into_iter()
        .filter(|event| event.thread_id.as_deref() == Some(thread_id))
        .filter(|event| !event.cancelled && !event.all_day && event.end > event.start)
        .map(|event| (distance(event), event.end))
        .filter(|(distance, _)| *distance <= slack)
        .collect();
    let nearest = candidates.iter().map(|(distance, _)| *distance).min()?;
    let mut ends = candidates
        .iter()
        .filter(|(distance, _)| *distance == nearest)
        .map(|(_, end)| *end);
    let end = ends.next()?;
    ends.all(|other| other == end).then_some(end)
}

impl AppState {
    /// When the scheduled meeting in the running call is planned to end. The occurrence
    /// is the one the call joined, found by the time the call connected.
    pub fn call_planned_end(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let call = self.call.as_ref()?;
        if call.model.kind != crate::call::CallKind::Meeting {
            return None;
        }
        let thread_id = &call.meeting_target.as_ref()?.thread_id;
        let in_call = call
            .model
            .elapsed(std::time::Instant::now())
            .and_then(|elapsed| chrono::Duration::from_std(elapsed).ok())
            .unwrap_or_else(chrono::Duration::zero);
        planned_meeting_end(
            self.calendar_events
                .iter()
                .chain(self.calendar_week.events.iter()),
            thread_id,
            now - in_call,
        )
    }

    pub fn apply_calendar(&mut self, events: Vec<CalendarEvent>, cx: &mut Context<Self>) {
        // Agenda / reminders poll — must not replace calendar_week.events.
        // That window is only ~today+7d; overwriting wiped earlier days in the
        // visible week/month and made entries "vanish" after delete or poll.
        if self.calendar_events == events {
            return;
        }
        self.calendar_events = events;
        self.calls_list.invalidate();
        cx.emit(AppEvent::CallHistory);
        cx.notify();
    }

    pub fn refresh_calendar(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo {
            let mut events = demo_events(demo_anchor());
            events.extend(self.demo_meetings.iter().cloned());
            crate::demo::add_organizer_addresses(&mut events);
            events.sort_by_key(|event| (event.start, event.end));
            self.apply_calendar(events, cx);
            if self.calendar_week.start.is_some() {
                self.load_calendar_week(cx);
            }
            return;
        }
        if let Some(nudge) = &self.calendar_nudge {
            let _ = nudge.send(());
        }
        // Visible grid SoT is load_calendar_week (full span + Google merge).
        if self.calendar_week.start.is_some() {
            self.load_calendar_week(cx);
        }
    }

    pub fn rebuild_calls_list(&mut self, cx: &mut Context<Self>) {
        let now = Utc::now();
        self.calls_list.rebuild(
            &self.call_history,
            &self.sidebar.chats,
            now,
            app_base::format::Zone::Local,
        );
        cx.emit(AppEvent::CallHistory);
        cx.notify();
    }

    pub fn set_call_history_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        self.calls_list.set_filter(filter);
        self.rebuild_calls_list(cx);
    }

    pub fn join_agenda_row(&mut self, row: &AgendaRow, cx: &mut Context<Self>) {
        self.join_calendar_meeting(row.join_url.as_deref(), &row.subject, cx);
    }

    pub fn join_calendar_meeting(
        &mut self,
        join_url: Option<&str>,
        subject: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(url) = join_url {
            self.join_meeting_link(url, cx);
            if let Some(pending) = self.prejoin.as_mut() {
                pending.join.title = subject.to_owned();
            }
        }
    }

    pub fn open_agenda_chat(&mut self, row: &AgendaRow, cx: &mut Context<Self>) {
        self.open_meeting_chat(row.thread_id.as_deref(), cx);
    }

    pub fn open_meeting_chat(&mut self, thread_id: Option<&str>, cx: &mut Context<Self>) {
        let Some(thread_id) = thread_id else {
            return;
        };
        match selection_for(&self.sidebar, thread_id) {
            Some(selection @ Selection::Chat(_)) => self.select(selection, cx),
            _ => self.raise_notice(NO_MEETING_CHAT_NOTICE.to_owned(), None, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const THREAD: &str = "19:meeting_abc@thread.v2";

    fn at(hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, hour, minute, 0).unwrap()
    }

    fn slot(start: DateTime<Utc>, end: DateTime<Utc>) -> CalendarEvent {
        CalendarEvent {
            object_id: format!("{start}"),
            start,
            end,
            thread_id: Some(THREAD.into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_joined_meeting_shows_its_planned_end() {
        let events = [slot(at(15, 0), at(15, 30))];
        assert_eq!(
            planned_meeting_end(&events, THREAD, at(15, 10)),
            Some(at(15, 30))
        );
        // Joined early, and joined while it ran over.
        assert_eq!(
            planned_meeting_end(&events, THREAD, at(14, 45)),
            Some(at(15, 30))
        );
        assert_eq!(
            planned_meeting_end(&events, THREAD, at(15, 50)),
            Some(at(15, 30))
        );
    }

    #[test]
    fn calls_without_a_matching_slot_have_no_planned_end() {
        let events = [slot(at(15, 0), at(15, 30))];
        assert_eq!(
            planned_meeting_end(&events, "19:meeting_other@thread.v2", at(15, 10)),
            None
        );
        assert_eq!(planned_meeting_end(&events, THREAD, at(17, 0)), None);
        assert_eq!(planned_meeting_end(&events, THREAD, at(13, 0)), None);
        let cancelled = [CalendarEvent {
            cancelled: true,
            ..slot(at(15, 0), at(15, 30))
        }];
        assert_eq!(planned_meeting_end(&cancelled, THREAD, at(15, 10)), None);
        let all_day = [CalendarEvent {
            all_day: true,
            ..slot(at(0, 0), at(23, 59))
        }];
        assert_eq!(planned_meeting_end(&all_day, THREAD, at(15, 10)), None);
    }

    /// Meet now in a channel or group chat runs on that thread, which can also carry a
    /// scheduled meeting; it has no planned end of its own.
    #[test]
    fn meet_now_on_a_chat_or_channel_thread_has_no_planned_end() {
        for thread in ["19:abc@thread.tacv2", "19:group@thread.v2"] {
            let events = [CalendarEvent {
                thread_id: Some(thread.into()),
                ..slot(at(15, 0), at(15, 30))
            }];
            assert_eq!(planned_meeting_end(&events, thread, at(15, 10)), None);
        }
    }

    #[test]
    fn a_series_picks_the_occurrence_that_was_joined() {
        let events = [
            slot(at(9, 0), at(9, 30)),
            slot(at(15, 0), at(16, 0)),
            slot(at(16, 0), at(16, 30)),
        ];
        assert_eq!(
            planned_meeting_end(&events, THREAD, at(15, 40)),
            Some(at(16, 0))
        );
        assert_eq!(
            planned_meeting_end(&events, THREAD, at(16, 10)),
            Some(at(16, 30))
        );
    }

    /// Two slots that fit the join time equally well but end differently give no
    /// answer rather than a guess; duplicates with the same end still give one.
    #[test]
    fn a_tie_with_different_ends_shows_nothing() {
        let tie = [slot(at(15, 0), at(15, 30)), slot(at(15, 0), at(16, 0))];
        assert_eq!(planned_meeting_end(&tie, THREAD, at(15, 10)), None);
        let duplicates = [slot(at(15, 0), at(15, 30)), slot(at(15, 0), at(15, 30))];
        assert_eq!(
            planned_meeting_end(&duplicates, THREAD, at(15, 10)),
            Some(at(15, 30))
        );
    }
}
