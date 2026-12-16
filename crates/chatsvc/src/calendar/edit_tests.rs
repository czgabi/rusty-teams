use std::sync::Mutex;

use chrono::{Duration, TimeZone};
use session::Method;

use super::super::schedule::{Attendee, Reply};
use super::*;

const BERLIN: &str = "W. Europe Standard Time";

struct Scripted {
    answers: Mutex<Vec<(u16, Value)>>,
    sent: Mutex<Vec<Request>>,
}

impl CardTransport for Scripted {
    async fn send(&self, request: Request, scope: Scope) -> Result<session::ApiResponse> {
        assert_eq!(scope, Scope::graph("Calendars.ReadWrite"));
        self.sent.lock().unwrap().push(request);
        let (status, body) = self.answers.lock().unwrap().remove(0);
        Ok(session::ApiResponse {
            status,
            body,
            retry_after: None,
        })
    }
}

fn calendar(answers: Vec<(u16, Value)>) -> Calendar<Scripted> {
    Calendar::with_transport(
        Scripted {
            answers: Mutex::new(answers),
            sent: Mutex::new(Vec::new()),
        },
        "emea",
    )
}

/// The bodies of the writes that went out, with the id each was sent to.
fn patches(calendar: &Calendar<Scripted>) -> Vec<(String, Value)> {
    let sent = calendar.transport.sent.lock().unwrap();
    sent.iter()
        .filter(|request| request.method != Method::Get)
        .map(|request| {
            assert_eq!(request.method, Method::Patch);
            let id = request.url.rsplit('/').next().unwrap().to_owned();
            (id, request.body.clone().unwrap())
        })
        .collect()
}

fn utc(month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, month, day, hour, minute, 0)
        .unwrap()
}

fn event(id: &str, kind: &str, start: DateTime<Utc>, minutes: i64) -> Value {
    let time = |moment: DateTime<Utc>| {
        json!({
            "dateTime": moment.format("%Y-%m-%dT%H:%M:%S.0000000").to_string(),
            "timeZone": "UTC",
        })
    };
    json!({
        "id": id,
        "type": kind,
        "subject": "Plan the day",
        "isOrganizer": true,
        "isCancelled": false,
        "isAllDay": false,
        "showAs": "busy",
        "start": time(start),
        "end": time(start + Duration::minutes(minutes)),
        "originalStartTimeZone": BERLIN,
        "organizer": {"emailAddress": {"name": "Me", "address": "me@example.invalid"}},
        "attendees": [],
        "body": {"contentType": "html", "content": ""},
    })
}

/// A weekday series from summer time on, 08:30 - 08:45 in Berlin.
fn master() -> Value {
    let mut master = event("master", "seriesMaster", utc(7, 6, 6, 30), 15);
    master["recurrence"] = json!({
        "pattern": {"type": "weekly", "interval": 1, "daysOfWeek": ["monday", "tuesday"]},
        "range": {"type": "noEnd", "startDate": "2026-07-06", "recurrenceTimeZone": BERLIN},
    });
    master
}

/// The winter occurrence the user changes: the same 08:30, now an hour later in UTC.
fn occurrence() -> Value {
    let mut occurrence = event("occurrence", "occurrence", utc(12, 15, 7, 30), 15);
    occurrence["seriesMasterId"] = json!("master");
    occurrence
}

/// A quarter of an hour on the wall clock of `zone`.
fn wall(id: &str, time: &str, zone: &str) -> Value {
    let start: NaiveDateTime = time.parse().unwrap();
    wall_span(id, start, start + Duration::minutes(15), zone)
}

fn wall_span(id: &str, start: NaiveDateTime, end: NaiveDateTime, zone: &str) -> Value {
    let clock = |time: NaiveDateTime| {
        json!({
            "dateTime": time.format("%Y-%m-%dT%H:%M:%S.0000000").to_string(),
            "timeZone": zone,
        })
    };
    json!({"id": id, "start": clock(start), "end": clock(end)})
}

fn seen(entry: Value) -> SeenEvent {
    SeenEvent::parse(entry).unwrap()
}

fn wanted(id: &str, ical_uid: Option<&str>) -> WantedEvent {
    WantedEvent {
        id: id.into(),
        ical_uid: ical_uid.map(str::to_owned),
        ..Default::default()
    }
}

