//! Refresh (F5, the "..." menu): sync the chat list, folders and channel layout, check the live
//! connection, and catch up the open conversation and the calendar. The same refresh runs on its
//! own after the computer slept, and the open conversation catches up after a gap in live updates
//! (issue #42). The chat list and folders are read by the backend's sync loop (ADR 0040): a
//! refresh asks it for a full, forced read without its settle delay and waits for its report.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_base::ui_locale::{tr, tr_with};
use chrono::{DateTime, TimeDelta, Utc};
use gpui_kit::*;
use teams_core::{RefreshReport, SidebarSummary};

use crate::app_state::AppState;
use crate::backend::{ConnectionState, LiveState, Nudge, SyncReport};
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
/// A refresh that hangs (a token wait, a stalled request) ends as failed after this, so it does
/// not block the next one.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(60);
/// A user's refresh this soon after the last one ended, or after a press ignored for that, is
/// ignored: a held F5 repeats the press and must not chain refreshes.
const USER_REFRESH_GAP: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct RefreshState {
    running: bool,
    /// The user asked while this refresh runs: its end shows the result.
    user_waiting: bool,
    /// When the last refresh ended (the demo's included) or the user's last press was ignored.
    ended: Option<Instant>,
    /// Live updates worked once in this run: a later return to live follows a gap.
    had_live: bool,
    watching_sleep: bool,
    wake_retry_pending: bool,
    catch_ups: CatchUps,
    pub(crate) live_check: Option<Arc<tokio::sync::Notify>>,
    /// The backend's sync loop, which reads the chat list and the folders.
    pub(crate) sync: Option<tokio::sync::mpsc::UnboundedSender<Nudge>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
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
    /// Whether `conversation_id` was caught up within the last `CATCH_UP_GAP`.
    pub fn recent(&self, conversation_id: &str, now: Instant) -> bool {
        self.last
            .get(conversation_id)
            .is_some_and(|at| now.duration_since(*at) < CATCH_UP_GAP)
    }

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

    /// A fetch that went through.
    pub fn note(&mut self, conversation_id: &str, now: Instant) {
        self.last.insert(conversation_id.to_owned(), now);
    }
}

/// Which live signal a refresh sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSignal {
    /// Not live: retry now instead of waiting out the back-off.
    Retry,
    /// Live: make the socket prove it still delivers; one that died in a sleep reconnects.
    Check,
}

pub fn live_signal(live: LiveState) -> LiveSignal {
    if live == LiveState::Live {
        LiveSignal::Check
    } else {
        LiveSignal::Retry
    }
}

/// Whether a refresh fetches the open conversation: always, except a wake right after a
/// reconnect caught it up.
pub fn fetches_open(trigger: Trigger, caught_up_recently: bool) -> bool {
    trigger != Trigger::Wake || !caught_up_recently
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

/// Whether a user's refresh comes too soon after the last one `ended`.
pub fn too_soon(ended: Option<Instant>, now: Instant) -> bool {
    ended.is_some_and(|ended| now.duration_since(ended) < USER_REFRESH_GAP)
}

/// What the end of a refresh does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    /// The notice that replaces "Refreshing…", for a refresh the user waits for.
    pub notice: Option<String>,
    /// The chat list synced: the time shows as the last sync.
    pub synced: bool,
    /// The open conversation was fetched: a reconnect or wake right after skips it.
    pub caught_up: bool,
    /// A failed wake refresh tries once more.
    pub retry_wake: bool,
}

/// `result` is the engine's outcome, or why it did not finish (a timeout, a stop).
pub fn finish(
    trigger: Trigger,
    user_waiting: bool,
    result: &Result<RefreshReport, String>,
) -> Finish {
    let (synced, caught_up, failure) = match result {
        Ok(report) => (
            report.sidebar.is_some(),
            report.conversation_fetched,
            report.failure.clone(),
        ),
        Err(reason) => (false, false, Some(reason.clone())),
    };
    let notice = user_waiting.then(|| match &failure {
        None => tr("refresh.done"),
        Some(reason) => tr_with("refresh.failed", &[("reason", &short_error(reason))]),
    });
    Finish {
        notice,
        synced,
        caught_up,
        retry_wake: trigger == Trigger::Wake && failure.is_some(),
    }
}

