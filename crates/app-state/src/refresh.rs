//! Refresh (F5, the "..." menu): sync the chat list, folders and channel layout, check the live
//! connection, and catch up the open conversation and the calendar. The same refresh runs on its
//! own after the computer slept, and the open conversation catches up after a gap in live updates
//! (issue #42).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_base::ui_locale::{tr, tr_with};
use chrono::{DateTime, TimeDelta, Utc};
use gpui_kit::*;
use teams_core::RefreshOutcome;

use crate::app_state::AppState;
use crate::backend::{ConnectionState, LiveState};
use crate::notice::short_error;
use crate::runtime;

/// How often the wall clock is compared with the time the app saw pass.
const SLEEP_CHECK: Duration = Duration::from_secs(30);
/// A computer that slept longer than this gets the whole refresh when it wakes: the live
/// connection is gone by then, and whatever arrived came with no live event.
const SLEEP_REFRESH_AFTER: TimeDelta = TimeDelta::minutes(5);
/// A conversation caught up this recently is not fetched again by a reconnect or a wake.
const CATCH_UP_GAP: Duration = Duration::from_secs(10);
/// A wake refresh that failed (the network was not back yet) tries once more after this, or as
/// soon as the connection is online again.
const WAKE_RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct RefreshState {
    running: bool,
    /// Live updates worked once in this run: a later return to live follows a gap.
    had_live: bool,
    watching_sleep: bool,
    wake_retry_pending: bool,
    catch_ups: CatchUps,
    pub(crate) live_check: Option<Arc<tokio::sync::Notify>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    User,
    Wake,
    /// The one retry of a failed wake refresh.
    WakeRetry,
}

/// When each conversation was last caught up, so a burst of reconnects, lost-message reports
/// and a wake fetch it once.
#[derive(Default)]
pub struct CatchUps {
    last: HashMap<String, Instant>,
}

impl CatchUps {
    /// Whether `conversation_id` may be fetched now; a yes counts as its fetch.
    pub fn take(&mut self, conversation_id: &str, now: Instant) -> bool {
        self.last
            .retain(|_, at| now.duration_since(*at) < CATCH_UP_GAP);
        if self.last.contains_key(conversation_id) {
            return false;
        }
        self.last.insert(conversation_id.to_owned(), now);
        true
    }

    /// A fetch that runs whatever came before (the user's Refresh).
    pub fn note(&mut self, conversation_id: &str, now: Instant) {
        self.last.insert(conversation_id.to_owned(), now);
    }
}

/// Whether the time between two checks `SLEEP_CHECK` apart shows that the computer slept.
pub fn slept(last_check: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    let expected = TimeDelta::from_std(SLEEP_CHECK).unwrap_or_default();
    now - last_check > expected + SLEEP_REFRESH_AFTER
}

/// Whether live updates just came back after a gap (a reconnect, or messages the service
/// dropped): what arrived meanwhile has to be fetched. The first connect of a run is no gap.
pub fn live_gap_closed(had_live: bool, before: LiveState, now: LiveState) -> bool {
    match now {
        LiveState::MessageLoss => true,
        LiveState::Live => had_live && before != LiveState::MessageLoss,
        _ => false,
    }
}

/// The session waits for the user to sign in again: a refresh cannot help, the sign-in can.
pub fn sign_in_needed(connection: &ConnectionState, session_needs_sign_in: bool) -> bool {
    *connection == ConnectionState::LoginRequired || session_needs_sign_in
}

/// The notice a finished user refresh shows; `None` for one that found another running.
pub fn result_text(result: &Result<RefreshOutcome, String>) -> Option<String> {
    match result {
        Ok(RefreshOutcome::Refreshed(_)) => Some(tr("refresh.done")),
        Ok(RefreshOutcome::AlreadyRunning) => None,
        Err(reason) => Some(tr_with("refresh.failed", &[("reason", reason)])),
    }
}

