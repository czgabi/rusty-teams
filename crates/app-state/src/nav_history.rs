//! Back and forward through the places the main window showed, like a browser (Teams has the same
//! arrows in its title bar, and the mouse side buttons step through them). A place is the rail
//! tab, the chat or channel open in it and the channel thread open in that channel.
//!
//! Only the running process keeps the history: an org switch restarts the app (ADR 0017), so the
//! other org starts with an empty one. Dialogs, search, quick views and new-chat drafts are not
//! places.
use crate::app_state::Selection;
use crate::last_view::{ShownView, SidebarTab};

/// Places kept; the oldest one goes first.
pub const MAX_ENTRIES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub tab: SidebarTab,
    pub open: Option<Selection>,
    /// Root message of the thread open in the channel `open`.
    pub thread: Option<String>,
}

impl Place {
    /// What the main window shows: `shown` (tab and thread) with the open conversation.
    pub fn shown(shown: &ShownView, selection: Option<&Selection>) -> Place {
        let open = selection.filter(|_| shown.tab.shows_conversation());
        Place {
            tab: shown.tab,
            thread: shown.thread_in(open),
            open: open.cloned(),
        }
    }
}

#[derive(Debug, Default)]
pub struct NavHistory {
    entries: Vec<Place>,
    index: usize,
    /// The place a step went to, until the window shows it.
    arriving: Option<Place>,
}

