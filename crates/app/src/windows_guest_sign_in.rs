//! A guest org's sign-in on Windows (ADR 0017): when the open guest org refuses the account's
//! refresh token (e.g. its Conditional Access wants MFA), the WebView2 sign-in window opens on
//! that org's Teams instead of leaving the org at once. The budget matches the managed browser
//! on Linux and macOS (`linux_browser::request_guest_sign_in`).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, mpsc};
use webview::{GuestSignIn, WebViewTransport};

use crate::backend::{BackendEvent, ConnectionState};
use crate::browser_sign_in::BrowserSignInState;

/// A refusal sooner than this after a guest window signed in means the window did not help: leave instead.
const GUEST_RENEW_GAP: Duration = Duration::from_secs(10 * 60);
const GUEST_SIGN_IN_MAX_TRIES: u8 = 2;

static HOST: OnceLock<Arc<WebViewTransport>> = OnceLock::new();
static UI_EVENTS: OnceLock<mpsc::UnboundedSender<BackendEvent>> = OnceLock::new();
static LIVE_RETRY: Mutex<Option<Arc<Notify>>> = Mutex::new(None);
/// Windows opened per run; one that showed uses them all up.
static TRIES: AtomicU8 = AtomicU8::new(0);
static SIGNED_IN_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// A guest sign-in window is opening or showing.
static ACTIVE: AtomicBool = AtomicBool::new(false);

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
        let mut last = GuestSignIn::Idle;
        while state.changed().await.is_ok() {
            let now = state.borrow_and_update().guest_sign_in;
            if now != last {
                last = now;
                follow(now);
            }
        }
    });
}

fn follow(phase: GuestSignIn) {
    match phase {
        GuestSignIn::Idle => {}
        GuestSignIn::Shown => {
            TRIES.store(GUEST_SIGN_IN_MAX_TRIES, Ordering::SeqCst);
            publish(BrowserSignInState::AwaitingSignIn);
        }
        GuestSignIn::Finished => {
            ACTIVE.store(false, Ordering::SeqCst);
            if let Ok(mut slot) = SIGNED_IN_AT.lock() {
                *slot = Some(Instant::now());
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
            ACTIVE.store(false, Ordering::SeqCst);
            publish(BrowserSignInState::Idle);
        }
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
            if !ACTIVE.load(Ordering::SeqCst)
                && crate::browser_sign_in::current() == BrowserSignInState::Finishing =>
        {
            publish(BrowserSignInState::Idle);
        }
        _ => {}
    }
}

/// Opens the sign-in window on the guest org's Teams, where its tenant can ask for MFA: one
/// window per run, and one more after a sign-in that is older than GUEST_RENEW_GAP. `false` when
/// that was used up or no window can be shown, so the caller leaves the guest org instead. A
/// window that is opening or showing is a sign-in in progress: the refusal comes again.
pub fn request_guest_sign_in(tenant_id: &str) -> bool {
    let (Some(host), Some(url)) = (
        HOST.get(),
        session::guest_sign_in::tenant_start_url(tenant_id, false),
    ) else {
        return false;
    };
    if ACTIVE.load(Ordering::SeqCst) {
        return true;
    }
    // Taken, not read: one sign-in buys one more window, so a refused renewal cannot reopen it forever.
    let renew = SIGNED_IN_AT.lock().ok().is_some_and(|mut slot| {
        slot.take_if(|signed_in| signed_in.elapsed() >= GUEST_RENEW_GAP)
            .is_some()
    });
    if renew {
        TRIES.store(0, Ordering::SeqCst);
    }
    let tries = TRIES.load(Ordering::SeqCst);
    if tries >= GUEST_SIGN_IN_MAX_TRIES {
        return false;
    }
    TRIES.store(tries + 1, Ordering::SeqCst);
    // Before the request: the host may report the shown window before this returns.
    ACTIVE.store(true, Ordering::SeqCst);
    publish(BrowserSignInState::Opening);
    if !host.sign_in_to_tenant(tenant_id, url) {
        ACTIVE.store(false, Ordering::SeqCst);
        publish(BrowserSignInState::Idle);
        return false;
    }
    log::info!("guest org {tenant_id} asks for a sign-in: opening its Teams");
    true
}
