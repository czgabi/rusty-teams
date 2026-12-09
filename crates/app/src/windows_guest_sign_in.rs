//! A guest org's sign-in on Windows (ADR 0017): when the open guest org refuses the account's
//! refresh token (e.g. its Conditional Access wants MFA), the WebView2 sign-in window opens on
//! that org's Teams instead of leaving the org at once. The budget is the managed browser's on
//! Linux and macOS (`GuestSignInBudget`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use session::guest_sign_in::GuestCheck;
use tokio::sync::{Notify, mpsc};
use webview::{GuestSignIn, WebViewTransport};

use crate::backend::{BackendEvent, ConnectionState};
use crate::browser_sign_in::{BrowserSignInState, GuestSignInBudget};

static HOST: OnceLock<Arc<WebViewTransport>> = OnceLock::new();
static UI_EVENTS: OnceLock<mpsc::UnboundedSender<BackendEvent>> = OnceLock::new();
static LIVE_RETRY: Mutex<Option<Arc<Notify>>> = Mutex::new(None);
static BUDGET: Mutex<GuestSignInBudget> = Mutex::new(GuestSignInBudget::new());
/// The guest sign-in window that is opening or showing, as the host numbers it; 0 for none.
static ACTIVE: AtomicU64 = AtomicU64::new(0);
/// Stands for a sign-in whose id the host has not returned yet.
const REQUESTING: u64 = u64::MAX;
/// While ACTIVE is REQUESTING: the lowest id the requested window can have. Ends of older windows
/// (e.g. the one `UiRequest::GuestSignIn` replaces) are not this one's.
static REQUESTED_FROM: AtomicU64 = AtomicU64::new(0);

/// Lets the guest sign-in state reach the splash and the banner.
pub fn attach_ui_events(sender: mpsc::UnboundedSender<BackendEvent>) {
    let _ = UI_EVENTS.set(sender);
}

/// Lets the guest sign-in reach the WebView2 host. Call once the host started.
pub fn install(host: Arc<WebViewTransport>) {
    let mut state = host.host_state();
    if HOST.set(host).is_err() {
        return;
    }
    app_base::runtime::handle().spawn(async move {
        let mut last = (0, GuestSignIn::Idle, false);
        while state.changed().await.is_ok() {
            let now = {
                let state = state.borrow_and_update();
                (
                    state.guest_sign_in_id,
                    state.guest_sign_in,
                    state.guest_other_account,
                )
            };
            // Every sign-in has its own id, so two ends in a row (e.g. two windows that could
            // not show) are both seen; other host changes repeat the last triple.
            if now != last {
                last = now;
                follow(now.0, now.1, now.2);
            }
        }
    });
}

fn follow(id: u64, phase: GuestSignIn, other_account: bool) {
    if !follows(ACTIVE.load(Ordering::SeqCst), id) {
        return;
    }
    match phase {
        GuestSignIn::Idle => {}
        GuestSignIn::Shown => {
            ACTIVE.store(id, Ordering::SeqCst);
            if let Ok(mut budget) = BUDGET.lock() {
                budget.shown();
            }
            crate::browser_sign_in::set_other_account(other_account);
            publish(BrowserSignInState::AwaitingSignIn);
        }
        GuestSignIn::Finished => {
            ACTIVE.store(0, Ordering::SeqCst);
            crate::browser_sign_in::set_other_account(false);
            if let Ok(mut budget) = BUDGET.lock() {
                budget.signed_in(Instant::now());
            }
            log::info!("guest org sign-in finished: retrying the live connection");
            publish(BrowserSignInState::Finishing);
            if let Ok(slot) = LIVE_RETRY.lock()
                && let Some(retry) = slot.as_ref()
            {
                retry.notify_one();
            }
        }
        GuestSignIn::Abandoned => {
            ACTIVE.store(0, Ordering::SeqCst);
            crate::browser_sign_in::set_other_account(false);
            publish(BrowserSignInState::Idle);
        }
    }
}

