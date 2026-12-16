//! Moving or resizing a meeting on the calendar's hour grid with the pointer.
//!
//! All minutes count from the grid's midnight, as in [`crate::slot_select`].

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};

use crate::week_grid::{MINUTES_PER_DAY, local_midnight};

/// Finest step a drag snaps to, also on a coarser grid; the shortest length an edge can make.
pub const DRAG_STEP_MINUTES: i64 = 15;
/// An event of a whole day leaves the hour grid, so a dragged edge stops a step before.
const LONGEST_MINUTES: i64 = MINUTES_PER_DAY - DRAG_STEP_MINUTES;
/// Pointer travel that turns a press into a drag, so a click never moves a meeting.
pub const DRAG_THRESHOLD: f32 = 5.;
/// How far a grip reaches outside its block, where no other block is.
const GRIP_OUTSIDE: f32 = 4.;
/// The height a grip should have in all.
const GRIP_HEIGHT: f32 = 8.;
const GRIP_INSIDE: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPart {
    Whole,
    Start,
    End,
}

/// A block's place in its day column: pixels from the top, shares of the width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// How far the grips of `block` reach above and below it. Neighbours share the gap between them,
/// so no grip lies on another block.
pub fn room_around(block: &Area, others: impl Iterator<Item = Area>) -> (f32, f32) {
    let (mut above, mut below) = (GRIP_OUTSIDE, GRIP_OUTSIDE);
    let beside = |other: &Area| {
        other.left >= block.right - f32::EPSILON || other.right <= block.left + f32::EPSILON
    };
    for other in others.filter(|other| !beside(other)) {
        if other.top < block.top {
            above = above.min(((block.top - other.bottom) / 2.).max(0.));
        } else {
            below = below.min(((other.top - block.bottom) / 2.).max(0.));
        }
    }
    (above, below)
}

/// The strips along a block's top and bottom that resize it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Grips {
    /// Reach outside the block.
    pub above: f32,
    pub below: f32,
    /// Reach into the block. None where the meeting goes on in the next column.
    pub top: Option<f32>,
    pub bottom: Option<f32>,
}

impl Grips {
    /// For a block of `height` with `room` above and below it. At least a third of it stays free
    /// to move the meeting by.
    pub fn new(height: f32, room: (f32, f32), starts_here: bool, ends_here: bool) -> Self {
        let inside = |outside: f32| {
            (GRIP_HEIGHT - outside)
                .max(GRIP_INSIDE.min(height / 4.))
                .min(height / 3.)
        };
        Grips {
            above: if starts_here { room.0 } else { 0. },
            below: if ends_here { room.1 } else { 0. },
            top: starts_here.then(|| inside(room.0)),
            bottom: ends_here.then(|| inside(room.1)),
        }
    }

    /// The part of a block that a press `y` below its top takes.
    pub fn part_at(&self, y: f32, height: f32) -> DragPart {
        if self.bottom.is_some_and(|reach| y >= height - reach) {
            DragPart::End
        } else if self.top.is_some_and(|reach| y < reach) {
            DragPart::Start
        } else {
            DragPart::Whole
        }
    }
}

/// Where a meeting sits on the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The day it starts on.
    pub date: NaiveDate,
    pub start_minute: i64,
    /// Past [`MINUTES_PER_DAY`] for a meeting over midnight.
    pub end_minute: i64,
}

impl Placement {
    pub fn of(start: DateTime<Utc>, end: DateTime<Utc>, offset: FixedOffset) -> Self {
        let date = start.with_timezone(&offset).date_naive();
        let midnight = local_midnight(date, offset);
        let start_minute = (start - midnight).num_minutes();
        Placement {
            date,
            start_minute,
            end_minute: (end - midnight).num_minutes().max(start_minute + 1),
        }
    }

    /// First and last minute of the part that lies on `date`.
    pub fn on_day(&self, date: NaiveDate) -> Option<(i64, i64)> {
        let midnight = (date - self.date).num_days() * MINUTES_PER_DAY;
        let start = (self.start_minute - midnight).max(0);
        let end = (self.end_minute - midnight).min(MINUTES_PER_DAY);
        (start < end).then_some((start, end))
    }

    fn crosses_midnight(&self) -> bool {
        self.end_minute > MINUTES_PER_DAY
    }