impl AppState {
    /// The user's Refresh. A second press while one runs is ignored.
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.start_refresh(Trigger::User, cx);
    }

    fn start_refresh(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        let user = trigger == Trigger::User;
        if self.refresh.running {
            return;
        }
        let session_needs_sign_in = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.remote().session().needs_sign_in());
        if sign_in_needed(&self.connection, session_needs_sign_in) {
            if user {
                self.raise_notice(tr("auth.banner.sign_in_again"), None, cx);
            }
            return;
        }
        let Some(engine) = self.engine.clone() else {
            // Demo data has nothing to fetch.
            if user && self.mode.demo {
                self.raise_notice(tr("refresh.done"), None, cx);
            }
            return;
        };
        self.refresh.running = true;
        crate::diagnostics::record(format!("refresh: started ({trigger:?})"));
        if user {
            self.raise_notice(tr("refresh.running"), None, cx);
        }
        // Not live: retry now instead of waiting out the back-off. Live: make the socket prove
        // it still delivers; one that died in a sleep reconnects.
        let live_signal = if self.live == LiveState::Live {
            self.refresh.live_check.as_ref()
        } else {
            self.live_retry.as_ref()
        };
        if let Some(signal) = live_signal {
            signal.notify_one();
        }
        if let Some(nudge) = &self.calendar_nudge {
            let _ = nudge.send(());
        }
        let now = Instant::now();
        let catch_ups = &mut self.refresh.catch_ups;
        let open = self
            .selection
            .as_ref()
            .map(|selection| selection.conversation_id().to_owned())
            .filter(|conversation_id| {
                // Only the wake skips a conversation a reconnect just caught up.
                if trigger != Trigger::Wake {
                    catch_ups.note(conversation_id, now);
                    true
                } else {
                    catch_ups.take(conversation_id, now)
                }
            });
        let done = runtime::spawn(async move {
            engine
                .refresh_now(open.as_deref())
                .await
                .map_err(|error| short_error(&error))
        });
        cx.spawn(async move |this, cx| {
            let result = done.await.unwrap_or_else(|_| Err(tr("refresh.stopped")));
            this.update(cx, |state, cx| state.finish_refresh(trigger, result, cx))
                .ok();
        })
        .detach();
    }

    fn finish_refresh(
        &mut self,
        trigger: Trigger,
        result: Result<RefreshOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        self.refresh.running = false;
        match &result {
            Ok(RefreshOutcome::Refreshed(_)) => {
                crate::diagnostics::record("refresh: done".to_owned());
                self.last_sync = Some(Utc::now());
            }
            Ok(RefreshOutcome::AlreadyRunning) => {}
            Err(reason) => {
                crate::diagnostics::record(format!("refresh: failed: {reason}"));
                if trigger == Trigger::Wake {
                    self.refresh.wake_retry_pending = true;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(WAKE_RETRY_AFTER).await;
                        this.update(cx, |state, cx| state.retry_wake_refresh(cx))
                            .ok();
                    })
                    .detach();
                }
            }
        }
        if trigger == Trigger::User
            && let Some(text) = result_text(&result)
        {
            self.raise_notice(text, None, cx);
        }
    }

    /// Runs the one retry of a failed wake refresh, if it is still due. Also called when the
    /// connection comes online.
    pub(crate) fn retry_wake_refresh(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.refresh.wake_retry_pending) {
            self.start_refresh(Trigger::WakeRetry, cx);
        }
    }

    /// Called with every change of the live state.
    pub(crate) fn note_live_change(
        &mut self,
        before: LiveState,
        now: LiveState,
        cx: &mut Context<Self>,
    ) {
        let gap = live_gap_closed(self.refresh.had_live, before, now);
        self.refresh.had_live |= now == LiveState::Live;
        if gap {
            self.catch_up_open_conversation(cx);
        }
    }

    /// Fetches what is new in the open conversation; the view follows the engine's events.
    fn catch_up_open_conversation(&mut self, _cx: &mut Context<Self>) {
        let (Some(engine), Some(selection)) = (self.engine.clone(), self.selection.as_ref()) else {
            return;
        };
        let conversation_id = selection.conversation_id().to_owned();
        // A running refresh fetches it already.
        if self.refresh.running
            || !self
                .refresh
                .catch_ups
                .take(&conversation_id, Instant::now())
        {
            return;
        }
        runtime::handle().spawn(async move {
            let _ = engine.fetch_newer(&conversation_id).await;
        });
    }

    /// Starts once: compares the wall clock every `SLEEP_CHECK`; a computer that slept longer than
    /// `SLEEP_REFRESH_AFTER` gets the whole refresh when it wakes.
    pub(crate) fn watch_for_sleep(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.refresh.watching_sleep, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut last_check = Utc::now();
            loop {
                cx.background_executor().timer(SLEEP_CHECK).await;
                let now = Utc::now();
                let away = (now - last_check).num_minutes();
                let woke = slept(last_check, now);
                last_check = now;
                if !woke {
                    continue;
                }
                let alive = this.update(cx, |state, cx| {
                    crate::diagnostics::record(format!(
                        "refresh: the computer woke after about {away} min"
                    ));
                    state.start_refresh(Trigger::Wake, cx);
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use app_base::ui_locale::tr;
    use chrono::{DateTime, TimeDelta, Utc};
    use teams_core::{RefreshOutcome, SidebarSummary};

    use std::time::{Duration, Instant};

    use super::{CatchUps, live_gap_closed, result_text, sign_in_needed, slept};
    use crate::backend::{ConnectionState, LiveState};

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + TimeDelta::minutes(minutes)
    }

    #[test]
    fn a_long_gap_between_checks_means_the_computer_slept() {
        assert!(!slept(at(0), at(0) + TimeDelta::seconds(30)));
        assert!(!slept(at(0), at(5)));
        assert!(slept(at(0), at(6)));
        assert!(slept(at(0), at(3 * 24 * 60)));
        // A clock set back is no sleep.
        assert!(!slept(at(60), at(0)));
    }

    #[test]
    fn live_coming_back_after_a_gap_catches_up_but_the_first_connect_does_not() {
        use LiveState::*;
        assert!(!live_gap_closed(false, Connecting, Live));
        assert!(live_gap_closed(true, Connecting, Live));
        assert!(live_gap_closed(true, Reconnecting, Live));
        assert!(live_gap_closed(true, Live, MessageLoss));
        assert!(live_gap_closed(false, Live, MessageLoss));
        // Caught up when the loss was reported.
        assert!(!live_gap_closed(true, MessageLoss, Live));
        assert!(!live_gap_closed(true, Live, Reconnecting));
    }

    #[test]
    fn a_conversation_is_caught_up_at_most_once_in_ten_seconds() {
        let start = Instant::now();
        let mut catch_ups = CatchUps::default();
        assert!(catch_ups.take("a", start));
        assert!(!catch_ups.take("a", start + Duration::from_secs(9)));
        assert!(catch_ups.take("b", start + Duration::from_secs(9)));
        assert!(catch_ups.take("a", start + Duration::from_secs(10)));
        // The user's Refresh fetched it: a wake right after skips it.
        catch_ups.note("c", start);
        assert!(!catch_ups.take("c", start + Duration::from_secs(2)));
    }

    #[test]
    fn a_needed_sign_in_wins_over_the_refresh() {
        assert!(sign_in_needed(&ConnectionState::LoginRequired, false));
        assert!(sign_in_needed(&ConnectionState::Online, true));
        assert!(!sign_in_needed(&ConnectionState::Online, false));
        assert!(!sign_in_needed(&ConnectionState::Connecting, false));
    }

    #[test]
    fn a_finished_refresh_tells_its_result() {
        assert_eq!(
            result_text(&Ok(RefreshOutcome::Refreshed(SidebarSummary::default()))),
            Some(tr("refresh.done"))
        );
        assert_eq!(result_text(&Ok(RefreshOutcome::AlreadyRunning)), None);
        let failed = result_text(&Err("Teams cannot be reached".to_owned())).unwrap();
        assert!(failed.contains("Teams cannot be reached"));
    }
}