fn series_answers() -> Vec<(u16, Value)> {
    vec![
        (200, occurrence()),
        (200, master()),
        (200, wall("master", "2026-07-06T08:30:00", BERLIN)),
        (200, wall("occurrence", "2026-12-15T08:30:00", BERLIN)),
        (200, json!({})),
    ]
}

#[tokio::test]
async fn a_whole_series_keeps_its_first_date_and_its_own_time_zone() {
    let calendar = calendar(series_answers());
    // 08:30 - 08:45 becomes 09:00 - 09:30, changed on a winter day of a series from summer.
    calendar
        .change_series_time(
            &seen(occurrence()),
            &seen(master()),
            utc(12, 15, 8, 0),
            utc(12, 15, 8, 30),
        )
        .await
        .unwrap();
    assert_eq!(
        patches(&calendar),
        [(
            "master".to_owned(),
            json!({
                "start": {"dateTime": "2026-07-06T09:00:00", "timeZone": BERLIN},
                "end": {"dateTime": "2026-07-06T09:30:00", "timeZone": BERLIN},
            })
        )]
    );
    let sent = calendar.transport.sent.lock().unwrap();
    let prefer = (
        "Prefer".to_owned(),
        format!("outlook.timezone=\"{BERLIN}\""),
    );
    assert!(sent[0].headers.is_empty() && sent[1].headers.is_empty());
    assert_eq!(sent[2].headers, std::slice::from_ref(&prefer));
    assert_eq!(sent[3].headers, [prefer]);
}

#[tokio::test]
async fn one_occurrence_is_patched_under_its_own_id() {
    let calendar = calendar(vec![(200, occurrence()), (200, json!({}))]);
    calendar
        .change_time(&seen(occurrence()), utc(12, 15, 7, 30), utc(12, 15, 8, 0))
        .await
        .unwrap();
    assert_eq!(
        patches(&calendar),
        [(
            "occurrence".to_owned(),
            json!({
                "start": {"dateTime": "2026-12-15T07:30:00", "timeZone": "UTC"},
                "end": {"dateTime": "2026-12-15T08:00:00", "timeZone": "UTC"},
            })
        )]
    );
}