/// Whether a host report of window `id` belongs to the sign-in in `active`. The host may report
/// before `request_guest_sign_in` stored the id it got back; only ids from REQUESTED_FROM on are
/// then the requested one.
fn follows(active: u64, id: u64) -> bool {
    follows_from(active, id, REQUESTED_FROM.load(Ordering::SeqCst))
}

fn follows_from(active: u64, id: u64, requested_from: u64) -> bool {
    match active {
        0 => false,
        REQUESTING => id >= requested_from,
        active => active == id,
    }
}

fn publish(state: BrowserSignInState) {
    crate::browser_sign_in::set(state.clone());
    if let Some(sender) = UI_EVENTS.get() {
        let _ = sender.send(BackendEvent::BrowserSignIn(state));
    }
}

pub fn note_backend_event(event: &BackendEvent) {
    match event {
        BackendEvent::LiveRetry(retry) => {
            if let Ok(mut slot) = LIVE_RETRY.lock() {
                *slot = Some(retry.clone());
            }
        }
        BackendEvent::Connection(ConnectionState::Online)
            if ACTIVE.load(Ordering::SeqCst) == 0
                && crate::browser_sign_in::current() == BrowserSignInState::Finishing =>
        {
            publish(BrowserSignInState::Idle);
        }
        _ => {}
    }
}

/// Brings the guest sign-in window to the front. `false` when none is open.
pub fn raise() -> bool {
    match HOST.get() {
        Some(host) if ACTIVE.load(Ordering::SeqCst) != 0 => {
            host.show_teams();
            true
        }
        _ => false,
    }
}

/// Opens the sign-in window on the guest org's Teams, where its tenant can ask for MFA, within
/// `GuestSignInBudget`. `false` when that was used up or no window can be shown, so the caller
/// leaves the guest org instead. A window that is opening or showing is a sign-in in progress:
/// the refusal comes again. A new token for the refused `scope`'s resource finishes it.
pub fn request_guest_sign_in(tenant_id: &str, scope: &str) -> bool {
    let (Some(host), Some(url)) = (
        HOST.get(),
        session::guest_sign_in::tenant_start_url(tenant_id, false),
    ) else {
        return false;
    };
    // Before the request: the host may report the window before this returns.
    REQUESTED_FROM.store(host.next_guest_sign_in_id(), Ordering::SeqCst);
    if ACTIVE
        .compare_exchange(0, REQUESTING, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return true;
    }
    if !BUDGET
        .lock()
        .is_ok_and(|mut budget| budget.take(Instant::now()))
    {
        ACTIVE.store(0, Ordering::SeqCst);
        return false;
    }
    publish(BrowserSignInState::Opening);
    let check = GuestCheck {
        realm: tenant_id.to_owned(),
        scope: scope.to_owned(),
        ..GuestCheck::default()
    };
    let Some(id) = host.sign_in_to_tenant(check, url) else {
        ACTIVE.store(0, Ordering::SeqCst);
        publish(BrowserSignInState::Idle);
        return false;
    };
    // Unless the host already ended it.
    let _ = ACTIVE.compare_exchange(REQUESTING, id, Ordering::SeqCst, Ordering::SeqCst);
    log::info!("guest org {tenant_id} asks for a sign-in: opening its Teams");
    true
}

#[cfg(test)]
mod tests {
    use super::{REQUESTING, follows_from};

    #[test]
    fn a_requested_window_ignores_ends_of_older_ones() {
        // Window 3 is being requested; window 2's end (e.g. the one it replaces) is not its own.
        assert!(!follows_from(REQUESTING, 2, 3));
        assert!(follows_from(REQUESTING, 3, 3));
        assert!(follows_from(5, 5, 3));
        assert!(!follows_from(5, 4, 3));
        assert!(!follows_from(0, 3, 3));
    }
}
