---
status: proposed
date: 2026-12-15
---

# ADR 0046: Dragging an event and editing a series ask first

## Context

[ADR 0044](0044-editing-a-meeting-sends-only-the-changes.md) lets the organizer edit a meeting, but an occurrence only alone, and the hour grid cannot move or resize anything. A wrong write here reaches other people's calendars or damages a series. What Microsoft documents:

- A PATCH of a series master changes every occurrence, and people get one mail for the master and one for each separately changed occurrence ([Update event](https://learn.microsoft.com/graph/api/event-update)).
- The recurrence range's `startDate` must be the date of the event's `start` ([recurrenceRange](https://learn.microsoft.com/graph/api/resources/recurrencerange)), so moving the master's date moves the whole series.
- New start or end times of a series delete its exceptions in Exchange ActiveSync 16 ([MS-ASCAL](https://learn.microsoft.com/openspecs/exchange_server_protocols/ms-ascal/2fa65985-90d4-4da7-9ddf-7966531927d7)). The Graph pages do not mention it, but a tool author's probes of consumer mailboxes saw changed and deleted occurrences come back there too ([outlook-mcp #83](https://github.com/mpalermiti/outlook-mcp/pull/83)). We have not tried it on a real account.
- `isOrganizer` says whether the calendar's owner organizes an event ([event](https://learn.microsoft.com/graph/api/resources/event)). The Teams list the grid loads can carry the organizer's name alone, without an address, also for the user's own events.
- Graph answers in UTC unless `Prefer: outlook.timezone` names a zone ([Get event](https://learn.microsoft.com/graph/api/event-get)).

## Decision

- An event of a series asks "Only this event" (default) or "All events in the series", for Edit and for a drag.
- A series takes the new time of day and length. Its first date and its pattern stay. Times are written in the zone the series was created in (`originalStartTimeZone`), because a UTC time would shift every occurrence by an hour after a daylight saving switch. A series in an unnamed custom zone, or whose first date does not match its pattern in that zone, is not written.
- A drag to another day is offered for "Only this event" alone. "Every day, but on Thursday" has no meaning, and for a weekly series it would need a new pattern and first date.
- A single event that starts to repeat gets start and end in a named zone too, checked against what Graph says the event's wall clock is in that zone.
- Dropping saves nothing. A dialog shows both times, reads the event (and its series) from Graph, and only then offers Save, or Send update when people are invited. It names the days that were changed or deleted on their own and can return to the series (`exceptionOccurrences`, `cancelledOccurrences`), or warns in general when Graph does not list them. Changing the time of such a series is still allowed, as the user can see what it costs.
- Right before the write the event is read once more. If time, people, title or pattern differ from what the dialog or form showed, or Graph does not say the user is the organizer, nothing is written. For a new series time, the list of days changed on their own must still be the one that was shown. Replies of attendees do not count as a change, so `changeKey` is not compared. The write carries the `@odata.etag` of that last read as `If-Match`; a 412 means the event changed in between. Graph does not document this for events, so the read stays the real check.
- The series form shows the time of the occurrence it was opened on, since the series' first day can lie on the other side of a daylight saving switch.
- A write goes out once, to exactly the id that was read. A lost or 5xx answer is reported as unclear, never repeated.
- An event is the user's own when Graph's `isOrganizer` says so. It is read for the shown days from the default calendar, whose owner is the user. Before the answer, or without one, only an event the Teams list itself marks as organized by the user, or one with the user's main address, counts as own. Everything else stays locked: a guess would offer a change that is refused later.
- Own Outlook events can be edited in the form, also over midnight and all-day. An all-day event keeps its days: Graph wants midnights in one zone there and does not say which one the event has.
- Own events shorter than a day can be dragged, also over midnight, unless a Google, CalDAV or ICS calendar shows them as well. A group calendar's copy does not count. An edge stays in its day column.
- Events from the account's other Outlook calendars and from group calendars are read-only, also with write access. There `isOrganizer` speaks about that calendar's owner.
- A locked event says why, on hover and in its details.
- A start or end the user did not touch is sent back as the moment it was, not as what the form shows: the hour a clock change repeats means two moments. An edited time in that hour stays on the side the event was on. If both times are in it, a new end is the next one after the start, and an end that is not after the start on the clock is refused.

## Consequences

- No "this and all following": Graph has no such call. It takes ending the old series and creating a new one, with a new join link and new invitations.
- A series time change costs about eight small reads, the opening of the dialog included.
- A series already stored in UTC keeps its UTC hour. The dialog says so; only Outlook can give it another zone.
- A single event whose time changes is still written in UTC, as in ADR 0044.
- The grid draws a week with one UTC offset ([ADR 0023](0023-calendar-slot-selection-for-new-meetings.md)), so a drag across a daylight saving switch lands an hour off. The dialog shows the time that gets saved.
- The month view, all-day and longer events, and Google, CalDAV and ICS events cannot be dragged.
- A series cannot take its new time from an occurrence during which the clocks change, in the user's zone or in the series' own. Another occurrence can. A drag that jumps over the switch is noticed in the user's zone alone, so with a series in a zone that switches on other days it can land an hour off.
- An own event outside the default calendar stays locked unless the Teams list marks it as own or names the main address.
- One more Graph read per calendar load.
