use std::time::{Duration, Instant};

use chatsvc::LiveTrouble;
use chrono::{DateTime, Local, Utc};
use gpui_kit::*;

use crate::app_state::AppState;
use crate::backend::{ConnectionState, LiveState};
use crate::browser_sign_in::BrowserSignInState;

pub const SHOW_AFTER: Duration = Duration::from_secs(4);
pub const CONNECTING_SHOW_AFTER: Duration = Duration::from_secs(15);
pub const MIN_VISIBLE: Duration = Duration::from_secs(3);
const DEMO_OFFLINE_VARIABLE: &str = "TEAMS_DEMO_OFFLINE";
/// Shows the sign-in banner in the demo, its value as the host the window shows.
const DEMO_SIGN_IN_VARIABLE: &str = "TEAMS_DEMO_SIGN_IN";
const DEMO_LAST_SYNC_AGO: chrono::Duration = chrono::Duration::minutes(12);
/// How long a retry from the banner waits for an outcome before it says there was none. The
/// first retry after a refusal may reload Teams and wait up to a minute for a token.
pub const RETRY_ANSWER_WAIT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Connecting,
    Reconnecting,
    Offline,
    SignIn,
    UnsupportedAccount,
    LiveUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerText {
    pub text: String,
    pub detail: Option<String>,
    pub action: Option<String>,
    /// "Back to" the home org, while a guest org cannot connect (e.g. its sign-in cannot be finished).
    pub leave: Option<String>,
    /// A retry is running: the action shows as busy and does not take clicks.
    pub busy: bool,
}

/// Where a retry from the banner stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RetryPhase {
    #[default]
    Idle,
    Retrying,
    /// Live again; the banner says so until it goes.
    Connected,
    /// Still not live: why, or `None` when no answer came in time.
    Failed(Option<LiveTrouble>),
}

/// The banner's retry: started by a click, ended by what live updates report next.
#[derive(Debug, Default)]
pub struct RetryFeedback {
    phase: RetryPhase,
    /// Counts clicks, so the answer timer of an earlier retry does not end a later one.
    round: u64,
}

impl RetryFeedback {
    pub fn phase(&self) -> RetryPhase {
        self.phase
    }

    /// A click: the round to time out, or `None` while a retry already runs.
    pub fn start(&mut self) -> Option<u64> {
        if self.phase == RetryPhase::Retrying {
            return None;
        }
        self.round += 1;
        self.phase = RetryPhase::Retrying;
        Some(self.round)
    }

    /// Returns whether the phase changed.
    pub fn live(&mut self, live: LiveState) -> bool {
        self.answer(matches!(live, LiveState::Live).then_some(RetryPhase::Connected))
    }

    pub fn trouble(&mut self, trouble: LiveTrouble) -> bool {
        self.answer(Some(RetryPhase::Failed(Some(trouble))))
    }

    pub fn timed_out(&mut self, round: u64) -> bool {
        round == self.round && self.answer(Some(RetryPhase::Failed(None)))
    }

    /// The banner went away: the next one starts without an old outcome.
    pub fn banner_gone(&mut self) {
        self.phase = RetryPhase::Idle;
    }

    fn answer(&mut self, outcome: Option<RetryPhase>) -> bool {
        match outcome {
            Some(outcome) if self.phase == RetryPhase::Retrying => {
                self.phase = outcome;
                true
            }
            _ => false,
        }
    }
}

/// Puts the retry's state into a Reconnecting or Live-unavailable banner.
fn show_retry(banner: &mut BannerText, kind: BannerKind, phase: RetryPhase) {
    if !matches!(kind, BannerKind::Reconnecting | BannerKind::LiveUnavailable) {
        return;
    }
    let tr = app_base::ui_locale::tr;
    match phase {
        RetryPhase::Idle => {}
        RetryPhase::Retrying => {
            banner.action = Some(tr("auth.banner.retrying"));
            banner.busy = true;
        }
        RetryPhase::Connected => {
            banner.text = tr("auth.banner.connected");
            banner.action = None;
            banner.detail = None;
        }
        RetryPhase::Failed(trouble) => {
            let reason = tr(match trouble {
                Some(LiveTrouble::SignIn) => "auth.banner.reason.sign_in",
                Some(LiveTrouble::Token) => "auth.banner.reason.token",
                Some(LiveTrouble::Network) => "auth.banner.reason.network",
                Some(LiveTrouble::Closed) => "auth.banner.reason.closed",
                None => "auth.banner.reason.no_answer",
            });
            banner.detail = Some(tr("auth.banner.retry_failed").replace("%{reason}", &reason));
        }
    }
}

