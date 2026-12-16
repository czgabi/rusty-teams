//! Which events the user organizes. The Teams calendar list can come without it, and an address or
//! a name does not prove it, so Graph is asked.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use session::GRAPH;

use super::edit::utc_moment;
use super::{Calendar, CalendarEvent, QUERY_TIME_FORMAT, ResponseType, text};
use crate::cards::CardTransport;
use crate::error::Result;
use crate::messages::encode;

/// More than a month view holds. Events past it stay unknown.
const PAGE_SIZE: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownOrganizer {
    id: String,
    ical_uid: Option<String>,
    start: DateTime<Utc>,
    organized_by_user: bool,
}

impl KnownOrganizer {
    fn parse(entry: &Value) -> Option<Self> {
        Some(KnownOrganizer {
            id: text(entry, "id")?,
            ical_uid: text(entry, "iCalUId"),
            start: utc_moment(entry, "start")?,
            organized_by_user: entry.get("isOrganizer")?.as_bool()?,
        })
    }

    fn means(&self, event: &CalendarEvent) -> bool {
        // All-day events start at midnight of one zone or another.
        let tolerance = if event.all_day {
            Duration::days(1)
        } else {
            Duration::minutes(1)
        };
        self.id == event.object_id
            || (self.ical_uid.is_some()
                && self.ical_uid == event.ical_uid
                && (self.start - event.start).abs() < tolerance)
    }
}

impl<T: CardTransport> Calendar<T> {
    /// Reads the user's default calendar, where `isOrganizer` speaks about the user. In a shared
    /// calendar it speaks about that calendar's owner.
    pub async fn organizers(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<Vec<KnownOrganizer>> {
        let moment = |time: DateTime<Utc>| encode(&time.format(QUERY_TIME_FORMAT).to_string());
        let url = format!(
            "{GRAPH}/v1.0/me/calendarView?startDateTime={}&endDateTime={}&$select=id,iCalUId,start,isOrganizer&$top={PAGE_SIZE}",
            moment(start),
            moment(end),
        );
        let answer = self.get_graph(url, None).await?;
        Ok(answer
            .get("value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(KnownOrganizer::parse)
            .collect())
    }
}

pub fn mark_organizers(events: &mut [CalendarEvent], known: &[KnownOrganizer]) {
    for event in events.iter_mut().filter(|event| event.source.is_outlook()) {
        let Some(found) = known.iter().find(|known| known.means(event)) else {
            continue;
        };
        event.is_organizer = Some(found.organized_by_user);
        if found.organized_by_user {
            event.response = ResponseType::Organizer;
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;

    use super::*;

    fn at(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 15, hour, 0, 0).unwrap()
    }

    fn known(id: &str, hour: u32, organizer: bool) -> KnownOrganizer {
        KnownOrganizer::parse(&json!({
            "id": id,
            "iCalUId": "uid",
            "start": {"dateTime": format!("2026-12-15T{hour:02}:00:00.0000000"), "timeZone": "UTC"},
            "isOrganizer": organizer,
        }))
        .unwrap()
    }

    fn listed(id: &str, ical_uid: Option<&str>) -> CalendarEvent {
        CalendarEvent {
            object_id: id.into(),
            ical_uid: ical_uid.map(str::to_owned),
            start: at(9),
            end: at(10),
            organizer_name: Some("Mara Lindqvist".into()),
            ..Default::default()
        }
    }

    #[test]
    fn graph_says_who_organizes_an_event_the_list_gives_no_address_for() {
        let mut events = [listed("own", None), listed("invited", None)];
        mark_organizers(
            &mut events,
            &[known("own", 9, true), known("invited", 9, false)],
        );
        assert_eq!(events[0].is_organizer, Some(true));
        assert_eq!(events[0].response, ResponseType::Organizer);
        assert_eq!(events[1].is_organizer, Some(false));
        assert_eq!(events[1].response, ResponseType::NotResponded);
    }

    #[test]
    fn an_event_with_another_id_is_found_by_its_uid_and_time() {
        let mut events = [listed("teams-id", Some("uid"))];
        mark_organizers(&mut events, &[known("graph-id", 11, true)]);
        assert_eq!(events[0].is_organizer, None);
        mark_organizers(&mut events, &[known("graph-id", 9, true)]);
        assert_eq!(events[0].is_organizer, Some(true));
    }

    #[test]
    fn an_answer_without_the_flag_leaves_the_event_unknown() {
        let start = json!({"dateTime": "2026-12-15T09:00:00", "timeZone": "UTC"});
        assert_eq!(
            KnownOrganizer::parse(&json!({"id": "own", "start": start})),
            None
        );
    }
}