    /// The meeting's times after moving from here to `target`. An edge that stays keeps its
    /// seconds.
    pub fn times_at(
        &self,
        target: &Placement,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> (DateTime<Utc>, DateTime<Utc>) {
        let days = target.date - self.date;
        let start_shift = target.start_minute - self.start_minute;
        let mut end_shift = target.end_minute - self.end_minute;
        // An event without a length is drawn a minute long; its dragged end starts at the real one.
        if start == end && start_shift == 0 && end_shift != 0 {
            end_shift += 1;
        }
        (
            start + days + Duration::minutes(start_shift),
            end + days + Duration::minutes(end_shift),
        )
    }
}

/// A press on a meeting that is still held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventDrag {
    pub part: DragPart,
    pub from: Placement,
    /// The column of the press. Over midnight that can be the day after `from.date`.
    pub grabbed_on: NaiveDate,
    /// Pointer position at the press, in minutes after midnight.
    pub grabbed_at: f32,
}

impl EventDrag {
    /// The meeting's place with the pointer at `pointer_minute` in the column of `date`.
    pub fn placed(&self, pointer_minute: f32, date: NaiveDate) -> Placement {
        let travel = pointer_minute - self.grabbed_at;
        let Placement {
            start_minute,
            end_minute,
            ..
        } = self.from;
        // An edge stays in its own column, so it never needs a press in another day.
        let over_midnight = self.from.crosses_midnight();
        match self.part {
            DragPart::Whole => {
                let length = end_minute - start_minute;
                let mut start = snapped(start_minute, travel);
                // One over midnight may slide to the day before or after, one in a day stays in it.
                if !over_midnight {
                    start = start.clamp(0, MINUTES_PER_DAY - length);
                }
                let days = Duration::days(start.div_euclid(MINUTES_PER_DAY));
                let start_minute = start.rem_euclid(MINUTES_PER_DAY);
                Placement {
                    date: self.from.date + (date - self.grabbed_on) + days,
                    start_minute,
                    end_minute: start_minute + length,
                }
            }
            DragPart::Start => Placement {
                start_minute: edge(start_minute, travel, |start| {
                    start
                        .min(end_minute.min(MINUTES_PER_DAY) - DRAG_STEP_MINUTES)
                        .max(end_minute - LONGEST_MINUTES)
                        .max(0)
                }),
                ..self.from
            },
            DragPart::End => {
                let midnight = if over_midnight { MINUTES_PER_DAY } else { 0 };
                Placement {
                    end_minute: edge(end_minute, travel, |end| {
                        end.max(midnight)
                            .max(start_minute + DRAG_STEP_MINUTES)
                            .min(midnight + MINUTES_PER_DAY)
                            .min(start_minute + LONGEST_MINUTES)
                    }),
                    ..self.from
                }
            }
        }
    }
}

/// `minute` moved by `travel` to the nearest step. Less than half a step leaves it alone, so a
/// meeting at 9:10 does not jump when it only changes the day.
fn snapped(minute: i64, travel: f32) -> i64 {
    let step = DRAG_STEP_MINUTES as f32;
    if travel.abs() < step / 2. {
        return minute;
    }
    ((minute as f32 + travel) / step).round() as i64 * DRAG_STEP_MINUTES
}

/// [`snapped`] within `limits`, which do not touch an edge that stays: a meeting shorter than the
/// step keeps its length until the edge really moves.
fn edge(minute: i64, travel: f32, limits: impl Fn(i64) -> i64) -> i64 {
    let moved = snapped(minute, travel);
    if moved == minute {
        minute
    } else {
        limits(moved)
    }
}

