//! Sign-in progress for the managed Chrome window (Linux/macOS).
//!
//! The session transport waits on CDP while Chrome shows Microsoft login.
//! This state drives splash/banner copy so the user is not stuck on a generic
//! «Signing in» line with no pointer to the browser window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BrowserSignInState {
    #[default]
    Idle,
    /// Chrome is starting or the login window is being opened.
    Opening,
    /// Visible managed Chrome is waiting for the user to finish Microsoft login.
    AwaitingSignIn,
    /// Login succeeded; Chrome is moving headless / session is finishing.
    Finishing,
    /// Chrome missing or launch failed.
    Failed(String),
}

fn slot() -> &'static Mutex<BrowserSignInState> {
    static STATE: OnceLock<Mutex<BrowserSignInState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(BrowserSignInState::Idle))
}

pub fn current() -> BrowserSignInState {
    slot().lock().map(|guard| guard.clone()).unwrap_or_default()
}

pub fn set(state: BrowserSignInState) {
    if let Ok(mut guard) = slot().lock() {
        *guard = state;
    }
}

/// The guest sign-in window shows another account than the app's: the banner tells the user.
static OTHER_ACCOUNT: AtomicBool = AtomicBool::new(false);

/// Notes whether the sign-in window has another account active. Publish the sign-in state again
/// afterwards, so the banner reads it.
pub fn set_other_account(other: bool) {
    OTHER_ACCOUNT.store(other, Ordering::SeqCst);
}

pub fn other_account() -> bool {
    OTHER_ACCOUNT.load(Ordering::SeqCst)
}

/// A refusal sooner than this after a guest window signed in means the window did not help:
/// leave instead.
pub const GUEST_RENEW_GAP: Duration = Duration::from_secs(10 * 60);
const GUEST_SIGN_IN_MAX_TRIES: u8 = 2;

/// How often a guest org's sign-in window may open in one run (ADR 0017), on every platform:
/// a second try only when the first could not show, and one more window after a sign-in that
/// finished at least [`GUEST_RENEW_GAP`] ago.
#[derive(Debug, Default)]
pub struct GuestSignInBudget {
    tries: u8,
    signed_in_at: Option<Instant>,
}

impl GuestSignInBudget {
    pub const fn new() -> Self {
        GuestSignInBudget {
            tries: 0,
            signed_in_at: None,
        }
    }

    /// Takes one window at `now`; `false` when they are used up.
    pub fn take(&mut self, now: Instant) -> bool {
        // Taken, not read: one sign-in buys one more window, so a refused renewal cannot reopen it forever.
        if self
            .signed_in_at
            .take_if(|signed_in| now.saturating_duration_since(*signed_in) >= GUEST_RENEW_GAP)
            .is_some()
        {
            self.tries = 0;
        }
        if self.tries >= GUEST_SIGN_IN_MAX_TRIES {
            return false;
        }
        self.tries += 1;
        true
    }

    /// The window showed: it used up every try of this run.
    pub fn shown(&mut self) {
        self.tries = GUEST_SIGN_IN_MAX_TRIES;
    }

    /// The guest org signed in at `now`.
    pub fn signed_in(&mut self, now: Instant) {
        self.signed_in_at = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{BrowserSignInState, GUEST_RENEW_GAP, GuestSignInBudget, current, set};

    #[test]
    fn round_trips_through_the_slot() {
        set(BrowserSignInState::Opening);
        assert_eq!(current(), BrowserSignInState::Opening);
        set(BrowserSignInState::AwaitingSignIn);
        assert_eq!(current(), BrowserSignInState::AwaitingSignIn);
        set(BrowserSignInState::Idle);
        assert_eq!(current(), BrowserSignInState::Idle);
    }

    #[test]
    fn a_failed_launch_may_try_once_more_and_a_shown_window_uses_up_the_run() {
        let start = Instant::now();
        let mut budget = GuestSignInBudget::new();
        assert!(budget.take(start));
        assert!(budget.take(start));
        assert!(!budget.take(start));
        let mut budget = GuestSignInBudget::new();
        assert!(budget.take(start));
        budget.shown();
        assert!(!budget.take(start + Duration::from_secs(3600)));
    }

    #[test]
    fn a_sign_in_buys_one_more_window_after_the_renew_gap() {
        let start = Instant::now();
        let mut budget = GuestSignInBudget::new();
        assert!(budget.take(start));
        budget.shown();
        budget.signed_in(start);
        assert!(!budget.take(start + GUEST_RENEW_GAP - Duration::from_secs(1)));
        assert!(budget.take(start + GUEST_RENEW_GAP));
        budget.shown();
        // Taken once: a refused renewal does not reopen the window again.
        assert!(!budget.take(start + GUEST_RENEW_GAP * 3));
    }
}
