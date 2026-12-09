//! What the open conversation reloads or redraws when something changes.

use chrono::{DateTime, Utc};

/// Which rows a rebuild of an open flat or thread-list view loads after new messages pushed
/// loaded rows out of the newest `limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowLoad {
    /// The newest `limit` rows; the oldest loaded ones drop out.
    Newest,
    /// The rows of the wider query from this index on: every loaded row stays and the window
    /// grows only by what arrived.
    KeepFrom(usize),
    /// Every row from the oldest loaded one on, however many arrived.
    KeepAll,
}

/// `wider` holds the times of the newest `limit + headroom` rows, oldest first; `keep_from` is
/// the oldest loaded row. The window keeps its rows when what arrived fits one headroom, or when
/// the user is scrolled up reading older rows that must not move. Otherwise, after a big
/// catch-up, it goes back to the newest `limit` so it does not stay hundreds of rows long.
/// At the bottom it also stops growing once `limit` is past twice `open_limit` (the rows a
/// fresh open loads), so small batches over a long session do not add up.
pub fn window_load(
    wider: &[DateTime<Utc>],
    limit: usize,
    headroom: usize,
    keep_from: DateTime<Utc>,
    scrolled_up: bool,
    open_limit: usize,
) -> WindowLoad {
    let newest_start = wider.len().saturating_sub(limit);
    if wider
        .get(newest_start)
        .is_none_or(|first| *first <= keep_from)
    {
        return WindowLoad::Newest;
    }
    if !scrolled_up && limit > 2 * open_limit {
        return WindowLoad::Newest;
    }
    // The wider query reached the oldest loaded row, or holds every row there is.
    let covered = wider.len() < limit + headroom || wider.first().is_some_and(|t| *t <= keep_from);
    if covered {
        WindowLoad::KeepFrom(wider.partition_point(|t| *t < keep_from))
    } else if scrolled_up {
        WindowLoad::KeepAll
    } else {
        WindowLoad::Newest
    }
}

/// Whether a presence change of `changed` people can change what the conversation shows: the
/// open chat's members, the authors of its loaded messages and me.
pub fn presence_concerns<'a>(
    changed: &[String],
    me: Option<&str>,
    members: impl IntoIterator<Item = &'a str>,
    authors: impl IntoIterator<Item = &'a str>,
) -> bool {
    let is_changed = |user_id: &str| changed.iter().any(|changed| changed == user_id);
    !changed.is_empty()
        && (me.is_some_and(is_changed)
            || members.into_iter().any(is_changed)
            || authors.into_iter().any(is_changed))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn at(minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 8, 9, minute, 0).unwrap()
    }

    fn times(minutes: std::ops::Range<u32>) -> Vec<DateTime<Utc>> {
        minutes.map(at).collect()
    }

    /// Twice this is at least every limit in the older tests, so the growth cap stays out of them.
    const OPEN: usize = 10;

    #[test]
    fn a_few_arrivals_keep_every_loaded_row() {
        // Loaded 10..20 (limit 10), three arrived: the wider query of 15 reaches back to 10.
        let wider = times(8..23);
        assert_eq!(
            window_load(&wider, 10, 5, at(10), false, OPEN),
            WindowLoad::KeepFrom(2)
        );
        // The store holds fewer rows than the wider query asked for.
        let all = times(10..23);
        assert_eq!(
            window_load(&all, 10, 5, at(10), false, OPEN),
            WindowLoad::KeepFrom(0)
        );
    }

    #[test]
    fn nothing_dropped_loads_the_newest() {
        // Paging older raised the limit: the newest 20 already start before the oldest loaded.
        let wider = times(0..25);
        assert_eq!(
            window_load(&wider, 20, 5, at(10), false, OPEN),
            WindowLoad::Newest
        );
        assert_eq!(
            window_load(&[], 10, 5, at(10), false, OPEN),
            WindowLoad::Newest
        );
    }

    #[test]
    fn a_big_catch_up_goes_back_to_the_newest_unless_scrolled_up() {
        // Loaded from 10, forty arrived: the wider query of 15 does not reach back to 10.
        let wider = times(45..60);
        assert_eq!(
            window_load(&wider, 10, 5, at(10), false, OPEN),
            WindowLoad::Newest
        );
        assert_eq!(
            window_load(&wider, 10, 5, at(10), true, OPEN),
            WindowLoad::KeepAll
        );
    }

    #[test]
    fn a_long_session_at_the_bottom_stops_growing_past_twice_the_open_limit() {
        // Small batches grew the limit to 25 (open limit 10); loaded from 25, a few arrived.
        let wider = times(8..53);
        assert_eq!(
            window_load(&wider, 25, 20, at(25), false, 10),
            WindowLoad::Newest
        );
        // Scrolled up, the rows stay whatever the limit.
        assert_eq!(
            window_load(&wider, 25, 20, at(25), true, 10),
            WindowLoad::KeepFrom(17)
        );
        // Up to twice the open limit, small batches are still kept.
        let wider = times(13..53);
        assert_eq!(
            window_load(&wider, 20, 20, at(30), false, 10),
            WindowLoad::KeepFrom(17)
        );
    }

    #[test]
    fn presence_counts_only_people_shown() {
        let changed = vec!["a".to_owned()];
        assert!(presence_concerns(&changed, Some("a"), [], []));
        assert!(presence_concerns(&changed, None, ["b", "a"], []));
        assert!(presence_concerns(&changed, None, [], ["a"]));
        assert!(!presence_concerns(&changed, Some("me"), ["b"], ["c"]));
        assert!(!presence_concerns(&[], Some("a"), ["a"], ["a"]));
    }
}