/// The day column under `x`, counted from the first column's left side.
pub fn column_at(x: f32, width: f32, columns: usize) -> usize {
    if width <= 0. || columns == 0 {
        return 0;
    }
    ((x / width * columns as f32).max(0.) as usize).min(columns - 1)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn drag(part: DragPart, start_minute: i64, end_minute: i64) -> EventDrag {
        EventDrag {
            part,
            from: Placement {
                date: day(15),
                start_minute,
                end_minute,
            },
            grabbed_on: day(15),
            grabbed_at: start_minute as f32,
        }
    }

    fn minutes(placement: Placement) -> (i64, i64) {
        (placement.start_minute, placement.end_minute)
    }

    #[test]
    fn a_move_snaps_the_start_and_keeps_the_length() {
        let drag = drag(DragPart::Whole, 550, 570);
        assert_eq!(minutes(drag.placed(550. + 7., day(15))), (550, 570));
        assert_eq!(minutes(drag.placed(550. + 20., day(15))), (570, 590));
        let other_day = drag.placed(551., day(17));
        assert_eq!((other_day.date, minutes(other_day)), (day(17), (550, 570)));
    }

    #[test]
    fn a_move_stays_inside_the_day() {
        let drag = drag(DragPart::Whole, 60, 120);
        assert_eq!(minutes(drag.placed(-500., day(15))), (0, 60));
        assert_eq!(
            minutes(drag.placed(5000., day(15))),
            (MINUTES_PER_DAY - 60, MINUTES_PER_DAY)
        );
    }

    #[test]
    fn an_edge_moves_alone_and_stops_at_the_shortest_length() {
        let end = drag(DragPart::End, 510, 525);
        assert_eq!(minutes(end.placed(510. + 16., day(15))), (510, 540));
        assert_eq!(minutes(end.placed(510. - 200., day(15))), (510, 525));
        // Another column does not matter for an edge.
        assert_eq!(end.placed(526., day(17)).date, day(15));
        let start = drag(DragPart::Start, 540, 600);
        assert_eq!(minutes(start.placed(540. - 31., day(15))), (510, 600));
        assert_eq!(minutes(start.placed(540. + 300., day(15))), (585, 600));
    }

    #[test]
    fn a_meeting_shorter_than_the_step_only_grows_when_its_edge_moves() {
        let end = drag(DragPart::End, 540, 545);
        assert_eq!(minutes(end.placed(543., day(15))), (540, 545));
        assert_eq!(minutes(end.placed(550., day(15))), (540, 555));
    }

    #[test]
    fn a_still_meeting_keeps_its_exact_times() {
        let from = drag(DragPart::Whole, 510, 525).from;
        let start = Utc.with_ymd_and_hms(2026, 12, 15, 7, 30, 20).unwrap();
        let end = start + Duration::minutes(15);
        assert_eq!(from.times_at(&from, start, end), (start, end));
        let target = Placement {
            date: day(16),
            start_minute: 540,
            end_minute: 570,
        };
        assert_eq!(
            from.times_at(&target, start, end),
            (
                start + Duration::days(1) + Duration::minutes(30),
                end + Duration::days(1) + Duration::minutes(45)
            )
        );
    }

    #[test]
    fn a_meeting_over_midnight_moves_by_either_part() {
        let mut night = drag(DragPart::Whole, 22 * 60, 26 * 60);
        let moved = night.placed(22. * 60. + 60., day(16));
        assert_eq!((moved.date, minutes(moved)), (day(16), (23 * 60, 27 * 60)));
        // Held by its part after midnight, in the column of the next day.
        (night.grabbed_on, night.grabbed_at) = (day(16), 60.);
        let moved = night.placed(30., day(17));
        assert_eq!(moved.date, day(16));
        assert_eq!(minutes(moved), (21 * 60 + 30, 25 * 60 + 30));
        // Pulled down in that column it ends up inside that day.
        let moved = night.placed(60. + 360., day(16));
        assert_eq!((moved.date, minutes(moved)), (day(16), (4 * 60, 8 * 60)));
    }

    #[test]
    fn an_edge_never_makes_a_whole_day() {
        let mut end = drag(DragPart::End, 22 * 60, 26 * 60);
        (end.grabbed_on, end.grabbed_at) = (day(16), 120.);
        let longest = end.placed(23. * 60., day(16));
        assert_eq!(minutes(longest), (22 * 60, 22 * 60 + LONGEST_MINUTES));
        let start = drag(DragPart::Start, 60, MINUTES_PER_DAY);
        assert_eq!(minutes(start.placed(-30., day(15))), (15, MINUTES_PER_DAY));
    }

    #[test]
    fn the_edges_of_a_meeting_over_midnight_stay_in_their_columns() {
        let mut end = drag(DragPart::End, 22 * 60, 26 * 60);
        (end.grabbed_on, end.grabbed_at) = (day(16), 120.);
        assert_eq!(minutes(end.placed(180., day(16))), (22 * 60, 27 * 60));
        assert_eq!(minutes(end.placed(-200., day(16))), (22 * 60, 24 * 60));
        let start = drag(DragPart::Start, 22 * 60, 26 * 60);
        let late = start.placed(22. * 60. + 300., day(15));
        assert_eq!(minutes(late), (24 * 60 - 15, 26 * 60));
    }

    #[test]
    fn a_meeting_over_midnight_has_a_part_on_each_day() {
        let offset = FixedOffset::east_opt(3600).unwrap();
        let start = Utc.with_ymd_and_hms(2026, 12, 15, 21, 0, 0).unwrap();
        let night = Placement::of(start, start + Duration::hours(4), offset);
        assert_eq!((night.date, minutes(night)), (day(15), (1320, 1560)));
        assert_eq!(night.on_day(day(15)), Some((1320, 1440)));
        assert_eq!(night.on_day(day(16)), Some((0, 120)));
        assert_eq!(night.on_day(day(17)), None);
        let until_midnight = Placement::of(start, start + Duration::hours(2), offset);
        assert_eq!(until_midnight.on_day(day(16)), None);
    }

    fn area(top: f32, bottom: f32, left: f32, right: f32) -> Area {
        Area {
            top,
            bottom,
            left,
            right,
        }
    }

    #[test]
    fn a_small_block_has_two_grips_and_a_middle() {
        for room in [(GRIP_OUTSIDE, GRIP_OUTSIDE), (1., 1.), (0., 0.)] {
            let grips = Grips::new(14., room, true, true);
            assert_eq!(grips.part_at(-room.0, 14.), DragPart::Start);
            assert_eq!(grips.part_at(2., 14.), DragPart::Start);
            assert_eq!(grips.part_at(7., 14.), DragPart::Whole);
            assert_eq!(grips.part_at(12., 14.), DragPart::End);
            assert_eq!(grips.part_at(14. + room.1, 14.), DragPart::End);
            let middle = 14. - grips.top.unwrap() - grips.bottom.unwrap();
            assert!(middle >= 14. / 3. - 0.01, "{room:?}: {middle}");
        }
    }

    #[test]
    fn a_tall_block_keeps_thin_grips() {
        let grips = Grips::new(120., (GRIP_OUTSIDE, GRIP_OUTSIDE), true, true);
        assert_eq!((grips.top, grips.bottom), (Some(6.), Some(6.)));
        let first_part = Grips::new(120., (GRIP_OUTSIDE, GRIP_OUTSIDE), true, false);
        assert_eq!((first_part.below, first_part.bottom), (0., None));
        assert_eq!(first_part.part_at(119., 120.), DragPart::Whole);
    }

    #[test]
    fn grips_never_reach_onto_another_block() {
        let block = area(100., 114., 0., 0.5);
        assert_eq!(
            room_around(&block, [].into_iter()),
            (GRIP_OUTSIDE, GRIP_OUTSIDE)
        );
        let above = area(50., 98., 0., 1.);
        let overlapping = area(110., 160., 0., 0.5);
        let beside = area(90., 130., 0.5, 1.);
        let room = room_around(&block, [above, overlapping, beside].into_iter());
        assert_eq!(room, (1., 0.));
    }

    #[test]
    fn an_event_without_a_length_gets_the_shown_end() {
        let offset = FixedOffset::east_opt(0).unwrap();
        let start = Utc.with_ymd_and_hms(2026, 12, 15, 10, 0, 0).unwrap();
        let from = Placement::of(start, start, offset);
        let longer = Placement {
            end_minute: 10 * 60 + 15,
            ..from
        };
        let end = start + Duration::minutes(15);
        assert_eq!(from.times_at(&longer, start, start), (start, end));
        let later = Placement {
            start_minute: from.start_minute + 30,
            end_minute: from.end_minute + 30,
            ..from
        };
        let moved = start + Duration::minutes(30);
        assert_eq!(from.times_at(&later, start, start), (moved, moved));
    }

    #[test]
    fn the_pointer_picks_the_nearest_column() {
        assert_eq!(column_at(-20., 500., 5), 0);
        assert_eq!(column_at(250., 500., 5), 2);
        assert_eq!(column_at(900., 500., 5), 4);
        assert_eq!(column_at(10., 0., 5), 0);
    }
}
