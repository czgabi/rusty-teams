use chatsvc::{Attendee, CalendarEvent, Repeat, Reply, ResponseType, ShowAs};
use chrono::{
    DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc,
};
use std::future::Future;
use std::sync::Arc;

use gpui_kit::Context;
use tokio::sync::oneshot;

use super::agenda::demo_join_url;
use super::event_change::SaveFailure;
use super::launcher::CallLauncher;
use crate::app_state::AppState;
use crate::runtime;

const AGENDA_KEYS: [&str; 4] = ["body", "bodyContent", "bodyContentType", "bodyPreview"];
const HALF_HOUR_MINUTES: i64 = 30;
/// Length of a new meeting when nothing else sets it (Teams: 30 minutes).
pub const DEFAULT_LENGTH_MINUTES: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitee {
    pub user_id: String,
    pub name: String,
    pub mail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingDraft {
    pub subject: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub local_start: NaiveDateTime,
    pub local_end: NaiveDateTime,
    pub time_zone_name: Option<String>,
    pub repeat: Repeat,
    pub details: String,
    pub show_as: ShowAs,
    pub people: Vec<Invitee>,
}

pub fn default_window(now: DateTime<Utc>, zone: &impl TimeZone) -> (NaiveDateTime, NaiveDateTime) {
    let local = now.with_timezone(zone).naive_local();
    let past_half_hour = i64::from(local.minute()) % HALF_HOUR_MINUTES;
    let start = local
        .with_second(0)
        .and_then(|time| time.with_nanosecond(0))
        .unwrap_or(local)
        - Duration::minutes(past_half_hour)
        + Duration::minutes(HALF_HOUR_MINUTES);
    (start, start + Duration::minutes(DEFAULT_LENGTH_MINUTES))
}

/// Every moment `local` can mean: two in an hour that a clock change repeats, none in one it skips.
fn moments(zone: &impl TimeZone, local: NaiveDateTime) -> Vec<DateTime<Utc>> {
    let utc = |moment: DateTime<_>| moment.with_timezone(&Utc);
    match zone.from_local_datetime(&local) {
        LocalResult::None => Vec::new(),
        LocalResult::Single(moment) => vec![utc(moment)],
        LocalResult::Ambiguous(first, second) => vec![utc(first), utc(second)],
    }
}

/// The moment `local` means. One the user left alone stays exactly what it was, as the form knows
/// only hours and minutes. In a repeated hour it stays on the side `original` was on, else it is
/// the first.
fn moment_of(
    zone: &impl TimeZone,
    local: NaiveDateTime,
    original: Option<(NaiveDateTime, DateTime<Utc>)>,
) -> Option<(NaiveDateTime, DateTime<Utc>)> {
    let minute = |time: NaiveDateTime| (time.date(), time.hour(), time.minute());
    if let Some(untouched) = original.filter(|(shown, _)| minute(*shown) == minute(local)) {
        return Some(untouched);
    }
    let found = moments(zone, local);
    let side = original
        .map(|(shown, was)| (moments(zone, shown), was))
        .filter(|(both, _)| both.len() == 2)
        .and_then(|(both, was)| both.iter().position(|moment| *moment == was))
        .unwrap_or(0);
    let moment = found.get(side).or(found.first())?;
    Some((local, *moment))
}

#[derive(Debug, Clone)]
pub struct FormValues {
    pub subject: String,
    pub date: Option<NaiveDate>,
    pub start: NaiveTime,
    /// None: the day it starts on.
    pub end_date: Option<NaiveDate>,
    pub end: NaiveTime,
    pub repeat: Repeat,
    pub details: String,
    pub show_as: ShowAs,
    pub people: Vec<Invitee>,
}

/// `original` is the meeting the form was opened with, None for a new one.
pub fn draft_from_form(
    values: FormValues,
    original: Option<&MeetingDraft>,
    zone: &impl TimeZone,
    time_zone_name: Option<String>,
) -> Result<MeetingDraft, String> {
    let subject = values.subject.trim();
    if subject.is_empty() {
        return Err(app_base::ui_locale::tr("calls.meeting.err_title"));
    }
    let date = values
        .date
        .ok_or_else(|| app_base::ui_locale::tr("calls.meeting.err_date"))?;
    let end_date = values.end_date.unwrap_or(date);
    let (local_start, start) = moment_of(
        zone,
        date.and_time(values.start),
        original.map(|original| (original.local_start, original.start)),
    )
    .ok_or_else(|| app_base::ui_locale::tr("calls.meeting.err_start"))?;
    let (local_end, mut end) = moment_of(
        zone,
        end_date.and_time(values.end),
        original.map(|original| (original.local_end, original.end)),
    )
    .ok_or_else(|| app_base::ui_locale::tr("calls.meeting.err_end"))?;
    let end_untouched = original.is_some_and(|original| end == original.end);
    let untouched = end_untouched && original.is_some_and(|original| start == original.start);
    if !end_untouched && moments(zone, local_start).len() == 2 {
        // Both in the repeated hour: 02:45 to 02:50 is five minutes, not an hour and five.
        let next = moments(zone, local_end)
            .into_iter()
            .find(|moment| *moment > start);
        end = next.unwrap_or(end);
    }
    // The clock decides for a new time, else the repeated hour would turn 02:30 - 02:30 into an hour.
    if end <= start || (!untouched && local_end <= local_start) {
        return Err(app_base::ui_locale::tr("calls.meeting.err_order"));
    }
    Ok(MeetingDraft {
        subject: subject.to_owned(),
        start,
        end,
        local_start,
        local_end,
        time_zone_name,
        repeat: values.repeat,
        details: values.details.trim().to_owned(),
        show_as: values.show_as,
        people: values.people,
    })
}

pub fn attendee_for(invitee: &Invitee, looked_up: Option<String>) -> Result<Attendee, String> {
    let address = invitee.mail.clone().or(looked_up).ok_or_else(|| {
        app_base::ui_locale::tr_with(
            "calls.meeting.err_no_email",
            &[("name", invitee.name.as_str())],
        )
    })?;
    Ok(Attendee {
        name: invitee.name.clone(),
        address,
    })
}

pub fn response_for(reply: Reply) -> ResponseType {
    match reply {
        Reply::Accept => ResponseType::Accepted,
        Reply::Tentative => ResponseType::Tentative,
        Reply::Decline => ResponseType::Declined,
    }
}

fn demo_event(draft: &MeetingDraft, serial: u64) -> CalendarEvent {
    CalendarEvent {
        object_id: format!("demo-new-{serial}"),
        subject: draft.subject.clone(),
        start: draft.start,
        end: draft.end,
        all_day: false,
        cancelled: false,
        online: true,
        join_url: Some(demo_join_url("demo-new")),
        thread_id: None,
        organizer_name: Some(app_base::ui_locale::tr("common.you")),
        organizer_address: None,
        ical_uid: None,
        show_as: draft.show_as,
        dial_in: None,
        response: ResponseType::Organizer,
        ..Default::default()
    }
}

impl AppState {
    pub fn load_own_time_zone(&mut self, cx: &mut Context<Self>) {
        if self.own_time_zone.is_some() || self.own_time_zone_requested || self.own_email.is_empty()
        {
            return;
        }
        let Some(launcher) = self.call_launcher.clone() else {
            return;
        };
        self.own_time_zone_requested = true;
        let mail = self.own_email.clone();
        let looked_up = runtime::spawn(async move { launcher.time_zone_name(&mail).await });
        cx.spawn(async move |this, cx| {
            let time_zone_name = looked_up.await.ok().flatten();
            this.update(cx, |state, _| {
                state.own_time_zone_requested = time_zone_name.is_some();
                state.own_time_zone = time_zone_name;
            })
            .ok();
        })
        .detach();
    }

    pub fn create_meeting(
        &mut self,
        draft: MeetingDraft,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), SaveFailure>> {
        let (sender, receiver) = oneshot::channel();
        if self.mode.demo {
            let event = demo_event(&draft, self.demo_meetings.len() as u64 + 1);
            self.demo_meetings.push(event);
            self.refresh_calendar(cx);
            let _ = sender.send(Ok(()));
            return receiver;
        }
        let accounts = store::load_calendar_accounts(&self.store);
        let (teams_account, store) = (self.account.clone(), self.store.clone());
        self.spawn_calendar_write(
            "calls.meeting.err_read_only",
            move |launcher| async move {
                super::meeting_create::create_across_targets(
                    launcher,
                    draft,
                    accounts,
                    teams_account,
                    store,
                )
                .await
                .map(|_| ())
                .map_err(SaveFailure::from)
            },
            cx,
        )
    }

    /// Runs a calendar write for a signed-in, writable account (`read_only_key` names the locale
    /// message for read-only mode). The calendar reloads afterwards even when the write failed:
    /// the event may have changed elsewhere, or the change may have arrived after all.
    pub(super) fn spawn_calendar_write<Write, Done>(
        &mut self,
        read_only_key: &str,
        write: Write,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), SaveFailure>>
    where
        Write: FnOnce(Arc<CallLauncher>) -> Done,
        Done: Future<Output = Result<(), SaveFailure>> + Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        if self.mode.read_only {
            let _ = sender.send(Err(app_base::ui_locale::tr(read_only_key).into()));
            return receiver;
        }
        let Some(launcher) = self.call_launcher.clone() else {
            let _ = sender.send(Err(
                app_base::ui_locale::tr("calls.notice.not_connected").into()
            ));
            return receiver;
        };
        let written = runtime::spawn(write(launcher));
        cx.spawn(async move |this, cx| {
            let outcome = written.await.unwrap_or_else(|_| {
                Err(chatsvc::SaveError::Unclear("task lost".to_owned()).into())
            });
            this.update(cx, |state, cx| state.refresh_calendar(cx)).ok();
            let _ = sender.send(outcome);
        })
        .detach();
        receiver
    }

    pub fn toggle_rsvp_send_response(&mut self, cx: &mut Context<Self>) {
        self.rsvp_send_response = !self.rsvp_send_response;
        cx.notify();
    }

    fn set_event_response(&mut self, event_id: &str, response: ResponseType) {
        for event in self
            .calendar_events
            .iter_mut()
            .chain(self.calendar_week.events.iter_mut())
            .filter(|event| event.object_id == event_id)
        {
            event.response = response;
        }
        self.meeting_toasts.recheck();
        self.calls_list.invalidate();
        self.save_calendar_cache();
    }

    fn remove_calendar_event(&mut self, event_id: &str) -> Option<CalendarEvent> {
        let mut removed = None;
        if let Some(index) = self
            .calendar_week
            .events
            .iter()
            .position(|event| event.object_id == event_id)
        {
            removed = Some(self.calendar_week.events.remove(index));
        }
        if let Some(index) = self
            .calendar_events
            .iter()
            .position(|event| event.object_id == event_id)
        {
            let event = self.calendar_events.remove(index);
            if removed.is_none() {
                removed = Some(event);
            }
        }
        self.meeting_toasts.recheck();
        self.calls_list.invalidate();
        self.save_calendar_cache();
        removed
    }

    fn restore_calendar_event(&mut self, event: CalendarEvent) {
        if !self
            .calendar_week
            .events
            .iter()
            .any(|existing| existing.object_id == event.object_id)
        {
            self.calendar_week.events.push(event.clone());
            self.calendar_week
                .events
                .sort_by_key(|item| (item.start, item.end));
            self.save_calendar_cache();
        }
        if !self
            .calendar_events
            .iter()
            .any(|existing| existing.object_id == event.object_id)
        {
            self.calendar_events.push(event);
            self.calendar_events
                .sort_by_key(|item| (item.start, item.end));
        }
        self.meeting_toasts.recheck();
        self.calls_list.invalidate();
    }

    pub fn delete_calendar_event(&mut self, event_key: &str, cx: &mut Context<Self>) {
        if self.mode.read_only {
            self.raise_notice(app_base::ui_locale::tr("calls.notice.read_only"), None, cx);
            return;
        }
        let Some(event) = self
            .calendar_events
            .iter()
            .chain(&self.calendar_week.events)
            .find(|event| event.object_id == event_key)
            .cloned()
        else {
            return;
        };
        let snapshot = event.clone();
        let event_id = event.object_id.clone();
        let wanted = super::meeting_edit::wanted_event(&event);
        let source = event.source;
        let account_id = event.account_id.clone();
        let calendar_id = event.calendar_id.clone();
        let series = event.series;
        let occurrence_start = event.start;
        self.remove_calendar_event(&event_id);
        cx.emit(crate::app_state::AppEvent::CallHistory);
        cx.notify();
        let launcher = self.call_launcher.clone().filter(|_| !self.mode.demo);
        let Some(launcher) = launcher else {
            return;
        };
        let send_updates = self.rsvp_send_response;
        let store = self.store.clone();
        let teams_account = self.account.clone();
        let deleted = runtime::spawn({
            let event_id = event_id.clone();
            async move {
                match source {
                    chatsvc::CalendarSource::Outlook => {
                        launcher.delete_calendar_event(&wanted).await
                    }
                    chatsvc::CalendarSource::Google => {
                        let mut accounts = store::load_calendar_accounts(&store);
                        let account =
                            account_id.ok_or_else(|| "Google account missing".to_owned())?;
                        let calendar = calendar_id.unwrap_or_else(|| "primary".to_owned());
                        let result = crate::google_calendar_sync::delete_google_event(
                            &teams_account,
                            &store,
                            &mut accounts,
                            &account,
                            &calendar,
                            &event_id,
                            send_updates,
                        )
                        .await;
                        let _ = store::save_calendar_accounts(&store, &accounts);
                        result.map_err(|error| crate::google_calendar_sync::localize_error(&error))
                    }
                    chatsvc::CalendarSource::CalDav => {
                        let mut accounts = store::load_calendar_accounts(&store);
                        let account =
                            account_id.ok_or_else(|| "CalDAV account missing".to_owned())?;
                        let result = crate::caldav_sync::delete_caldav_event(
                            &mut accounts,
                            &account,
                            &event_id,
                            series,
                            occurrence_start,
                        )
                        .await;
                        let _ = store::save_calendar_accounts(&store, &accounts);
                        result
                    }
                    chatsvc::CalendarSource::Ics => {
                        Err(app_base::ui_locale::tr("calls.meeting.err_ics_delete"))
                    }
                    chatsvc::CalendarSource::OutlookOther => Err(app_base::ui_locale::tr(
                        "calls.meeting.err_other_outlook_delete",
                    )),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let ok = deleted.await.is_ok_and(|result| result.is_ok());
            this.update(cx, |state, cx| {
                if ok {
                    // refresh_calendar nudges agenda poll + reloads the week grid.
                    state.refresh_calendar(cx);
                    return;
                }
                state.restore_calendar_event(snapshot);
                cx.emit(crate::app_state::AppEvent::CallHistory);
                state.raise_notice(
                    app_base::ui_locale::tr("calls.notice.delete_failed"),
                    None,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    pub fn request_calendar_event_peek(&mut self, event: CalendarEvent, cx: &mut Context<Self>) {
        self.calendar_event_peek_request = Some(event);
        cx.emit(crate::app_state::AppEvent::CalendarEventPeek);
        cx.notify();
    }

    pub fn take_calendar_event_peek_request(&mut self) -> Option<CalendarEvent> {
        self.calendar_event_peek_request.take()
    }

    pub fn apply_calendar_event_details(
        &mut self,
        event_key: &str,
        details: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        for event in self
            .calendar_week
            .events
            .iter_mut()
            .chain(self.calendar_events.iter_mut())
        {
            if event.object_id == event_key {
                chatsvc::apply_event_details(event, details);
            }
        }
        self.meeting_toasts.recheck();
        cx.emit(crate::app_state::AppEvent::CallHistory);
        cx.notify();
    }

    pub fn enrich_calendar_event(&mut self, event_key: &str, cx: &mut Context<Self>) {
        let Some(event) = self
            .calendar_events
            .iter()
            .chain(&self.calendar_week.events)
            .find(|event| event.object_id == event_key)
            .cloned()
        else {
            return;
        };
        if event.source != chatsvc::CalendarSource::Outlook {
            return;
        }
        let launcher = self.call_launcher.clone().filter(|_| !self.mode.demo);
        let Some(launcher) = launcher else {
            return;
        };
        let (event_id, ical_uid) = (event.object_id.clone(), event.ical_uid.clone());
        let fetched = runtime::spawn({
            let event_id = event_id.clone();
            async move {
                launcher
                    .calendar_event_details(&event_id, ical_uid.as_deref())
                    .await
            }
        });
        cx.spawn(async move |this, cx| {
            let details = match fetched.await {
                Ok(Ok(details)) => details,
                Ok(Err(error)) => {
                    crate::diagnostics::record(format!(
                        "calendar peek: details failed for {event_id}: {error}"
                    ));
                    return;
                }
                Err(_) => {
                    crate::diagnostics::record(format!(
                        "calendar peek: details task join failed for {event_id}"
                    ));
                    return;
                }
            };
            let preview_chars = details
                .get("bodyPreview")
                .and_then(|value| value.as_str())
                .map(str::len)
                .or_else(|| {
                    details
                        .pointer("/body/content")
                        .and_then(|value| value.as_str())
                        .map(str::len)
                })
                .or_else(|| {
                    details
                        .get("bodyContent")
                        .and_then(|value| value.as_str())
                        .map(str::len)
                })
                .unwrap_or(0);
            crate::diagnostics::record(format!(
                "calendar peek: details ok for {event_id}, preview_chars={preview_chars}"
            ));
            this.update(cx, |state, cx| {
                state.apply_calendar_event_details(&event_id, &details, cx);
            })
            .ok();
            // Series occurrences often ship empty body/bodyPreview; pull the master agenda.
            let master_id = this
                .update(cx, |state, _| {
                    state
                        .calendar_week
                        .events
                        .iter()
                        .chain(state.calendar_events.iter())
                        .find(|event| event.object_id == event_id)
                        .and_then(|event| {
                            event
                                .body_html
                                .is_none()
                                .then(|| event.series_master_id.clone())
                                .flatten()
                        })
                })
                .ok()
                .flatten();
            let Some(master_id) = master_id else {
                return;
            };
            let Some(launcher) = this
                .update(cx, |state, _| state.call_launcher.clone())
                .ok()
                .flatten()
            else {
                return;
            };
            let master =
                runtime::spawn(
                    async move { launcher.calendar_event_details(&master_id, None).await },
                );
            let Ok(Ok(master_details)) = master.await else {
                return;
            };
            let master_agenda: serde_json::Value = AGENDA_KEYS
                .iter()
                .filter_map(|key| Some(((*key).to_owned(), master_details.get(*key)?.clone())))
                .collect::<serde_json::Map<_, _>>()
                .into();
            this.update(cx, |state, cx| {
                state.apply_calendar_event_details(&event_id, &master_agenda, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn respond_to_event(
        &mut self,
        event_key: &str,
        reply: Reply,
        comment: &str,
        cx: &mut Context<Self>,
    ) {
        self.send_event_reply(event_key, false, reply, comment, cx);
    }

    /// Answers the whole series of the occurrence `event_key`. The calendar lists only
    /// occurrences, so the series cannot be found there by its own id.
    pub fn respond_to_series(
        &mut self,
        event_key: &str,
        reply: Reply,
        comment: &str,
        cx: &mut Context<Self>,
    ) {
        self.send_event_reply(event_key, true, reply, comment, cx);
    }

    fn response_failed(&mut self, cx: &mut Context<Self>) {
        self.raise_notice(
            app_base::ui_locale::tr("calls.notice.response_failed"),
            None,
            cx,
        );
    }

    fn send_event_reply(
        &mut self,
        event_key: &str,
        whole_series: bool,
        reply: Reply,
        comment: &str,
        cx: &mut Context<Self>,
    ) {
        if self.mode.read_only {
            self.response_failed(cx);
            return;
        }
        let Some(event) = self
            .calendar_events
            .iter()
            .chain(&self.calendar_week.events)
            .filter(|event| event.object_id == event_key)
            // The two lists can differ in whether the series id is known yet.
            .max_by_key(|event| event.series_master_id.is_some())
        else {
            self.response_failed(cx);
            return;
        };
        let launcher = self.call_launcher.clone();
        let series_id = event.series_master_id.clone().filter(|_| whole_series);
        if launcher.is_none() && !self.mode.demo {
            self.response_failed(cx);
            return;
        }
        let previous = event.response;
        let event_id = event.object_id.clone();
        let wanted = super::meeting_edit::wanted_event(event);
        let source = event.source;
        let account_id = event.account_id.clone();
        let calendar_id = event.calendar_id.clone();
        // After a reply to the series the refresh brings the answer of the other occurrences.
        self.set_event_response(&event_id, response_for(reply));
        cx.emit(crate::app_state::AppEvent::CallHistory);
        cx.notify();
        let Some(launcher) = launcher.filter(|_| !self.mode.demo) else {
            return;
        };
        let send_response = self.rsvp_send_response;
        let comment = comment.to_owned();
        let store = self.store.clone();
        let teams_account = self.account.clone();
        let answered = runtime::spawn({
            let event_id = event_id.clone();
            async move {
                match source {
                    chatsvc::CalendarSource::Outlook if whole_series => {
                        launcher
                            .respond_to_series(&wanted, reply, send_response, &comment)
                            .await
                    }
                    chatsvc::CalendarSource::Outlook => {
                        launcher
                            .respond_to_event(&wanted, reply, send_response, &comment)
                            .await
                    }
                    chatsvc::CalendarSource::Google => {
                        let mut accounts = store::load_calendar_accounts(&store);
                        let account =
                            account_id.ok_or_else(|| "Google account missing".to_owned())?;
                        let calendar = calendar_id.unwrap_or_else(|| "primary".to_owned());
                        let target = if whole_series {
                            series_id
                                .filter(|_| own_google_calendar(&accounts, &account, &calendar))
                                .ok_or_else(|| "not a series of the own calendar".to_owned())?
                        } else {
                            event_id
                        };
                        let result = crate::google_calendar_sync::respond_google_event(
                            &teams_account,
                            &store,
                            &mut accounts,
                            &account,
                            &calendar,
                            &target,
                            reply,
                            send_response,
                        )
                        .await;
                        let _ = store::save_calendar_accounts(&store, &accounts);
                        result.map_err(|error| crate::google_calendar_sync::localize_error(&error))
                    }
                    chatsvc::CalendarSource::CalDav if whole_series => {
                        Err("CalDAV events carry no series id".to_owned())
                    }
                    chatsvc::CalendarSource::CalDav => {
                        let mut accounts = store::load_calendar_accounts(&store);
                        let account =
                            account_id.ok_or_else(|| "CalDAV account missing".to_owned())?;
                        let href = chatsvc::href_from_object_id(&event_id).to_owned();
                        let result = crate::caldav_sync::respond_caldav_event(
                            &mut accounts,
                            &account,
                            &href,
                            reply,
                        )
                        .await
                        .map(|_| ());
                        let _ = store::save_calendar_accounts(&store, &accounts);
                        result
                    }
                    chatsvc::CalendarSource::Ics => {
                        Err(app_base::ui_locale::tr("calls.meeting.err_ics_rsvp"))
                    }
                    chatsvc::CalendarSource::OutlookOther => Err(app_base::ui_locale::tr(
                        "calls.meeting.err_other_outlook_rsvp",
                    )),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let sent = answered.await.is_ok_and(|result| result.is_ok());
            this.update(cx, |state, cx| {
                if sent {
                    state.refresh_calendar(cx);
                    return;
                }
                state.set_event_response(&event_id, previous);
                cx.emit(crate::app_state::AppEvent::CallHistory);
                state.response_failed(cx);
            })
            .ok();
        })
        .detach();
    }
}

/// In a calendar somebody else shared, Google would take the reply as that person's.
fn own_google_calendar(
    accounts: &store::CalendarAccounts,
    account_id: &str,
    calendar_id: &str,
) -> bool {
    calendar_id == "primary"
        || accounts
            .google_accounts
            .iter()
            .filter(|account| account.id == account_id)
            .flat_map(|account| &account.calendars)
            .any(|calendar| calendar.id == calendar_id && calendar.primary)
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::super::event_change::tests::Switching;
    use super::*;

    fn utc(hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 13, hour, minute, second)
            .unwrap()
    }

    fn plus_two() -> FixedOffset {
        FixedOffset::east_opt(2 * 3600).unwrap()
    }

    fn time(hour: u32, minute: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
    }

    fn day() -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2026, 10, 14)
    }

    fn invitee(name: &str, mail: Option<&str>) -> Invitee {
        Invitee {
            user_id: format!("id-{name}"),
            name: name.to_owned(),
            mail: mail.map(str::to_owned),
        }
    }

    fn with_occurrence(
        mode: crate::app_state::Mode,
        cx: &mut gpui_kit::TestAppContext,
    ) -> gpui_kit::Entity<AppState> {
        use gpui_kit::AppContext as _;
        cx.update(gpui_kit::init);
        let store = std::sync::Arc::new(store::Store::open_in_memory().unwrap());
        cx.update(|cx| {
            cx.new(|_| {
                let mut state = AppState::new(store, mode);
                state.calendar_week.events = vec![CalendarEvent {
                    object_id: "occurrence".into(),
                    series: true,
                    series_master_id: Some("master".into()),
                    ..Default::default()
                }];
                state
            })
        })
    }

    #[test]
    fn only_the_primary_google_calendar_of_the_account_is_the_own_one() {
        let calendar = |id: &str, primary: bool| store::GoogleCalendarInfo {
            id: id.into(),
            summary: String::new(),
            selected: true,
            primary,
        };
        let accounts = store::CalendarAccounts {
            google_accounts: vec![store::GoogleAccount {
                id: "g1".into(),
                email: "me@example.invalid".into(),
                calendars: vec![
                    calendar("me@example.invalid", true),
                    calendar("shared@example.invalid", false),
                ],
                tokens: Default::default(),
            }],
            ..Default::default()
        };
        let own = |account: &str, id: &str| own_google_calendar(&accounts, account, id);
        assert!(own("g1", "primary") && own("g1", "me@example.invalid"));
        assert!(!own("g1", "shared@example.invalid"));
        assert!(!own("g2", "me@example.invalid"));
    }

    #[gpui_kit::test]
    fn a_reply_to_a_series_is_found_by_its_occurrence(cx: &mut gpui_kit::TestAppContext) {
        let demo = crate::app_state::Mode {
            demo: true,
            ..Default::default()
        };
        let app = with_occurrence(demo, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.respond_to_series("occurrence", Reply::Accept, "", cx);
                assert_eq!(
                    state.calendar_week.events[0].response,
                    ResponseType::Accepted
                );
                assert!(state.notice.is_none());
            })
        });
    }

    #[gpui_kit::test]
    fn a_reply_that_cannot_be_sent_says_so(cx: &mut gpui_kit::TestAppContext) {
        let app = with_occurrence(Default::default(), cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                let before = state.calendar_week.events[0].response;
                // Not connected, then an id the calendar does not list.
                for key in ["occurrence", "master"] {
                    state.notice = None;
                    state.respond_to_series(key, Reply::Accept, "", cx);
                    assert!(state.notice.is_some(), "{key}");
                }
                assert_eq!(state.calendar_week.events[0].response, before);
            })
        });
    }

    #[test]
    fn the_default_window_starts_at_the_next_half_hour_and_lasts_thirty_minutes() {
        let (start, end) = default_window(utc(8, 12, 40), &plus_two());
        assert_eq!(start.to_string(), "2026-10-13 10:30:00");
        assert_eq!(end.to_string(), "2026-10-13 11:00:00");
        let (start, _) = default_window(utc(8, 40, 0), &plus_two());
        assert_eq!(start.to_string(), "2026-10-13 11:00:00");
    }

    #[test]
    fn a_time_on_the_half_hour_moves_to_the_following_one() {
        let (start, _) = default_window(utc(8, 30, 0), &plus_two());
        assert_eq!(start.to_string(), "2026-10-13 11:00:00");
        let (start, _) = default_window(utc(8, 0, 0), &plus_two());
        assert_eq!(start.to_string(), "2026-10-13 10:30:00");
    }

    #[test]
    fn the_late_evening_default_rolls_into_the_next_day() {
        let (start, end) = default_window(utc(21, 45, 0), &plus_two());
        assert_eq!(start.to_string(), "2026-10-14 00:00:00");
        assert_eq!(end.to_string(), "2026-10-14 00:30:00");
    }

    #[test]
    fn the_form_turns_local_times_into_utc() {
        let draft = draft_from_form(
            FormValues {
                subject: " Planning ".into(),
                date: day(),
                start: time(11, 0),
                end_date: None,
                end: time(11, 30),
                repeat: Repeat::Weekly,
                details: "  Agenda  ".into(),
                show_as: ShowAs::OutOfOffice,
                people: Vec::new(),
            },
            None,
            &plus_two(),
            Some("W. Europe Standard Time".into()),
        )
        .unwrap();
        assert_eq!(draft.subject, "Planning");
        assert_eq!(draft.details, "Agenda");
        assert_eq!(
            draft.start,
            Utc.with_ymd_and_hms(2026, 10, 14, 9, 0, 0).unwrap()
        );
        assert_eq!(
            draft.end,
            Utc.with_ymd_and_hms(2026, 10, 14, 9, 30, 0).unwrap()
        );
        assert_eq!(draft.repeat, Repeat::Weekly);
        assert_eq!(draft.show_as, ShowAs::OutOfOffice);
        assert_eq!(demo_event(&draft, 1).show_as, ShowAs::OutOfOffice);
        assert_eq!(draft.local_start.to_string(), "2026-10-14 11:00:00");
        assert_eq!(draft.local_end.to_string(), "2026-10-14 11:30:00");
        assert_eq!(
            draft.time_zone_name.as_deref(),
            Some("W. Europe Standard Time")
        );
    }

    #[test]
    fn the_form_takes_an_end_on_the_next_day() {
        let values = FormValues {
            subject: "Night shift".into(),
            date: day(),
            start: time(22, 0),
            end_date: day().and_then(|date| date.succ_opt()),
            end: time(2, 0),
            repeat: Repeat::Never,
            details: String::new(),
            show_as: ShowAs::Busy,
            people: Vec::new(),
        };
        let draft = draft_from_form(values, None, &plus_two(), None).unwrap();
        assert_eq!(draft.end - draft.start, Duration::hours(4));
        assert_eq!(draft.local_end.to_string(), "2026-10-15 02:00:00");
    }

    #[test]
    fn the_hour_that_comes_twice_stays_on_the_side_it_was_on() {
        // 25 October in Berlin: 02:00 - 03:00 comes in summer time and again in winter time.
        let night = |hour, minute, second| {
            Utc.with_ymd_and_hms(2026, 10, 25, hour, minute, second)
                .unwrap()
        };
        let draft = |start: DateTime<Utc>, end: DateTime<Utc>| MeetingDraft {
            subject: "Night shift".into(),
            start,
            end,
            local_start: start.with_timezone(&Switching).naive_local(),
            local_end: end.with_timezone(&Switching).naive_local(),
            time_zone_name: None,
            repeat: Repeat::Never,
            details: String::new(),
            show_as: ShowAs::Busy,
            people: Vec::new(),
        };
        let edited = |original: &MeetingDraft, start, end| {
            let values = FormValues {
                subject: "New title".into(),
                date: Some(original.local_start.date()),
                start,
                end_date: Some(original.local_end.date()),
                end,
                repeat: Repeat::Never,
                details: String::new(),
                show_as: ShowAs::Busy,
                people: Vec::new(),
            };
            let draft = draft_from_form(values, Some(original), &Switching, None).unwrap();
            (draft.start, draft.end)
        };
        // Ends at the second 02:00. A new title keeps even its seconds, 02:30 is the second one.
        let late = draft(night(0, 0, 0) - Duration::hours(4), night(1, 0, 59));
        assert_eq!(
            edited(&late, time(22, 0), time(2, 0)),
            (late.start, late.end)
        );
        assert_eq!(
            edited(&late, time(22, 0), time(2, 30)),
            (late.start, night(1, 30, 0))
        );
        // 02:45 to 02:15 is half an hour here.
        let over_the_switch = draft(night(0, 45, 0), night(1, 15, 0));
        assert_eq!(
            edited(&over_the_switch, time(2, 45), time(2, 15)),
            (over_the_switch.start, over_the_switch.end)
        );
        assert_eq!(
            edited(&over_the_switch, time(2, 45), time(2, 50)),
            (night(0, 45, 0), night(0, 50, 0))
        );
        // From 01:30 to the second 02:30, with a start typed at or after the end.
        let into_the_hour = draft(night(0, 0, 0) - Duration::minutes(30), night(1, 30, 0));
        for minute in [30, 45] {
            let values = FormValues {
                subject: "Backwards".into(),
                date: NaiveDate::from_ymd_opt(2026, 10, 25),
                start: time(2, minute),
                end_date: None,
                end: time(2, 30),
                repeat: Repeat::Never,
                details: String::new(),
                show_as: ShowAs::Busy,
                people: Vec::new(),
            };
            assert!(draft_from_form(values, Some(&into_the_hour), &Switching, None).is_err());
        }
        // A meeting of the next day in winter time, moved here, keeps its hour.
        let values = FormValues {
            subject: "Moved".into(),
            date: NaiveDate::from_ymd_opt(2026, 10, 25),
            start: time(1, 30),
            end_date: None,
            end: time(2, 30),
            repeat: Repeat::Never,
            details: String::new(),
            show_as: ShowAs::Busy,
            people: Vec::new(),
        };
        let next_day = draft(
            night(0, 30, 0) + Duration::days(1),
            night(1, 30, 0) + Duration::days(1),
        );
        let moved = draft_from_form(values, Some(&next_day), &Switching, None).unwrap();
        assert_eq!(moved.end - moved.start, Duration::hours(1));
        let backwards = FormValues {
            subject: "No length".into(),
            date: NaiveDate::from_ymd_opt(2026, 10, 25),
            start: time(2, 30),
            end_date: None,
            end: time(2, 30),
            repeat: Repeat::Never,
            details: String::new(),
            show_as: ShowAs::Busy,
            people: Vec::new(),
        };
        assert!(draft_from_form(backwards, None, &Switching, None).is_err());
    }

    #[test]
    fn the_form_rejects_a_missing_title_date_or_backwards_times() {
        let build = |subject: &str, date, start, end| {
            let values = FormValues {
                subject: subject.into(),
                date,
                start,
                end_date: None,
                end,
                repeat: Repeat::Never,
                details: String::new(),
                show_as: ShowAs::Busy,
                people: Vec::new(),
            };
            draft_from_form(values, None, &plus_two(), None)
        };
        assert_eq!(
            build(" ", day(), time(9, 0), time(10, 0)).unwrap_err(),
            "Add a title."
        );
        assert_eq!(
            build("x", None, time(9, 0), time(10, 0)).unwrap_err(),
            "Pick a date."
        );
        assert_eq!(
            build("x", day(), time(10, 0), time(10, 0)).unwrap_err(),
            "The end must be after the start."
        );
        assert!(build("x", day(), time(11, 0), time(10, 0)).is_err());
    }

    #[test]
    fn an_invitee_uses_the_known_address_before_a_looked_up_one() {
        let known = invitee("Mara", Some("mara@example.invalid"));
        let attendee = attendee_for(&known, Some("other@example.invalid".into())).unwrap();
        assert_eq!(attendee.address, "mara@example.invalid");
        let unknown = invitee("Jonas", None);
        let attendee = attendee_for(&unknown, Some("jonas@example.invalid".into())).unwrap();
        assert_eq!(attendee.address, "jonas@example.invalid");
        assert_eq!(attendee.name, "Jonas");
    }

    #[test]
    fn an_invitee_without_any_address_is_an_error_naming_the_person() {
        let error = attendee_for(&invitee("Jonas", None), None).unwrap_err();
        assert_eq!(error, "No email address found for Jonas.");
    }

    #[test]
    fn replies_map_to_the_shown_response() {
        assert_eq!(response_for(Reply::Accept), ResponseType::Accepted);
        assert_eq!(response_for(Reply::Tentative), ResponseType::Tentative);
        assert_eq!(response_for(Reply::Decline), ResponseType::Declined);
    }
}