impl NavHistory {
    /// Notes the place the window shows now. A new place drops the places ahead (browser rule);
    /// the place a back or forward step went to adds nothing.
    pub fn record(&mut self, place: Place) {
        if let Some(target) = self.arriving.take() {
            if place != target {
                // The step could not show all of it (a tab that is off now): keep what it showed.
                self.entries[self.index] = place;
                self.collapse_around(self.index);
            }
            return;
        }
        if self.entries.get(self.index) == Some(&place) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.index + 1);
        }
        self.entries.push(place);
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    /// The window shows no place (a list tab before anything opened): a step that led there has
    /// arrived all the same.
    pub fn record_nothing(&mut self) {
        self.arriving = None;
    }

    pub fn can_go(&self, direction: Direction) -> bool {
        match direction {
            Direction::Back => self.index > 0,
            Direction::Forward => self.index + 1 < self.entries.len(),
        }
    }

    /// Steps to the next place in `direction` that still exists (`exists`: its chat or channel is
    /// still in the lists). Places that are gone are dropped on the way. `None` when there is no
    /// such place; the history stays where it is then.
    pub fn step(&mut self, direction: Direction, exists: impl Fn(&Place) -> bool) -> Option<Place> {
        loop {
            let target = match direction {
                Direction::Back => self.index.checked_sub(1)?,
                Direction::Forward => {
                    Some(self.index + 1).filter(|next| *next < self.entries.len())?
                }
            };
            if exists(&self.entries[target]) {
                self.index = target;
                let place = self.entries[target].clone();
                self.arriving = Some(place.clone());
                return Some(place);
            }
            self.entries.remove(target);
            if target < self.index {
                self.index -= 1;
            }
            self.collapse_around(target.min(self.entries.len().saturating_sub(1)));
        }
    }

    /// Merges the same place twice in a row around `at` (after an entry changed or one between
    /// two equal places was dropped).
    fn collapse_around(&mut self, at: usize) {
        for first in [at.saturating_sub(1), at] {
            if first + 1 < self.entries.len() && self.entries[first] == self.entries[first + 1] {
                self.entries.remove(first + 1);
                if self.index > first {
                    self.index -= 1;
                }
            }
        }
    }

    #[cfg(test)]
    fn index(&self) -> usize {
        self.index
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(tab: SidebarTab, thread: Option<(&str, &str)>) -> ShownView {
        ShownView {
            tab,
            thread: thread.map(|(channel, root)| (channel.to_owned(), root.to_owned())),
            ..ShownView::default()
        }
    }

    fn chat(id: &str) -> Place {
        Place::shown(
            &view(SidebarTab::Chats, None),
            Some(&Selection::Chat(id.to_owned())),
        )
    }

    fn channel(id: &str) -> Place {
        Place::shown(
            &view(SidebarTab::Channels, None),
            Some(&Selection::Channel(id.to_owned())),
        )
    }

    fn thread(id: &str, root: &str) -> Place {
        Place::shown(
            &view(SidebarTab::Channels, Some((id, root))),
            Some(&Selection::Channel(id.to_owned())),
        )
    }

    fn calendar() -> Place {
        Place::shown(&view(SidebarTab::Calendar, None), None)
    }

    fn all(_: &Place) -> bool {
        true
    }

    fn history(places: &[Place]) -> NavHistory {
        let mut history = NavHistory::default();
        for place in places {
            history.record(place.clone());
        }
        history
    }

    /// Steps like the shell does: the window then shows the place and reports it.
    fn go(history: &mut NavHistory, direction: Direction) -> Option<Place> {
        let place = history.step(direction, all)?;
        history.record(place.clone());
        Some(place)
    }

    #[test]
    fn back_and_forward_walk_the_places_without_adding_any() {
        let mut history = history(&[chat("a"), chat("b"), calendar()]);
        assert!(!history.can_go(Direction::Forward));
        assert_eq!(go(&mut history, Direction::Back), Some(chat("b")));
        assert_eq!(go(&mut history, Direction::Back), Some(chat("a")));
        assert_eq!(go(&mut history, Direction::Back), None);
        assert!(!history.can_go(Direction::Back));
        assert_eq!(go(&mut history, Direction::Forward), Some(chat("b")));
        assert_eq!(go(&mut history, Direction::Forward), Some(calendar()));
        assert_eq!(go(&mut history, Direction::Forward), None);
        assert_eq!(history.len(), 3);
    }

    #[test]
    fn a_new_place_after_going_back_drops_the_places_ahead() {
        let mut history = history(&[chat("a"), chat("b"), chat("c")]);
        go(&mut history, Direction::Back);
        go(&mut history, Direction::Back);
        history.record(channel("x"));
        assert!(!history.can_go(Direction::Forward));
        assert_eq!(history.len(), 2);
        assert_eq!(go(&mut history, Direction::Back), Some(chat("a")));
    }

    #[test]
    fn the_same_place_twice_is_one_entry() {
        let history = history(&[chat("a"), chat("a"), chat("b"), chat("b")]);
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn the_oldest_place_goes_past_the_cap() {
        let places: Vec<Place> = (0..MAX_ENTRIES + 5).map(|n| chat(&n.to_string())).collect();
        let mut history = history(&places);
        assert_eq!(history.len(), MAX_ENTRIES);
        assert_eq!(history.index(), MAX_ENTRIES - 1);
        let mut first = None;
        while let Some(place) = go(&mut history, Direction::Back) {
            first = Some(place);
        }
        assert_eq!(first, Some(chat("5")));
    }

    #[test]
    fn a_place_that_is_gone_is_skipped_and_dropped() {
        let mut history = history(&[chat("a"), chat("gone"), chat("b")]);
        let exists = |place: &Place| place != &chat("gone");
        assert_eq!(history.step(Direction::Back, exists), Some(chat("a")));
        history.record(chat("a"));
        assert_eq!(history.len(), 2);
        assert_eq!(go(&mut history, Direction::Forward), Some(chat("b")));
    }

    #[test]
    fn dropping_a_place_between_two_equal_ones_merges_them() {
        let mut history = history(&[chat("a"), chat("b"), chat("gone"), chat("b")]);
        let exists = |place: &Place| place != &chat("gone");
        assert_eq!(history.step(Direction::Back, exists), Some(chat("a")));
        history.record(chat("a"));
        assert_eq!(history.len(), 2);
        assert!(!history.can_go(Direction::Back));
        assert_eq!(go(&mut history, Direction::Forward), Some(chat("b")));
        assert!(!history.can_go(Direction::Forward));
    }

    #[test]
    fn nothing_left_keeps_the_history_where_it_is() {
        let mut history = history(&[chat("gone"), chat("b")]);
        assert_eq!(
            history.step(Direction::Back, |place| place == &chat("b")),
            None
        );
        assert_eq!(history.len(), 1);
        assert!(!history.can_go(Direction::Back));
        history.record(chat("b"));
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn a_step_that_shows_less_keeps_what_it_showed() {
        let mut history = history(&[chat("a"), thread("c", "1"), chat("b")]);
        assert_eq!(history.step(Direction::Back, all), Some(thread("c", "1")));
        // The thread could not open: the window shows the channel.
        history.record(channel("c"));
        assert!(history.can_go(Direction::Forward));
        assert_eq!(go(&mut history, Direction::Forward), Some(chat("b")));
        assert_eq!(go(&mut history, Direction::Back), Some(channel("c")));
    }

    #[test]
    fn threads_and_tabs_are_places() {
        let mut history = history(&[channel("c"), thread("c", "1"), calendar()]);
        assert_eq!(go(&mut history, Direction::Back), Some(thread("c", "1")));
        assert_eq!(go(&mut history, Direction::Back), Some(channel("c")));
    }

    #[test]
    fn the_calendar_and_calls_pages_ignore_the_selection_behind_them() {
        let selection = Selection::Chat("a".to_owned());
        assert_eq!(
            Place::shown(&view(SidebarTab::Calendar, None), Some(&selection)),
            calendar()
        );
        assert_eq!(
            Place::shown(&view(SidebarTab::Calls, None), Some(&selection)).open,
            None
        );
        let thread_elsewhere = view(SidebarTab::Channels, Some(("other", "1")));
        assert_eq!(
            Place::shown(&thread_elsewhere, Some(&Selection::Channel("c".to_owned()))).thread,
            None
        );
    }

    #[test]
    fn a_step_to_nothing_shown_still_arrives() {
        let mut history = history(&[chat("a"), chat("b")]);
        assert_eq!(history.step(Direction::Back, all), Some(chat("a")));
        history.record_nothing();
        history.record(chat("c"));
        assert_eq!(history.len(), 2);
        assert!(!history.can_go(Direction::Forward));
    }
}