/// What is wrong right now; `None` while live or while only missed messages are being synced.
pub fn banner_kind(
    connection: &ConnectionState,
    live: LiveState,
    browser_sign_in: &BrowserSignInState,
) -> Option<BannerKind> {
    // A refused personal account must not keep the Sign-in banner (and its re-prompt)
    // while the managed browser is still AwaitingSignIn / Opening.
    if matches!(connection, ConnectionState::UnsupportedAccount) {
        return Some(BannerKind::UnsupportedAccount);
    }
    match browser_sign_in {
        BrowserSignInState::AwaitingSignIn => return Some(BannerKind::SignIn),
        BrowserSignInState::Opening | BrowserSignInState::Finishing => {
            return Some(BannerKind::Connecting);
        }
        BrowserSignInState::Failed(_) => return Some(BannerKind::Offline),
        BrowserSignInState::Idle => {}
    }
    match connection {
        ConnectionState::Connecting => return Some(BannerKind::Connecting),
        ConnectionState::LoginRequired => return Some(BannerKind::SignIn),
        ConnectionState::UnsupportedAccount => return Some(BannerKind::UnsupportedAccount),
        ConnectionState::NoBrowser | ConnectionState::NoAppTab | ConnectionState::Failed(_) => {
            return Some(BannerKind::Offline);
        }
        ConnectionState::Online => {}
    }
    match live {
        LiveState::Off | LiveState::Live | LiveState::MessageLoss => None,
        LiveState::Connecting => Some(BannerKind::Connecting),
        LiveState::Reconnecting => Some(BannerKind::Reconnecting),
        LiveState::Failed => Some(BannerKind::LiveUnavailable),
    }
}

pub fn banner_text(kind: BannerKind, last_sync: Option<DateTime<Utc>>) -> BannerText {
    let text = |key: &str| BannerText {
        text: app_base::ui_locale::tr(key),
        detail: None,
        action: None,
        leave: None,
        busy: false,
    };
    match kind {
        BannerKind::Connecting => text("auth.banner.connecting"),
        BannerKind::Reconnecting => BannerText {
            action: Some(app_base::ui_locale::tr("common.retry")),
            ..text("auth.banner.reconnecting")
        },
        BannerKind::Offline => BannerText {
            detail: last_sync.map(|time| {
                app_base::ui_locale::tr("auth.banner.last_synced").replace(
                    "%{time}",
                    &time
                        .with_timezone(&Local)
                        .format(app_base::format::clock_format())
                        .to_string(),
                )
            }),
            ..text("auth.banner.offline")
        },
        BannerKind::SignIn | BannerKind::UnsupportedAccount => {
            let key = match kind {
                // Windows signs in in its own window, not in a browser.
                BannerKind::SignIn if cfg!(windows) => "auth.banner.sign_in_window",
                BannerKind::SignIn => "auth.banner.sign_in",
                _ => "auth.banner.personal_account_unsupported",
            };
            #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(unused_mut))]
            let mut banner = text(key);
            // Windows signs in through the embedded view. The managed window exists
            // only on Linux and macOS, so other platforms get no button.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                banner.action = Some(app_base::ui_locale::tr("auth.sign_in"));
            }
            banner
        }
        BannerKind::LiveUnavailable => BannerText {
            action: Some(app_base::ui_locale::tr("common.retry")),
            ..text("auth.banner.live_unavailable")
        },
    }
}

/// Whether the sign-in banner says that the sign-in window has another account active, which
/// never finishes a guest org's sign-in.
fn names_other_account(
    kind: BannerKind,
    browser_sign_in: &BrowserSignInState,
    other_account: bool,
) -> bool {
    other_account
        && kind == BannerKind::SignIn
        && *browser_sign_in == BrowserSignInState::AwaitingSignIn
}

/// The host the sign-in window shows, so the user can tell whose page asks for the password.
pub fn sign_in_page_text(host: &str) -> String {
    app_base::ui_locale::tr("auth.banner.sign_in_page").replace("%{host}", host)
}

