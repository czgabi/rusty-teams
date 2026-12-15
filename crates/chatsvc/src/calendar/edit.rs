//! Changing an own Outlook event: what is read, what is checked and what is sent.
//!
//! Every save reads the event again and stops when it is no longer what the user saw. A write goes
//! out once: an answer that does not say whether it was applied is reported, never repeated.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Value, json};
use session::{Request, Scope};

use super::schedule::{
    CALENDARS_SCOPE, GRAPH_TIME_FORMAT, NOT_FOUND, NewEvent, Repeat, api_error, event_item_url,
    event_update_body, recurrence, utc_time,
};
use super::{Calendar, CalendarEvent, NAIVE_TIME_FORMAT, ShowAs, apply_event_details};
use crate::cards::CardTransport;
use crate::error::{Error, Result};
use crate::messages::encode;

const EDIT_SELECT: &str = "id,subject,body,bodyPreview,location,attendees,organizer,isOrganizer,isAllDay,isCancelled,showAs,type,seriesMasterId,start,end,originalStartTimeZone,recurrence,isOnlineMeeting,onlineMeeting";
const CROSSING_CODE: &str = "ErrorOccurrenceCrossingBoundary";
/// Graph's names for a zone that is not a Windows or IANA one.
const MICROSOFT_ZONE_PREFIX: &str = "tzone://";
const MICROSOFT_UTC: &str = "tzone://Microsoft/Utc";
const UTC_ZONE: &str = "UTC";
const REQUEST_TIMEOUT: u16 = 408;
const INSTANCE_TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Single,
    Occurrence,
    /// An occurrence that was already changed on its own.
    Exception,
    /// The series master: an edit of it changes every occurrence.
    Series,
}

/// An event as Graph had it when the user started to change it.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenEvent {
    pub id: String,
    pub kind: EditKind,
    pub series_master_id: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// The signed-in user organizes it, it is not cancelled and has times (not all-day).
    pub editable: bool,
    /// People or rooms besides the organizer, who get an update when it changes.
    pub invites: bool,
    entry: Value,
}

/// Why a change was not saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The event is no longer what the user saw.
    Changed,
    NotOwn,
    /// The series has no time zone the new time can be written in.
    TimeZone,
    /// The new time is on another day in the series' time zone.
    OtherDay,
    /// The change spans a daylight saving switch, so it means another time on every other day.
    ClockChange,
    /// Outlook does not let an occurrence pass or share the day of its neighbour.
    Neighbour,
    /// Nothing was saved.
    Refused(String),
    /// The request went out and the answer does not say whether it was applied.
    Unclear(String),
}

fn graph_moment(entry: &Value, key: &str) -> Option<(NaiveDateTime, String)> {
    let moment = entry.get(key)?;
    let time =
        NaiveDateTime::parse_from_str(moment.get("dateTime")?.as_str()?, NAIVE_TIME_FORMAT).ok()?;
    Some((time, moment.get("timeZone")?.as_str()?.to_owned()))
}

fn utc_moment(entry: &Value, key: &str) -> Option<DateTime<Utc>> {
    let (time, zone) = graph_moment(entry, key)?;
    zone.eq_ignore_ascii_case(UTC_ZONE).then(|| time.and_utc())
}

fn address_of(person: &Value) -> Option<String> {
    person
        .pointer("/emailAddress/address")
        .and_then(Value::as_str)
        .filter(|address| !address.is_empty())
        .map(str::to_lowercase)
}

fn attendee_keys(entry: &Value) -> Vec<String> {
    let organizer = entry.get("organizer").and_then(address_of);
    let mut keys: Vec<String> = entry
        .get("attendees")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|attendee| organizer.is_none() || address_of(attendee) != organizer)
        .map(|attendee| {
            let name = attendee.pointer("/emailAddress/name");
            format!(
                "{} {}",
                attendee.get("type").and_then(Value::as_str).unwrap_or(""),
                address_of(attendee)
                    .or_else(|| name.and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_default()
            )
        })
        .collect();
    keys.sort();
    keys
}

