//! Moving or resizing a meeting on the calendar's hour grid with the pointer.
//!
//! All minutes count from the grid's midnight, as in [`crate::slot_select`].

use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::week_grid::MINUTES_PER_DAY;

/// Finest step a drag snaps to, also on a coarser grid; the shortest length an edge can make.
pub const DRAG_STEP_MINUTES: i64 = 15;
/// Pointer travel that turns a press into a drag, so a click never moves a meeting.
pub const DRAG_THRESHOLD: f32 = 5.;
pub const EDGE_HEIGHT: f32 = 6.;
/// Below this height only the bottom edge resizes, so the block can still be picked up.
const BOTH_EDGES_HEIGHT: f32 = 28.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPart {
    Whole,
    Start,
    End,
}

/// The part of a block that a press `y` below its top takes.
pub fn part_at(y: f32, height: f32) -> DragPart {
    if y >= height - EDGE_HEIGHT {
        DragPart::End
    } else if y < EDGE_HEIGHT && has_top_edge(height) {
        DragPart::Start
    } else {
        DragPart::Whole
    }
}

pub fn has_top_edge(height: f32) -> bool {
    height >= BOTH_EDGES_HEIGHT
}

/// Where a meeting sits on the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub date: NaiveDate,
    pub start_minute: i64,
    pub end_minute: i64,
}

impl Placement {
    /// The meeting's times after moving from here to `target`. An edge that stays keeps its
    /// seconds.
    pub fn times_at(
        &self,
        target: &Placement,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> (DateTime<Utc>, DateTime<Utc>) {
        let days = target.date - self.date;
        (
            start + days + Duration::minutes(target.start_minute - self.start_minute),
            end + days + Duration::minutes(target.end_minute - self.end_minute),
        )
    }
}

/// A press on a meeting that is still held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventDrag {
    pub part: DragPart,
    pub from: Placement,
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
        match self.part {
            DragPart::Whole => {
                let length = end_minute - start_minute;
                let start = snapped(start_minute, travel).clamp(0, MINUTES_PER_DAY - length);
                Placement {
                    date,
                    start_minute: start,
                    end_minute: start + length,
                }
            }
            DragPart::Start => Placement {
                start_minute: edge(start_minute, travel, |start| {
                    start.min(end_minute - DRAG_STEP_MINUTES).max(0)
                }),
                ..self.from
            },
            DragPart::End => Placement {
                end_minute: edge(end_minute, travel, |end| {
                    end.max(start_minute + DRAG_STEP_MINUTES)
                        .min(MINUTES_PER_DAY)
                }),
                ..self.from
            },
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
    fn small_blocks_resize_only_at_the_bottom() {
        assert_eq!(part_at(2., 60.), DragPart::Start);
        assert_eq!(part_at(30., 60.), DragPart::Whole);
        assert_eq!(part_at(57., 60.), DragPart::End);
        assert_eq!(part_at(2., 22.), DragPart::Whole);
        assert_eq!(part_at(20., 22.), DragPart::End);
    }

    #[test]
    fn the_pointer_picks_the_nearest_column() {
        assert_eq!(column_at(-20., 500., 5), 0);
        assert_eq!(column_at(250., 500., 5), 2);
        assert_eq!(column_at(900., 500., 5), 4);
        assert_eq!(column_at(10., 0., 5), 0);
    }
}