fn sign_in_page_detail(kind: BannerKind, host: Option<&str>) -> Option<String> {
    let host = host.filter(|_| kind == BannerKind::SignIn)?;
    Some(sign_in_page_text(host))
}

/// The way back to the home org, offered while an open guest org cannot connect.
fn leave_label(kind: BannerKind, orgs: &app_base::orgs::Orgs) -> Option<String> {
    let stuck = matches!(
        kind,
        BannerKind::SignIn | BannerKind::Connecting | BannerKind::Offline
    );
    stuck.then(|| back_to_home(orgs)).flatten()
}

/// "Back to <home org>" while a guest org is open.
fn back_to_home(orgs: &app_base::orgs::Orgs) -> Option<String> {
    orgs.active_guest()?;
    let home = orgs.list.iter().find(|org| !org.guest)?;
    Some(app_base::ui_locale::tr("auth.banner.back_to_org").replace("%{name}", &home.name))
}

/// Shows a bad state only once it lasted `SHOW_AFTER`, and keeps a shown banner at least `MIN_VISIBLE`.
#[derive(Debug, Default)]
pub struct BannerTiming {
    bad_since: Option<Instant>,
    shown: Option<(BannerKind, Instant)>,
}

impl BannerTiming {
    pub fn visible(&self) -> Option<BannerKind> {
        self.shown.map(|(kind, _)| kind)
    }

    /// Returns when to check again, if the visible banner may change without a new state.
    pub fn update(&mut self, wanted: Option<BannerKind>, now: Instant) -> Option<Duration> {
        match wanted {
            Some(kind) => {
                let bad_since = *self.bad_since.get_or_insert(now);
                if let Some((shown_kind, _)) = self.shown.as_mut() {
                    *shown_kind = kind;
                    return None;
                }
                let waited = now.duration_since(bad_since);
                let show_after = show_after(kind);
                if waited >= show_after {
                    self.shown = Some((kind, now));
                    return None;
                }
                Some(show_after - waited)
            }
            None => {
                self.bad_since = None;
                let (_, shown_at) = self.shown?;
                let visible_for = now.duration_since(shown_at);
                if visible_for >= MIN_VISIBLE {
                    self.shown = None;
                    return None;
                }
                Some(MIN_VISIBLE - visible_for)
            }
        }
    }
}

fn show_after(kind: BannerKind) -> Duration {
    match kind {
        BannerKind::Connecting => CONNECTING_SHOW_AFTER,
        // Show immediately while the managed browser window is the next step.
        BannerKind::SignIn => Duration::ZERO,
        _ => SHOW_AFTER,
    }
}