impl SeenEvent {
    pub fn parse(entry: Value) -> Option<Self> {
        let flag = |key: &str| entry.get(key).and_then(Value::as_bool);
        let kind = match entry.get("type")?.as_str()? {
            "singleInstance" => EditKind::Single,
            "occurrence" => EditKind::Occurrence,
            "exception" => EditKind::Exception,
            "seriesMaster" => EditKind::Series,
            _ => return None,
        };
        Some(SeenEvent {
            id: entry.get("id")?.as_str()?.to_owned(),
            kind,
            series_master_id: super::text(&entry, "seriesMasterId"),
            start: utc_moment(&entry, "start")?,
            end: utc_moment(&entry, "end")?,
            editable: flag("isOrganizer") == Some(true)
                && flag("isCancelled") == Some(false)
                && flag("isAllDay") == Some(false),
            invites: !attendee_keys(&entry).is_empty(),
            entry,
        })
    }

    /// Fills the app's event with what the server has, so an edit never starts from a stale list.
    pub fn apply_to(&self, event: &mut CalendarEvent) {
        event.object_id = self.id.clone();
        event.subject = super::text(&self.entry, "subject").unwrap_or_default();
        event.start = self.start;
        event.end = self.end;
        event.show_as = match self.entry.get("showAs").and_then(Value::as_str) {
            Some("free") => ShowAs::Free,
            Some("tentative") => ShowAs::Tentative,
            Some("oof") => ShowAs::OutOfOffice,
            Some("workingElsewhere") => ShowAs::WorkingElsewhere,
            _ => ShowAs::Busy,
        };
        event.body_html = None;
        event.body_preview = None;
        apply_event_details(event, &self.entry);
        event.series = self.kind != EditKind::Single;
    }

    /// Same time, people and series as `other`.
    fn same_plan(&self, other: &SeenEvent) -> bool {
        let same = |key: &str| self.entry.get(key) == other.entry.get(key);
        self.id == other.id
            && self.kind == other.kind
            && (self.start, self.end) == (other.start, other.end)
            && ["subject", "seriesMasterId", "recurrence"]
                .into_iter()
                .all(same)
            && attendee_keys(&self.entry) == attendee_keys(&other.entry)
    }

    /// [`Self::same_plan`], and the same text and status too, which the form also writes.
    fn same_content(&self, other: &SeenEvent) -> bool {
        self.same_plan(other)
            && self.entry.get("showAs") == other.entry.get("showAs")
            && self.entry.pointer("/body/content") == other.entry.pointer("/body/content")
    }

    /// The zone the event's time repeats in, as a name Graph takes back.
    fn time_zone(&self) -> Option<String> {
        let zone = super::text(&self.entry, "originalStartTimeZone")?;
        if zone.eq_ignore_ascii_case(MICROSOFT_UTC) {
            return Some(UTC_ZONE.to_owned());
        }
        // tzone://Microsoft/Custom: an old Outlook zone Graph cannot write.
        (!zone.starts_with(MICROSOFT_ZONE_PREFIX)).then_some(zone)
    }

    fn range_start(&self) -> Option<NaiveDate> {
        self.entry
            .pointer("/recurrence/range/startDate")?
            .as_str()?
            .parse()
            .ok()
    }
}