#[tokio::test]
async fn a_drop_on_the_same_time_sends_nothing() {
    let calendar = calendar(Vec::new());
    let (event, series) = (seen(occurrence()), seen(master()));
    calendar
        .change_time(&event, event.start, event.end)
        .await
        .unwrap();
    calendar
        .change_series_time(&event, &series, event.start, event.end)
        .await
        .unwrap();
    assert!(calendar.transport.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_single_event_path_never_writes_a_series_master() {
    let calendar = calendar(Vec::new());
    let result = calendar
        .change_time(&seen(master()), utc(7, 6, 7, 0), utc(7, 6, 7, 30))
        .await;
    assert!(result.is_err());
    assert!(calendar.transport.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_event_changed_meanwhile_is_not_written() {
    let moved = event("occurrence", "exception", utc(12, 15, 9, 0), 15);
    let mut invited = occurrence();
    invited["attendees"] = json!([
        {"type": "required", "emailAddress": {"name": "Mara", "address": "mara@example.invalid"}}
    ]);
    for (status, current) in [(200, moved), (200, invited), (404, json!({}))] {
        let calendar = calendar(vec![(status, current)]);
        let result = calendar
            .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
            .await;
        assert_eq!(result, Err(SaveError::Changed));
        assert!(patches(&calendar).is_empty());
    }
}

#[tokio::test]
async fn a_series_changed_meanwhile_is_not_written() {
    let mut changed = master();
    changed["recurrence"]["range"]["startDate"] = json!("2026-07-13");
    let calendar = calendar(vec![(200, occurrence()), (200, changed)]);
    let result = calendar
        .change_series_time(
            &seen(occurrence()),
            &seen(master()),
            utc(12, 15, 8, 0),
            utc(12, 15, 8, 15),
        )
        .await;
    assert_eq!(result, Err(SaveError::Changed));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn somebody_elses_event_is_not_written() {
    let mut foreign = occurrence();
    foreign["isOrganizer"] = json!(false);
    assert!(!seen(foreign.clone()).editable);
    let calendar = calendar(vec![(200, foreign)]);
    let result = calendar
        .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
        .await;
    assert_eq!(result, Err(SaveError::NotOwn));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn an_all_day_event_takes_a_new_title_but_no_new_time() {
    let mut all_day = event("offsite", "singleInstance", utc(12, 15, 0, 0), 24 * 60);
    all_day["isAllDay"] = json!(true);
    let shown = seen(all_day.clone());
    assert!(shown.editable && shown.all_day);
    let moved = calendar(vec![(200, all_day.clone())]);
    let result = moved
        .change_time(&shown, utc(12, 16, 0, 0), utc(12, 17, 0, 0))
        .await;
    assert_eq!(result, Err(SaveError::AllDay));
    assert!(patches(&moved).is_empty());
    let renamed = calendar(vec![(200, all_day), (200, json!({}))]);
    let original = form(at(12, 15, 0, 0), 24 * 60, 0);
    let edited = NewEvent {
        subject: "Offsite".into(),
        ..original.clone()
    };
    renamed
        .save_edit(&shown, &shown, &original, &edited)
        .await
        .unwrap();
    assert_eq!(
        patches(&renamed),
        [("offsite".to_owned(), json!({"subject": "Offsite"}))]
    );
}

#[tokio::test]
async fn an_event_that_became_all_day_is_not_moved() {
    let mut all_day = occurrence();
    all_day["isAllDay"] = json!(true);
    let calendar = calendar(vec![(200, all_day)]);
    let result = calendar
        .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
        .await;
    assert_eq!(result, Err(SaveError::Changed));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn an_unclear_answer_is_reported_and_not_repeated() {
    for status in [0, 408, 500, 503, 504] {
        let calendar = calendar(vec![(200, occurrence()), (status, json!("gone"))]);
        let result = calendar
            .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
            .await;
        assert!(matches!(result, Err(SaveError::Unclear(_))), "{status}");
        assert_eq!(patches(&calendar).len(), 1);
    }
    let interrupted = Error::Session(session::Error::WriteInterrupted("tab closed".into()));
    assert!(matches!(write_failure(&interrupted), SaveError::Unclear(_)));
}

#[tokio::test]
async fn a_refusal_says_that_nothing_was_saved() {
    let crossing = json!({"error": {"code": "ErrorOccurrenceCrossingBoundary", "message": "x"}});
    for (status, body, expected) in [
        (400, crossing, SaveError::Neighbour),
        (
            403,
            json!({"error": {"code": "ErrorAccessDenied", "message": "denied"}}),
            SaveError::Refused("denied".into()),
        ),
    ] {
        let calendar = calendar(vec![(200, occurrence()), (status, body)]);
        let result = calendar
            .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
            .await;
        assert_eq!(result, Err(expected));
    }
}

#[test]
fn another_day_in_the_series_zone_is_refused() {
    let midnight = |day: u32, hour: u32| {
        NaiveDate::from_ymd_opt(2026, 12, day)
            .unwrap()
            .and_hms_opt(hour, 30, 0)
            .unwrap()
    };
    let range_start = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    // 00:30 in the series' zone, half an hour after its midnight: an hour earlier is yesterday.
    let result = series_times(
        (utc(12, 15, 7, 30), midnight(15, 0)),
        midnight(1, 0),
        range_start,
        utc(12, 15, 6, 30),
        utc(12, 15, 7, 0),
    );
    assert_eq!(result, Err(SaveError::OtherDay));
    // A first date that differs from the pattern's means the zone is not the series' own.
    let result = series_times(
        (utc(12, 15, 7, 30), midnight(15, 8)),
        midnight(2, 8),
        range_start,
        utc(12, 15, 8, 30),
        utc(12, 15, 9, 0),
    );
    assert_eq!(result, Err(SaveError::TimeZone));
}

#[test]
fn an_occurrence_moved_before_gives_the_series_the_time_it_is_dropped_on() {
    let at = |month: u32, day: u32, hour: u32, minute: u32| {
        NaiveDate::from_ymd_opt(2026, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    };
    // Series at 08:30, this one already at 10:00, dropped on 11:00 - 11:45.
    let times = series_times(
        (utc(12, 15, 9, 0), at(12, 15, 10, 0)),
        at(7, 6, 8, 30),
        at(7, 6, 0, 0).date(),
        utc(12, 15, 10, 0),
        utc(12, 15, 10, 45),
    );
    assert_eq!(times, Ok((at(7, 6, 11, 0), at(7, 6, 11, 45))));
}

#[tokio::test]
async fn a_night_with_a_clock_change_in_the_series_zone_is_not_written_to_the_series() {
    // 22:00 - 06:00 in Berlin lasts nine hours that night, wherever the user's computer is.
    let mut night = event("occurrence", "occurrence", utc(10, 24, 20, 0), 9 * 60);
    night["seriesMasterId"] = json!("master");
    let calendar = calendar(vec![
        (200, night.clone()),
        (200, master()),
        (200, wall("master", "2026-07-06T08:30:00", BERLIN)),
        (
            200,
            wall_span("occurrence", at(10, 24, 22, 0), at(10, 25, 6, 0), BERLIN),
        ),
    ]);
    let result = calendar
        .change_series_time(
            &seen(night),
            &seen(master()),
            utc(10, 24, 21, 0),
            utc(10, 25, 5, 0),
        )
        .await;
    assert_eq!(result, Err(SaveError::ClockChange));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn a_series_in_an_unknown_zone_is_not_written() {
    let mut custom = master();
    custom["originalStartTimeZone"] = json!("tzone://Microsoft/Custom");
    let calendar = calendar(vec![(200, occurrence()), (200, custom.clone())]);
    let result = calendar
        .change_series_time(
            &seen(occurrence()),
            &seen(custom),
            utc(12, 15, 8, 0),
            utc(12, 15, 8, 15),
        )
        .await;
    assert_eq!(result, Err(SaveError::TimeZone));
    assert!(patches(&calendar).is_empty());
    let mut in_utc = master();
    in_utc["originalStartTimeZone"] = json!("tzone://Microsoft/Utc");
    assert_eq!(seen(in_utc).time_zone().as_deref(), Some("UTC"));
}

#[tokio::test]
async fn a_server_that_ignores_the_zone_header_stops_the_write() {
    let mut answers = series_answers();
    answers[2] = (200, wall("master", "2026-07-06T06:30:00", "UTC"));
    let calendar = calendar(answers);
    let result = calendar
        .change_series_time(
            &seen(occurrence()),
            &seen(master()),
            utc(12, 15, 8, 0),
            utc(12, 15, 8, 15),
        )
        .await;
    assert_eq!(result, Err(SaveError::TimeZone));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn reading_an_occurrence_also_reads_its_series() {
    let own_changes = json!({
        "id": "master",
        "cancelledOccurrences": ["OID.master.2026-12-24"],
        "exceptionOccurrences": [{"id": "moved", "occurrenceId": "OID.master.2026-12-17"}],
    });
    let calendar = calendar(vec![
        (200, occurrence()),
        (200, master()),
        (200, own_changes),
    ]);
    let (event, series) = calendar
        .event_for_edit(&wanted("occurrence", None))
        .await
        .unwrap();
    assert_eq!(event.kind, EditKind::Occurrence);
    let series = series.unwrap();
    assert_eq!(series.id, "master");
    assert_eq!(
        series.own_changes,
        Some(vec![at(12, 17, 0, 0).date(), at(12, 24, 0, 0).date()])
    );
}

#[tokio::test]
async fn a_uid_lookup_never_opens_a_series() {
    let single = event("graph-id", "singleInstance", utc(12, 15, 7, 30), 15);
    for (found, allowed) in [(single, true), (master(), false)] {
        let calendar = calendar(vec![
            (404, json!({"error": {"message": "not found"}})),
            (200, json!({"value": [{"id": "graph-id"}]})),
            (200, found.clone()),
            (200, json!({"value": [{"id": found["id"]}]})),
        ]);
        let read = calendar
            .event_for_edit(&wanted("list-id", Some("uid-1")))
            .await;
        assert_eq!(read.is_ok(), allowed);
    }
    // A master id in the list must not turn "this event" into the whole series.
    let calendar = calendar(vec![(200, master())]);
    assert!(
        calendar
            .event_for_edit(&wanted("master", None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_occurrence_graph_does_not_know_is_found_in_its_series_by_its_start() {
    let instance = |id: &str, hour: u32| json!({"id": id, "start": event(id, "occurrence", utc(12, 15, hour, 30), 15)["start"]});
    let calendar = calendar(vec![
        (404, json!({"error": {"message": "not found"}})),
        (200, json!({"value": [{"id": "master"}]})),
        (
            200,
            json!({"value": [instance("other", 6), instance("occurrence", 7)]}),
        ),
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (500, json!({})),
    ]);
    let (event, series) = calendar
        .event_for_edit(&WantedEvent {
            occurrence_start: Some(utc(12, 15, 7, 30)),
            ..wanted("list-id", Some("uid-1"))
        })
        .await
        .unwrap();
    assert_eq!(
        (event.id.as_str(), event.kind),
        ("occurrence", EditKind::Occurrence)
    );
    assert_eq!(series.unwrap().own_changes, None);
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(
        sent[2]
            .url
            .contains("/me/events/master/instances?startDateTime=2026-12-15T07%3A30%3A00Z")
    );
}

#[test]
fn only_people_besides_the_organizer_get_an_update() {
    let mut alone = occurrence();
    alone["attendees"] = json!([
        {"type": "required", "emailAddress": {"name": "Me", "address": "ME@example.invalid"}}
    ]);
    assert!(!seen(alone.clone()).invites);
    alone["attendees"].as_array_mut().unwrap().push(
        json!({"type": "resource", "emailAddress": {"name": "Room", "address": "room@example.invalid"}}),
    );
    assert!(seen(alone).invites);
}

fn form(start: NaiveDateTime, minutes: i64, offset_hours: i64) -> NewEvent {
    let end = start + Duration::minutes(minutes);
    let moment = |local: NaiveDateTime| local.and_utc() - Duration::hours(offset_hours);
    NewEvent {
        subject: "Plan the day".into(),
        start: moment(start),
        end: moment(end),
        local_start: start,
        local_end: end,
        time_zone_name: Some(BERLIN.into()),
        attendees: Vec::<Attendee>::new(),
        repeat: Repeat::Never,
        details: String::new(),
        show_as: ShowAs::Busy,
    }
}

fn at(month: u32, day: u32, hour: u32, minute: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, month, day)
        .unwrap()
        .and_hms_opt(hour, minute, 0)
        .unwrap()
}

#[tokio::test]
async fn the_series_form_writes_the_length_in_the_series_zone() {
    let calendar = calendar(vec![
        (200, master()),
        (200, wall("master", "2026-07-06T08:30:00", BERLIN)),
        (200, json!({})),
    ]);
    let original = form(at(7, 6, 8, 30), 15, 2);
    let edited = NewEvent {
        subject: "Plan".into(),
        ..form(at(7, 6, 8, 30), 30, 2)
    };
    calendar
        .save_edit(&seen(master()), &seen(master()), &original, &edited)
        .await
        .unwrap();
    assert_eq!(
        patches(&calendar),
        [(
            "master".to_owned(),
            json!({
                "subject": "Plan",
                "start": {"dateTime": "2026-07-06T08:30:00", "timeZone": BERLIN},
                "end": {"dateTime": "2026-07-06T09:00:00", "timeZone": BERLIN},
            })
        )]
    );
}

#[tokio::test]
async fn a_new_title_for_the_series_leaves_its_times_alone() {
    let calendar = calendar(vec![(200, master()), (200, json!({}))]);
    let original = form(at(7, 6, 8, 30), 15, 2);
    let edited = NewEvent {
        subject: "Plan".into(),
        ..original.clone()
    };
    calendar
        .save_edit(&seen(master()), &seen(master()), &original, &edited)
        .await
        .unwrap();
    assert_eq!(patches(&calendar)[0].1, json!({"subject": "Plan"}));
}

#[tokio::test]
async fn an_event_that_starts_to_repeat_gets_its_times_in_a_real_zone() {
    let mut single = event("single", "singleInstance", utc(12, 15, 7, 30), 15);
    // Moved once before, which left it with UTC as its zone.
    single["originalStartTimeZone"] = json!("UTC");
    let calendar = calendar(vec![
        (200, single.clone()),
        (200, wall("single", "2026-12-15T08:30:00", BERLIN)),
        (200, json!({})),
    ]);
    let original = form(at(12, 15, 8, 30), 15, 1);
    let edited = NewEvent {
        repeat: Repeat::Weekly,
        ..form(at(12, 15, 9, 0), 15, 1)
    };
    calendar
        .save_edit(
            &seen(single.clone()),
            &seen(single.clone()),
            &original,
            &edited,
        )
        .await
        .unwrap();
    let patch = &patches(&calendar)[0].1;
    assert_eq!(
        patch["start"],
        json!({"dateTime": "2026-12-15T09:00:00", "timeZone": BERLIN})
    );
    assert_eq!(patch["end"]["timeZone"], BERLIN);
    assert_eq!(patch["recurrence"]["range"]["startDate"], "2026-12-15");

    // Without a zone that fits, the event stays as it is.
    let calendar = self::calendar(vec![(200, single.clone())]);
    let without_zone = NewEvent {
        time_zone_name: None,
        ..edited
    };
    let result = calendar
        .save_edit(
            &seen(single.clone()),
            &seen(single),
            &original,
            &without_zone,
        )
        .await;
    assert_eq!(result, Err(SaveError::TimeZone));
    assert!(patches(&calendar).is_empty());
}

#[test]
fn a_clock_that_moves_further_than_the_moment_crosses_a_switch() {
    let original = form(at(3, 29, 1, 0), 30, 1);
    let mut edited = form(at(3, 29, 4, 0), 30, 2);
    assert!(!same_clock_shift(&original, &edited));
    edited = form(at(3, 29, 1, 30), 30, 1);
    assert!(same_clock_shift(&original, &edited));
}

#[test]
fn the_form_starts_from_what_the_server_has() {
    let mut stale = CalendarEvent {
        object_id: "list-id".into(),
        subject: "Old title".into(),
        body_html: Some("<p>old</p>".into()),
        ..Default::default()
    };
    let mut entry = master();
    entry["showAs"] = json!("free");
    seen(entry).apply_to(&mut stale);
    assert_eq!(stale.object_id, "master");
    assert_eq!(stale.subject, "Plan the day");
    assert_eq!(stale.start, utc(7, 6, 6, 30));
    assert_eq!(stale.show_as, ShowAs::Free);
    assert_eq!(stale.body_html, None);
    assert!(stale.series);
}

#[tokio::test]
async fn the_series_form_counts_from_the_occurrence_it_was_opened_on() {
    let calendar = calendar(vec![
        (200, master()),
        (200, occurrence()),
        (200, wall("master", "2026-07-06T08:30:00", BERLIN)),
        (200, wall("occurrence", "2026-12-15T08:30:00", BERLIN)),
        (200, json!({})),
    ]);
    calendar
        .save_edit(
            &seen(master()),
            &seen(occurrence()),
            &form(at(12, 15, 8, 30), 15, 1),
            &form(at(12, 15, 9, 0), 15, 1),
        )
        .await
        .unwrap();
    let (id, patch) = &patches(&calendar)[0];
    assert_eq!(id, "master");
    assert_eq!(
        patch["start"],
        json!({"dateTime": "2026-07-06T09:00:00", "timeZone": BERLIN})
    );
}

#[tokio::test]
async fn the_write_names_the_version_it_was_checked_against() {
    let mut tagged = occurrence();
    tagged["@odata.etag"] = json!("tag-1");
    let calendar = calendar(vec![(200, tagged), (412, json!({}))]);
    let result = calendar
        .change_time(&seen(occurrence()), utc(12, 15, 8, 0), utc(12, 15, 8, 15))
        .await;
    assert_eq!(result, Err(SaveError::Changed));
    let sent = calendar.transport.sent.lock().unwrap();
    assert_eq!(
        sent[1].headers,
        [("If-Match".to_owned(), "tag-1".to_owned())]
    );
}

#[tokio::test]
async fn a_text_changed_elsewhere_only_blocks_an_edit_of_the_text() {
    let mut rewritten = master();
    rewritten["body"]["content"] = json!("<div>New</div>");
    let original = form(at(7, 6, 8, 30), 15, 2);
    let details = NewEvent {
        details: "Mine".into(),
        ..original.clone()
    };
    let title = NewEvent {
        subject: "Plan".into(),
        ..original.clone()
    };
    for (edited, expected) in [(details, Err(SaveError::Changed)), (title, Ok(()))] {
        let calendar = calendar(vec![(200, rewritten.clone()), (200, json!({}))]);
        let result = calendar
            .save_edit(&seen(master()), &seen(master()), &original, &edited)
            .await;
        assert_eq!(result, expected);
    }
}

#[tokio::test]
async fn a_day_changed_after_the_warning_stops_a_new_series_time() {
    let mut warned = seen(master());
    warned.own_changes = Some(vec![]);
    let changes = json!({
        "cancelledOccurrences": ["OID.master.2026-12-24"],
        "exceptionOccurrences": [],
    });
    let calendar = calendar(vec![(200, occurrence()), (200, master()), (200, changes)]);
    let result = calendar
        .change_series_time(
            &seen(occurrence()),
            &warned,
            utc(12, 15, 7, 30),
            utc(12, 15, 8, 0),
        )
        .await;
    assert_eq!(result, Err(SaveError::Changed));
    assert!(patches(&calendar).is_empty());
}

#[tokio::test]
async fn a_copy_in_another_calendar_is_not_opened() {
    let calendar = calendar(vec![
        (404, json!({})),
        (200, json!({"value": [{"id": "copy"}]})),
        (200, event("copy", "singleInstance", utc(12, 15, 7, 30), 15)),
        (200, json!({"value": [{"id": "own"}]})),
    ]);
    let read = calendar
        .event_for_edit(&wanted("list-id", Some("uid-1")))
        .await;
    assert!(read.is_err());
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[3].url.contains("/me/calendarView?"));
}

#[tokio::test]
async fn a_series_id_of_another_calendar_leads_back_to_the_own_event() {
    let instance = |id: &str| json!({"value": [{"id": id, "start": occurrence()["start"]}]});
    let listed = || json!({"value": [{"id": "occurrence"}]});
    let mut copy = occurrence();
    copy["id"] = json!("copy");
    let calendar = calendar(vec![
        (404, json!({})),
        (200, instance("copy")),
        (200, copy),
        (200, listed()),
        (200, json!({"value": [{"id": "master"}]})),
        (200, instance("occurrence")),
        (200, occurrence()),
        (200, listed()),
        (200, master()),
        (200, json!({})),
    ]);
    let (event, _) = calendar
        .event_for_edit(&WantedEvent {
            series_master_id: Some("other-master".into()),
            occurrence_start: Some(utc(12, 15, 7, 30)),
            ..wanted("list-id", Some("uid-1"))
        })
        .await
        .unwrap();
    assert_eq!(event.id, "occurrence");
}

#[tokio::test]
async fn an_unknown_occurrence_is_looked_up_in_its_series_first() {
    let instances = json!({"value": [occurrence()]});
    let calendar = calendar(vec![
        (404, json!({})),
        (200, instances),
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (200, json!({})),
    ]);
    let (event, series) = calendar
        .event_for_edit(&WantedEvent {
            series_master_id: Some("master".into()),
            occurrence_start: Some(utc(12, 15, 7, 30)),
            ..wanted("list-id", Some("uid-1"))
        })
        .await
        .unwrap();
    assert_eq!(event.id, "occurrence");
    assert_eq!(series.unwrap().own_changes, None);
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[1].url.contains("/events/master/instances?"));
}

#[test]
fn a_night_with_a_clock_change_is_no_model_for_its_series() {
    // 22:00 - 06:00 in Berlin over the switch back to winter time takes nine hours.
    let long_night = |start: NaiveDateTime| NewEvent {
        end: utc(10, 25, 5, 0),
        local_end: at(10, 25, 6, 0),
        ..form(start, 8 * 60, 2)
    };
    let original = long_night(at(10, 24, 22, 0));
    assert!(!same_clock_shift(&original, &long_night(at(10, 24, 21, 0))));
    let usual = form(at(10, 20, 22, 0), 8 * 60, 2);
    assert!(same_clock_shift(
        &usual,
        &form(at(10, 20, 21, 0), 9 * 60, 2)
    ));
}

#[tokio::test]
async fn a_reply_to_an_unknown_id_goes_to_the_own_event_of_its_uid() {
    let calendar = calendar(vec![
        (404, json!({})),
        (200, json!({"value": [{"id": "graph-id"}]})),
        (
            200,
            event("graph-id", "singleInstance", utc(12, 15, 7, 30), 15),
        ),
        (200, json!({"value": [{"id": "graph-id"}]})),
        (202, Value::Null),
    ]);
    calendar
        .respond(&wanted("list-id", Some("uid-1")), Reply::Decline, true, "")
        .await
        .unwrap();
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[1].url.contains("iCalUId%20eq%20'uid-1'"));
    assert!(sent[4].url.ends_with("/graph-id/decline"));
}

/// The uid of an occurrence finds the series, and a DELETE there removes every event.
#[tokio::test]
async fn deleting_one_occurrence_never_reaches_its_series() {
    let one_day = WantedEvent {
        occurrence_start: Some(utc(12, 15, 7, 30)),
        ..wanted("list-id", Some("uid-1"))
    };
    let gone = calendar(vec![
        (404, json!({})),
        (200, json!({"value": [{"id": "master"}]})),
        (200, json!({"value": []})),
    ]);
    assert!(gone.delete_event(&one_day).await.is_err());
    assert_eq!(gone.transport.sent.lock().unwrap().len(), 3);

    let found = calendar(vec![
        (404, json!({})),
        (200, json!({"value": [{"id": "master"}]})),
        (
            200,
            json!({"value": [{"id": "occurrence", "start": occurrence()["start"]}]}),
        ),
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (204, Value::Null),
    ]);
    found.delete_event(&one_day).await.unwrap();
    let sent = found.transport.sent.lock().unwrap();
    assert_eq!(sent[5].method, Method::Delete);
    assert!(sent[5].url.ends_with("/occurrence"));
}

/// Where the replies went that were sent.
fn replies(calendar: &Calendar<Scripted>) -> Vec<String> {
    let sent = calendar.transport.sent.lock().unwrap();
    sent.iter()
        .filter(|request| request.method != Method::Get)
        .map(|request| request.url.split("/me/events/").nth(1).unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_reply_to_the_series_goes_to_the_series_of_the_occurrence() {
    let calendar = calendar(vec![
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (202, Value::Null),
    ]);
    // The list's own series id can be one of another calendar, so it is not used.
    let one_day = WantedEvent {
        series_master_id: Some("other-master".into()),
        ..wanted("occurrence", Some("uid-1"))
    };
    calendar
        .respond_to_series(&one_day, Reply::Accept, true, "ok")
        .await
        .unwrap();
    assert_eq!(replies(&calendar), ["master/accept"]);
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[2].url.contains("/events/master?"));
    assert_eq!(
        sent[3].body,
        Some(json!({"comment": "ok", "sendResponse": true}))
    );
}

#[tokio::test]
async fn a_reply_to_the_series_of_an_unknown_id_looks_the_occurrence_up() {
    let calendar = calendar(vec![
        (404, json!({})),
        (200, json!({"value": [occurrence()]})),
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (202, Value::Null),
    ]);
    let one_day = WantedEvent {
        series_master_id: Some("list-master".into()),
        occurrence_start: Some(utc(12, 15, 7, 30)),
        ..wanted("list-id", Some("uid-1"))
    };
    calendar
        .respond_to_series(&one_day, Reply::Decline, false, "")
        .await
        .unwrap();
    assert_eq!(replies(&calendar), ["master/decline"]);
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[1].url.contains("/events/list-master/instances?"));
    assert!(sent[4].url.contains("/events/master?"));
}

#[tokio::test]
async fn a_reply_to_the_series_is_not_sent_without_a_series_in_the_own_calendar() {
    let single = event("occurrence", "singleInstance", utc(12, 15, 7, 30), 15);
    let mut not_a_series = master();
    not_a_series["type"] = json!("singleInstance");
    let listed = || (200, json!({"value": [{"id": "occurrence"}]}));
    for answers in [
        // A copy in another calendar.
        vec![(200, occurrence()), (200, json!({"value": []}))],
        vec![(200, single), listed()],
        vec![(200, occurrence()), listed(), (200, not_a_series)],
        vec![(200, occurrence()), listed(), (404, json!({}))],
    ] {
        let calendar = calendar(answers);
        let one_day = wanted("occurrence", Some("uid-1"));
        let sent = calendar
            .respond_to_series(&one_day, Reply::Accept, true, "")
            .await;
        assert!(sent.is_err());
        assert!(replies(&calendar).is_empty());
        assert!(calendar.transport.answers.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_refused_reply_to_the_series_is_an_error_and_not_sent_again() {
    let calendar = calendar(vec![
        (200, occurrence()),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (404, json!({})),
    ]);
    let one_day = wanted("occurrence", Some("uid-1"));
    let sent = calendar
        .respond_to_series(&one_day, Reply::Accept, true, "")
        .await;
    assert!(sent.is_err());
    assert_eq!(replies(&calendar), ["master/accept"]);
}

#[tokio::test]
async fn an_all_day_event_is_looked_for_over_its_first_day() {
    let mut day = event("occurrence", "occurrence", utc(12, 15, 0, 0), 3 * 24 * 60);
    day["seriesMasterId"] = json!("master");
    day["isAllDay"] = json!(true);
    let calendar = calendar(vec![
        (200, day),
        (200, json!({"value": [{"id": "occurrence"}]})),
        (200, master()),
        (202, Value::Null),
    ]);
    calendar
        .respond_to_series(&wanted("occurrence", None), Reply::Accept, true, "")
        .await
        .unwrap();
    let sent = calendar.transport.sent.lock().unwrap();
    assert!(sent[1].url.contains("endDateTime=2026-12-16T00%3A00%3A00Z"));
}