impl AppState {
    pub fn refresh_connection_banner(&mut self, cx: &mut Context<Self>) {
        let wanted = if self.mode.demo {
            if let Some(host) = std::env::var(DEMO_SIGN_IN_VARIABLE)
                .ok()
                .filter(|host| !host.is_empty())
            {
                self.sign_in_host = Some(host);
                Some(BannerKind::SignIn)
            } else {
                let offline = std::env::var_os(DEMO_OFFLINE_VARIABLE).is_some();
                if offline {
                    self.last_sync
                        .get_or_insert_with(|| Utc::now() - DEMO_LAST_SYNC_AGO);
                }
                offline.then_some(BannerKind::Offline)
            }
        } else {
            banner_kind(&self.connection, self.live, &self.browser_sign_in)
        };
        let before = self.connection_banner.visible();
        let recheck = self.connection_banner.update(wanted, Instant::now());
        if let Some(wait) = recheck {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |state, cx| state.refresh_connection_banner(cx))
                    .ok();
            })
            .detach();
        }
        if self.connection_banner.visible().is_none() {
            self.retry_feedback.banner_gone();
        }
        if self.connection_banner.visible() != before {
            cx.emit(crate::app_state::AppEvent::Status);
            cx.notify();
        }
    }

    /// The splash hides the banner, so a guest org stuck in its sign-in offers the way home there.
    pub fn splash_way_home(&self) -> Option<String> {
        back_to_home(&self.orgs)
    }

    pub fn connection_banner_text(&self) -> Option<BannerText> {
        let kind = self.connection_banner.visible()?;
        let mut banner = banner_text(kind, self.last_sync);
        if let Some(detail) = sign_in_page_detail(kind, self.sign_in_host.as_deref()) {
            banner.detail = Some(detail);
        }
        banner.leave = leave_label(kind, &self.orgs);
        // On Windows a guest org's sign-in window waits for the user: the button raises it.
        // When the home session needs a sign-in again, no window opened yet: the button shows
        // the Teams window, where Teams web asks for it.
        if cfg!(windows) && kind == BannerKind::SignIn {
            match self.browser_sign_in {
                BrowserSignInState::AwaitingSignIn => {
                    banner.action = Some(app_base::ui_locale::tr("auth.sign_in"));
                }
                BrowserSignInState::Idle if self.connection == ConnectionState::LoginRequired => {
                    banner.text = app_base::ui_locale::tr("auth.banner.sign_in_again");
                    banner.action = Some(app_base::ui_locale::tr("auth.sign_in"));
                }
                _ => {}
            }
        }
        show_retry(&mut banner, kind, self.retry_feedback.phase());
        if names_other_account(
            kind,
            &self.browser_sign_in,
            crate::browser_sign_in::other_account(),
        ) {
            banner.text = app_base::ui_locale::tr("auth.banner.sign_in_other_account");
        }
        Some(banner)
    }

    /// The banner's Retry: wakes live updates now and shows the retry until its outcome.
    pub fn retry_live(&mut self, cx: &mut Context<Self>) {
        let Some(retry) = self.live_retry.clone() else {
            return;
        };
        let Some(round) = self.retry_feedback.start() else {
            return;
        };
        app_base::diagnostics::record("live: retry from the banner".to_owned());
        retry.notify_one();
        self.retry_feedback_changed(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_ANSWER_WAIT).await;
            this.update(cx, |state, cx| {
                if state.retry_feedback.timed_out(round) {
                    state.retry_feedback_changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn retry_feedback_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(crate::app_state::AppEvent::Status);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use chrono::Utc;

    use chatsvc::LiveTrouble;

    use super::{
        BannerKind, BannerTiming, CONNECTING_SHOW_AFTER, MIN_VISIBLE, RetryFeedback, RetryPhase,
        SHOW_AFTER, back_to_home, banner_kind, banner_text, leave_label, names_other_account,
        show_retry, sign_in_page_detail,
    };

    use crate::backend::{ConnectionState, LiveState};

    #[test]
    fn a_guest_org_that_cannot_connect_offers_the_way_home() {
        use app_base::orgs::{Org, Orgs};
        let org = |id: &str, name: &str, guest| Org {
            id: id.into(),
            name: name.into(),
            guest,
        };
        let mut orgs = Orgs {
            active: Some("bbbb-02".into()),
            list: vec![org("aaaa-01", "Home", false), org("bbbb-02", "Guest", true)],
        };
        let leave = leave_label(BannerKind::SignIn, &orgs).expect("offered");
        assert!(leave.contains("Home"));
        assert!(leave_label(BannerKind::Offline, &orgs).is_some());
        assert!(leave_label(BannerKind::LiveUnavailable, &orgs).is_none());
        // The splash offers it regardless of the banner kind, which it hides.
        assert!(back_to_home(&orgs).is_some_and(|label| label.contains("Home")));
        orgs.active = None;
        assert!(leave_label(BannerKind::SignIn, &orgs).is_none());
        assert!(back_to_home(&orgs).is_none());
    }
    #[test]
    fn a_retry_runs_until_live_updates_answer() {
        let mut retry = RetryFeedback::default();
        let round = retry.start().expect("first click starts");
        assert_eq!(retry.phase(), RetryPhase::Retrying);
        // A second click while it runs is not a new retry.
        assert_eq!(retry.start(), None);
        // Statuses that are no outcome leave it running.
        assert!(!retry.live(LiveState::Connecting));
        assert!(!retry.live(LiveState::Reconnecting));
        assert!(retry.live(LiveState::Live));
        assert_eq!(retry.phase(), RetryPhase::Connected);
        // The timer of the finished round changes nothing.
        assert!(!retry.timed_out(round));
        retry.banner_gone();
        assert_eq!(retry.phase(), RetryPhase::Idle);
    }

    #[test]
    fn a_failed_retry_names_why_and_can_run_again() {
        let mut retry = RetryFeedback::default();
        retry.start();
        assert!(retry.trouble(LiveTrouble::Network));
        assert_eq!(
            retry.phase(),
            RetryPhase::Failed(Some(LiveTrouble::Network))
        );
        // Later failures without a click do not replace the shown outcome.
        assert!(!retry.trouble(LiveTrouble::Closed));
        let again = retry.start().expect("a failed retry can run again");
        assert!(retry.trouble(LiveTrouble::SignIn));
        assert_eq!(retry.phase(), RetryPhase::Failed(Some(LiveTrouble::SignIn)));
        assert!(!retry.timed_out(again));
    }

    #[test]
    fn a_retry_without_an_answer_times_out_only_in_its_own_round() {
        let mut retry = RetryFeedback::default();
        let first = retry.start().unwrap();
        assert!(retry.live(LiveState::Live));
        retry.banner_gone();
        let second = retry.start().unwrap();
        assert!(!retry.timed_out(first));
        assert_eq!(retry.phase(), RetryPhase::Retrying);
        assert!(retry.timed_out(second));
        assert_eq!(retry.phase(), RetryPhase::Failed(None));
    }

    #[test]
    fn the_banner_shows_the_retry_and_its_outcome() {
        let base = || banner_text(BannerKind::Reconnecting, None);
        let mut retrying = base();
        show_retry(
            &mut retrying,
            BannerKind::Reconnecting,
            RetryPhase::Retrying,
        );
        assert!(retrying.busy);
        assert!(retrying.action.is_some());
        assert_ne!(retrying.action, base().action);

        let mut failed = base();
        show_retry(
            &mut failed,
            BannerKind::Reconnecting,
            RetryPhase::Failed(Some(LiveTrouble::Token)),
        );
        assert!(!failed.busy);
        assert_eq!(failed.action, base().action);
        assert!(failed.detail.is_some());

        let mut connected = base();
        show_retry(
            &mut connected,
            BannerKind::Reconnecting,
            RetryPhase::Connected,
        );
        assert_eq!(connected.action, None);
        assert_ne!(connected.text, base().text);

        // Other banners keep their own text and button.
        let sign_in = banner_text(BannerKind::SignIn, None);
        let mut shown = sign_in.clone();
        show_retry(&mut shown, BannerKind::SignIn, RetryPhase::Retrying);
        assert_eq!(shown, sign_in);
    }

    #[test]
    fn a_short_bad_state_never_shows() {
        let mut timing = BannerTiming::default();
        let start = Instant::now();
        assert_eq!(
            timing.update(Some(BannerKind::Reconnecting), start),
            Some(SHOW_AFTER)
        );
        assert_eq!(timing.update(None, start + Duration::from_secs(2)), None);
        assert_eq!(timing.visible(), None);
    }

    #[test]
    fn connecting_waits_longer_than_a_lost_connection() {
        let mut timing = BannerTiming::default();
        let start = Instant::now();
        timing.update(Some(BannerKind::Connecting), start);
        assert!(
            timing
                .update(Some(BannerKind::Connecting), start + SHOW_AFTER)
                .is_some()
        );
        assert_eq!(
            timing.update(Some(BannerKind::Connecting), start + CONNECTING_SHOW_AFTER),
            None
        );
        assert_eq!(timing.visible(), Some(BannerKind::Connecting));
    }

    #[test]
    fn a_lasting_bad_state_shows_after_the_delay() {
        let mut timing = BannerTiming::default();
        let start = Instant::now();
        timing.update(Some(BannerKind::Reconnecting), start);
        let wait = timing.update(Some(BannerKind::Offline), start + Duration::from_secs(1));
        assert_eq!(wait, Some(SHOW_AFTER - Duration::from_secs(1)));
        assert_eq!(
            timing.update(Some(BannerKind::Offline), start + SHOW_AFTER),
            None
        );
        assert_eq!(timing.visible(), Some(BannerKind::Offline));
    }

    #[test]
    fn a_shown_banner_stays_for_the_minimum_then_goes() {
        let mut timing = BannerTiming::default();
        let start = Instant::now();
        timing.update(Some(BannerKind::Offline), start);
        let shown_at = start + SHOW_AFTER;
        timing.update(Some(BannerKind::Offline), shown_at);
        let back = shown_at + Duration::from_secs(1);
        assert_eq!(
            timing.update(None, back),
            Some(MIN_VISIBLE - Duration::from_secs(1))
        );
        assert_eq!(timing.visible(), Some(BannerKind::Offline));
        assert_eq!(timing.update(None, shown_at + MIN_VISIBLE), None);
        assert_eq!(timing.visible(), None);
    }

    #[test]
    fn a_new_bad_state_while_shown_changes_the_text_at_once() {
        let mut timing = BannerTiming::default();
        let start = Instant::now();
        timing.update(Some(BannerKind::Offline), start);
        timing.update(Some(BannerKind::Offline), start + SHOW_AFTER);
        timing.update(None, start + SHOW_AFTER);
        timing.update(Some(BannerKind::Reconnecting), start + SHOW_AFTER);
        assert_eq!(timing.visible(), Some(BannerKind::Reconnecting));
    }

    #[test]
    fn live_and_missed_messages_need_no_banner() {
        let online = ConnectionState::Online;
        let idle = crate::browser_sign_in::BrowserSignInState::Idle;
        assert_eq!(banner_kind(&online, LiveState::Live, &idle), None);
        assert_eq!(banner_kind(&online, LiveState::MessageLoss, &idle), None);
        assert_eq!(
            banner_kind(&online, LiveState::Failed, &idle),
            Some(BannerKind::LiveUnavailable)
        );
        assert_eq!(
            banner_kind(&ConnectionState::LoginRequired, LiveState::Live, &idle),
            Some(BannerKind::SignIn)
        );
        assert_eq!(
            banner_kind(&ConnectionState::UnsupportedAccount, LiveState::Live, &idle),
            Some(BannerKind::UnsupportedAccount)
        );
        assert_eq!(
            banner_kind(
                &ConnectionState::UnsupportedAccount,
                LiveState::Live,
                &crate::browser_sign_in::BrowserSignInState::AwaitingSignIn
            ),
            Some(BannerKind::UnsupportedAccount)
        );
        assert_eq!(
            banner_kind(&ConnectionState::Failed("x".into()), LiveState::Off, &idle),
            Some(BannerKind::Offline)
        );
        assert_eq!(
            banner_kind(
                &ConnectionState::Connecting,
                LiveState::Off,
                &crate::browser_sign_in::BrowserSignInState::AwaitingSignIn
            ),
            Some(BannerKind::SignIn)
        );
    }

    #[test]
    fn only_a_waiting_sign_in_window_names_another_account() {
        let awaiting = crate::browser_sign_in::BrowserSignInState::AwaitingSignIn;
        let idle = crate::browser_sign_in::BrowserSignInState::Idle;
        assert!(names_other_account(BannerKind::SignIn, &awaiting, true));
        assert!(!names_other_account(BannerKind::SignIn, &awaiting, false));
        assert!(!names_other_account(BannerKind::SignIn, &idle, true));
        assert!(!names_other_account(BannerKind::Offline, &awaiting, true));
    }

    #[test]
    fn the_offline_banner_names_the_last_sync() {
        let text = banner_text(BannerKind::Offline, Some(Utc::now()));
        assert!(text.detail.is_some());
        assert!(banner_text(BannerKind::Offline, None).detail.is_none());
        assert!(
            banner_text(BannerKind::LiveUnavailable, None)
                .action
                .is_some()
        );
        assert!(banner_text(BannerKind::Reconnecting, None).action.is_some());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(banner_text(BannerKind::SignIn, None).action.is_some());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(
            banner_text(BannerKind::UnsupportedAccount, None)
                .action
                .is_some()
        );
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        assert!(banner_text(BannerKind::SignIn, None).action.is_none());
        assert!(banner_text(BannerKind::Offline, None).action.is_none());
    }

    #[test]
    fn the_sign_in_banner_names_the_host_the_window_shows() {
        let detail = sign_in_page_detail(BannerKind::SignIn, Some("idp.example.org"));
        assert!(detail.is_some_and(|detail| detail.contains("idp.example.org")));
        assert!(sign_in_page_detail(BannerKind::SignIn, None).is_none());
        assert!(sign_in_page_detail(BannerKind::Offline, Some("idp.example.org")).is_none());
    }
}