impl AppState {
    /// The user's Refresh. A press while one runs shows that it runs.
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.start_refresh(Trigger::User, cx);
    }

    pub fn is_refreshing(&self) -> bool {
        self.refresh.running
    }

    fn start_refresh(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        let user = trigger == Trigger::User;
        if self.refresh.running {
            if user {
                self.refresh.user_waiting = true;
                self.raise_lasting_notice(tr("refresh.running"), cx);
            }
            return;
        }
        if user && too_soon(self.refresh.ended, Instant::now()) {
            self.refresh.ended = Some(Instant::now());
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
                self.refresh.ended = Some(Instant::now());
                self.raise_notice(tr("refresh.done"), None, cx);
            }
            return;
        };
        self.refresh.running = true;
        self.refresh.user_waiting = user;
        crate::diagnostics::record(format!("refresh: started ({trigger:?})"));
        if user {
            self.raise_lasting_notice(tr("refresh.running"), cx);
        }
        let signal = match live_signal(self.live) {
            LiveSignal::Check => self.refresh.live_check.as_ref(),
            LiveSignal::Retry => self.live_retry.as_ref(),
        };
        if let Some(signal) = signal {
            signal.notify_one();
        }
        if let Some(nudge) = &self.calendar_nudge {
            let _ = nudge.send(());
        }
        let now = Instant::now();
        let open = self
            .selection
            .as_ref()
            .map(|selection| selection.conversation_id().to_owned())
            .filter(|conversation_id| {
                fetches_open(trigger, self.refresh.catch_ups.recent(conversation_id, now))
            });
        let fetched = open.clone();
        // The sync loop reads the chat list and the folders; a loop that is gone (sign-out, org
        // switch) drops the reply.
        let (reply, synced) = tokio::sync::oneshot::channel();
        if let Some(sync) = &self.refresh.sync {
            let _ = sync.send(Nudge::refresh(reply));
        }
        let done = runtime::spawn(async move {
            let refreshed = async {
                let conversation = async {
                    match open.as_deref() {
                        Some(conversation_id) => match engine.fetch_newer(conversation_id).await {
                            Ok(_) => Ok(true),
                            // A conversation the store does not know (left, or not synced yet)
                            // has nothing to catch up.
                            Err(teams_core::Error::UnknownConversation(_)) => Ok(false),
                            Err(error) => Err(error.to_string()),
                        },
                        None => Ok(false),
                    }
                };
                let (synced, conversation) = tokio::join!(synced, conversation);
                let synced = synced.unwrap_or_else(|_| SyncReport {
                    chats: false,
                    failure: Some(tr("refresh.stopped")),
                });
                RefreshReport {
                    sidebar: synced.chats.then(SidebarSummary::default),
                    conversation_fetched: conversation.as_ref().is_ok_and(|fetched| *fetched),
                    failure: synced.failure.or(conversation.err()),
                }
            };
            match tokio::time::timeout(REFRESH_TIMEOUT, refreshed).await {
                Ok(outcome) => Ok(outcome),
                Err(_) => Err(tr("refresh.timed_out")),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = done.await.unwrap_or_else(|_| Err(tr("refresh.stopped")));
            this.update(cx, |state, cx| {
                state.finish_refresh(trigger, fetched, result, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_refresh(
        &mut self,
        trigger: Trigger,
        fetched: Option<String>,
        result: Result<RefreshReport, String>,
        cx: &mut Context<Self>,
    ) {
        let plan = finish(trigger, self.refresh.user_waiting, &result);
        self.refresh.running = false;
        self.refresh.ended = Some(Instant::now());
        self.refresh.user_waiting = false;
        match &result {
            Ok(report) => crate::diagnostics::record(format!(
                "refresh: done, failure: {}",
                report.failure.as_deref().unwrap_or("none")
            )),
            Err(reason) => crate::diagnostics::record(format!("refresh: failed: {reason}")),
        }
        if plan.synced {
            self.last_sync = Some(Utc::now());
        }
        if plan.caught_up
            && let Some(conversation_id) = fetched
        {
            self.refresh
                .catch_ups
                .note(&conversation_id, Instant::now());
        }
        if plan.retry_wake {
            self.refresh.wake_retry_pending = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(WAKE_RETRY_AFTER).await;
                this.update(cx, |state, cx| state.retry_wake_refresh(cx))
                    .ok();
            })
            .detach();
        }
        match plan.notice {
            Some(text) => self.raise_notice(text, None, cx),
            None => cx.notify(),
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
    use std::time::{Duration, Instant};

    use app_base::ui_locale::tr;
    use chrono::{DateTime, TimeDelta, Utc};
    use teams_core::{RefreshReport, SidebarSummary};

    use super::{
        CatchUps, Finish, LiveSignal, Trigger, USER_REFRESH_GAP, fetches_open, finish,
        live_gap_closed, live_signal, sign_in_needed, slept, too_soon,
    };
    use crate::backend::{ConnectionState, LiveState};

    #[test]
    fn a_held_key_does_not_chain_refreshes() {
        let ended = Instant::now();
        assert!(!too_soon(None, ended));
        assert!(too_soon(Some(ended), ended));
        assert!(!too_soon(Some(ended), ended + USER_REFRESH_GAP));
    }

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + TimeDelta::minutes(minutes)
    }

    fn refreshed(
        sidebar: bool,
        conversation_fetched: bool,
        failure: Option<&str>,
    ) -> Result<RefreshReport, String> {
        Ok(RefreshReport {
            sidebar: sidebar.then(SidebarSummary::default),
            conversation_fetched,
            failure: failure.map(str::to_owned),
        })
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
        catch_ups.note("c", start);
        assert!(catch_ups.recent("c", start + Duration::from_secs(2)));
        assert!(!catch_ups.recent("c", start + Duration::from_secs(10)));
        assert!(!catch_ups.recent("d", start));
    }

    #[test]
    fn only_a_wake_skips_a_conversation_a_reconnect_just_caught_up() {
        assert!(!fetches_open(Trigger::Wake, true));
        assert!(fetches_open(Trigger::Wake, false));
        assert!(fetches_open(Trigger::User, true));
        assert!(fetches_open(Trigger::WakeRetry, true));
    }

    #[test]
    fn a_refresh_checks_a_live_socket_and_retries_one_that_is_not() {
        assert_eq!(live_signal(LiveState::Live), LiveSignal::Check);
        for state in [
            LiveState::Off,
            LiveState::Connecting,
            LiveState::Reconnecting,
            LiveState::MessageLoss,
            LiveState::Failed,
        ] {
            assert_eq!(live_signal(state), LiveSignal::Retry, "{state:?}");
        }
    }

    #[test]
    fn a_needed_sign_in_wins_over_the_refresh() {
        assert!(sign_in_needed(&ConnectionState::LoginRequired, false));
        assert!(sign_in_needed(&ConnectionState::Online, true));
        assert!(!sign_in_needed(&ConnectionState::Online, false));
        assert!(!sign_in_needed(&ConnectionState::Connecting, false));
    }

    #[test]
    fn a_users_refresh_ends_with_its_result() {
        assert_eq!(
            finish(Trigger::User, true, &refreshed(true, true, None)),
            Finish {
                notice: Some(tr("refresh.done")),
                synced: true,
                caught_up: true,
                retry_wake: false,
            }
        );
        let partial = finish(
            Trigger::User,
            true,
            &refreshed(false, true, Some("chats down")),
        );
        assert!(partial.notice.unwrap().contains("chats down"));
        assert!(!partial.synced);
        assert!(partial.caught_up);
        let timed_out = finish(Trigger::User, true, &Err("timed out".to_owned()));
        assert!(timed_out.notice.unwrap().contains("timed out"));
        assert!(!timed_out.retry_wake);
    }

    #[test]
    fn a_wake_refresh_is_quiet_and_a_failed_one_retries_once() {
        let done = finish(Trigger::Wake, false, &refreshed(true, false, None));
        assert_eq!(done.notice, None);
        assert!(!done.retry_wake);
        assert!(finish(Trigger::Wake, false, &Err("offline".to_owned())).retry_wake);
        assert!(
            finish(
                Trigger::Wake,
                false,
                &refreshed(false, false, Some("offline"))
            )
            .retry_wake
        );
        assert!(!finish(Trigger::WakeRetry, false, &Err("offline".to_owned())).retry_wake);
        // The user pressed Refresh while the wake refresh ran: its end answers them.
        assert!(
            finish(Trigger::Wake, true, &refreshed(true, true, None))
                .notice
                .is_some()
        );
    }
}