/// The series' new start and end, in its own time zone.
///
/// `occurrence` is the event the user changed, as a moment and as that moment's wall clock in the
/// series' zone. The series takes the new time of day and length; its first date stays, because
/// moving that would move or drop occurrences.
fn series_times(
    occurrence: (DateTime<Utc>, NaiveDateTime),
    master_start: NaiveDateTime,
    range_start: NaiveDate,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> std::result::Result<(NaiveDateTime, NaiveDateTime), SaveError> {
    // Graph keeps both dates equal. A mismatch means this is not the zone the series repeats in.
    if master_start.date() != range_start {
        return Err(SaveError::TimeZone);
    }
    let moved = occurrence.1 + (start - occurrence.0);
    if moved.date() != occurrence.1.date() {
        return Err(SaveError::OtherDay);
    }
    let new_start = master_start.date().and_time(moved.time());
    Ok((new_start, new_start + (end - start)))
}

fn zoned(time: NaiveDateTime, zone: &str) -> Value {
    json!({"dateTime": time.format(GRAPH_TIME_FORMAT).to_string(), "timeZone": zone})
}

/// The server's own words where there are some, without the request's address.
fn reason(error: &Error) -> String {
    let Error::Session(session::Error::Api { status, body, .. }) = error else {
        return error.to_string();
    };
    match body.pointer("/error/message").and_then(Value::as_str) {
        Some(message) if !message.trim().is_empty() => message.trim().to_owned(),
        _ => format!("HTTP {status}"),
    }
}

/// What a failed request says about the write. Only an answer that rules it out counts as refused.
fn write_failure(error: &Error) -> SaveError {
    let message = reason(error);
    match error {
        Error::Session(session::Error::Api { status, body, .. }) => {
            if body.pointer("/error/code").and_then(Value::as_str) == Some(CROSSING_CODE) {
                SaveError::Neighbour
            } else if (400..500).contains(status) && *status != REQUEST_TIMEOUT {
                SaveError::Refused(message)
            } else {
                SaveError::Unclear(message)
            }
        }
        Error::Session(
            session::Error::NoBrowser { .. }
            | session::Error::NoAppTab
            | session::Error::LoginRequired(_)
            | session::Error::NoFreshToken { .. },
        ) => SaveError::Refused(message),
        _ => SaveError::Unclear(message),
    }
}

/// A failed read: nothing was written yet.
fn refused(error: Error) -> SaveError {
    SaveError::Refused(reason(&error))
}

impl<T: CardTransport> Calendar<T> {
    async fn get_graph(&self, url: String, prefer_zone: Option<&str>) -> Result<Value> {
        let mut request = Request::get(&url);
        if let Some(zone) = prefer_zone {
            request
                .headers
                .push(("Prefer".to_owned(), format!("outlook.timezone=\"{zone}\"")));
        }
        let answer = self
            .transport
            .send(request, Scope::graph(CALENDARS_SCOPE))
            .await?;
        if answer.is_success() {
            Ok(answer.body)
        } else {
            Err(api_error(answer, &url))
        }
    }

    /// Graph only, unlike [`Calendar::event_details`]: a write needs the ids and times Graph uses.
    async fn seen_event(&self, event_id: &str) -> Result<SeenEvent> {
        let url = format!(
            "{}?$select={}",
            event_item_url(event_id),
            encode(EDIT_SELECT)
        );
        let entry = self.get_graph(url, None).await?;
        SeenEvent::parse(entry)
            .ok_or_else(|| Error::UnexpectedAnswer("event without times or type".to_owned()))
    }

    /// Graph's id of the occurrence starting at `start`, in the series `ical_uid` names.
    async fn occurrence_id(&self, ical_uid: &str, start: DateTime<Utc>) -> Result<String> {
        let master = self.graph_event_id(ical_uid).await?;
        let url = format!(
            "{}/instances?startDateTime={}&endDateTime={}&$select=id,start",
            event_item_url(&master),
            encode(&start.format(INSTANCE_TIME_FORMAT).to_string()),
            encode(
                &(start + Duration::minutes(1))
                    .format(INSTANCE_TIME_FORMAT)
                    .to_string()
            ),
        );
        let found = self.get_graph(url, None).await?;
        let ids: Vec<&str> = found
            .get("value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|entry| utc_moment(entry, "start") == Some(start))
            .filter_map(|entry| entry.get("id")?.as_str())
            .collect();
        match ids[..] {
            [id] => Ok(id.to_owned()),
            _ => Err(Error::UnexpectedAnswer(
                "the occurrence is not in its series".to_owned(),
            )),
        }
    }

    /// The event as it is now and, for an occurrence, its series.
    ///
    /// `ical_uid` finds an id Graph does not know. The uid of an occurrence belongs to its whole
    /// series, so such an event is looked up by `occurrence_start` too.
    pub async fn event_for_edit(
        &self,
        event_id: &str,
        ical_uid: Option<&str>,
        occurrence_start: Option<DateTime<Utc>>,
    ) -> Result<(SeenEvent, Option<SeenEvent>)> {
        let event = match (self.seen_event(event_id).await, ical_uid) {
            (
                Err(Error::Session(session::Error::Api {
                    status: NOT_FOUND, ..
                })),
                Some(uid),
            ) => {
                let found = match occurrence_start {
                    Some(start) => self.occurrence_id(uid, start).await?,
                    None => self.graph_event_id(uid).await?,
                };
                self.seen_event(&found).await?
            }
            (read, _) => read?,
        };
        let master = match (event.kind, &event.series_master_id) {
            (EditKind::Single, _) => None,
            (EditKind::Occurrence | EditKind::Exception, Some(master_id)) => {
                let master = self.seen_event(master_id).await?;
                if master.kind != EditKind::Series {
                    return Err(Error::UnexpectedAnswer(
                        "the series id is not a series".to_owned(),
                    ));
                }
                Some(master)
            }
            // A change of this id would reach every occurrence without asking.
            _ => {
                return Err(Error::UnexpectedAnswer(
                    "an occurrence without its series".to_owned(),
                ));
            }
        };
        Ok((event, master))
    }

    /// The event's start on the wall clock of `zone`, as Graph converts it.
    async fn start_in(
        &self,
        event_id: &str,
        zone: &str,
    ) -> std::result::Result<NaiveDateTime, SaveError> {
        let url = format!("{}?$select=id,start,end", event_item_url(event_id));
        let entry = self.get_graph(url, Some(zone)).await.map_err(refused)?;
        match graph_moment(&entry, "start") {
            Some((time, answered)) if answered.eq_ignore_ascii_case(zone) => Ok(time),
            _ => Err(SaveError::TimeZone),
        }
    }

    async fn unchanged(
        &self,
        seen: &SeenEvent,
        same: fn(&SeenEvent, &SeenEvent) -> bool,
    ) -> std::result::Result<SeenEvent, SaveError> {
        let current = match self.seen_event(&seen.id).await {
            Ok(current) => current,
            // Deleted since the user saw it.
            Err(Error::Session(session::Error::Api {
                status: NOT_FOUND, ..
            })) => {
                return Err(SaveError::Changed);
            }
            Err(error) => return Err(refused(error)),
        };
        if !current.editable {
            return Err(SaveError::NotOwn);
        }
        if !same(&current, seen) {
            return Err(SaveError::Changed);
        }
        Ok(current)
    }

    async fn write(&self, event_id: &str, patch: Value) -> std::result::Result<(), SaveError> {
        self.update_event(event_id, patch)
            .await
            .map_err(|error| write_failure(&error))
    }

    /// Moves or resizes one event. An occurrence changes alone.
    pub async fn change_time(
        &self,
        seen: &SeenEvent,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> std::result::Result<(), SaveError> {
        if seen.kind == EditKind::Series {
            return Err(SaveError::Changed);
        }
        if (start, end) == (seen.start, seen.end) {
            return Ok(());
        }
        self.unchanged(seen, SeenEvent::same_plan).await?;
        self.write(
            &seen.id,
            json!({"start": utc_time(start), "end": utc_time(end)}),
        )
        .await
    }

    /// Gives every event of the series the time of day and length that `seen`, one of its
    /// occurrences, would have from `start` to `end`.
    pub async fn change_series_time(
        &self,
        seen: &SeenEvent,
        master: &SeenEvent,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> std::result::Result<(), SaveError> {
        if master.kind != EditKind::Series || seen.series_master_id.as_ref() != Some(&master.id) {
            return Err(SaveError::Changed);
        }
        if (start, end) == (seen.start, seen.end) {
            return Ok(());
        }
        self.unchanged(seen, SeenEvent::same_plan).await?;
        let current = self.unchanged(master, SeenEvent::same_plan).await?;
        let patch = self.series_time_patch(seen, &current, start, end).await?;
        self.write(&master.id, patch).await
    }

    /// `start` and `end` of the series master, in the zone it repeats in: a UTC time would keep its
    /// UTC hour and shift every occurrence after a daylight saving switch.
    async fn series_time_patch(
        &self,
        reference: &SeenEvent,
        master: &SeenEvent,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> std::result::Result<Value, SaveError> {
        let zone = master.time_zone().ok_or(SaveError::TimeZone)?;
        let range_start = master.range_start().ok_or(SaveError::TimeZone)?;
        let master_start = self.start_in(&master.id, &zone).await?;
        let reference_start = if reference.id == master.id {
            master_start
        } else {
            self.start_in(&reference.id, &zone).await?
        };
        let (new_start, new_end) = series_times(
            (reference.start, reference_start),
            master_start,
            range_start,
            start,
            end,
        )?;
        Ok(json!({"start": zoned(new_start, &zone), "end": zoned(new_end, &zone)}))
    }

    /// Saves the meeting form: only what differs between `original` and `edited`.
    pub async fn save_edit(
        &self,
        seen: &SeenEvent,
        original: &NewEvent,
        edited: &NewEvent,
    ) -> std::result::Result<(), SaveError> {
        if original == edited {
            return Ok(());
        }
        let current = self.unchanged(seen, SeenEvent::same_content).await?;
        let mut patch = event_update_body(original, edited, &current.entry);
        let moved = patch.get("start").is_some();
        match seen.kind {
            EditKind::Series => {
                // The form never shows the pattern of an existing series.
                remove(&mut patch, "recurrence");
                if moved {
                    if !same_clock_shift(original, edited) {
                        return Err(SaveError::ClockChange);
                    }
                    let times = self
                        .series_time_patch(&current, &current, edited.start, edited.end)
                        .await?;
                    patch["start"] = times["start"].clone();
                    patch["end"] = times["end"].clone();
                }
            }
            EditKind::Occurrence | EditKind::Exception => remove(&mut patch, "recurrence"),
            EditKind::Single if edited.repeat != Repeat::Never => {
                let zone = self.repeat_zone(&current, original, edited).await?;
                patch["start"] = zoned(edited.local_start, &zone);
                patch["end"] = zoned(edited.local_end, &zone);
                if let Some(recurrence) = recurrence(edited.repeat, edited.local_start) {
                    patch["recurrence"] = recurrence;
                }
            }
            EditKind::Single => {}
        }
        self.write(&seen.id, patch).await
    }

    /// The zone a single event starts to repeat in: one that shows the event at the same wall clock
    /// as the form, so the form's times mean the same moment in it.
    async fn repeat_zone(
        &self,
        current: &SeenEvent,
        original: &NewEvent,
        edited: &NewEvent,
    ) -> std::result::Result<String, SaveError> {
        // An event last moved by a UTC write says UTC, which would repeat at a fixed UTC hour.
        let own = current.time_zone().filter(|zone| zone != UTC_ZONE);
        for zone in edited.time_zone_name.clone().into_iter().chain(own) {
            if self.start_in(&current.id, &zone).await == Ok(original.local_start) {
                return Ok(zone);
            }
        }
        Err(SaveError::TimeZone)
    }
}

fn remove(patch: &mut Value, key: &str) {
    if let Some(fields) = patch.as_object_mut() {
        fields.remove(key);
    }
}

/// Whether the clock moved as far as the moment did. It does not across a daylight saving switch,
/// where "an hour later" would mean another time on every other day.
fn same_clock_shift(original: &NewEvent, edited: &NewEvent) -> bool {
    edited.local_start - original.local_start == edited.start - original.start
        && edited.local_end - original.local_end == edited.end - original.end
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
