//! One Teams account's session: its context, orgs, cache, sign-in browser and backend, and how
//! it is handed to the window's `AppState`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use app_base::account_context::{AccountContext, TeamsContext};
use app_base::orgs::Orgs;
use app_base::presence_link;
use app_base::user_activity;
use gpui_kit::*;
use store::Store;
use store::account::Account;
use tokio::sync::mpsc;

use crate::Arguments;
use crate::app_state::{AppState, Mode};
use crate::backend::{self, BackendEvent};

#[cfg(windows)]
const WEBVIEW_FOLDER: &str = "WebView2";
#[cfg(windows)]
const PERSONAL_WEBVIEW_FOLDER: &str = "WebView2-personal";
#[cfg(windows)]
const DEMO_WEBVIEW_FOLDER: &str = "rusty-teams-demo-WebView2";
const STORE_OPEN_ATTEMPTS: u32 = 20;
const STORE_OPEN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

pub struct AccountSession {
    pub account: Account,
    pub mode: Mode,
    pub store: Arc<Store>,
    context: TeamsContext,
    orgs: Orgs,
    #[cfg(windows)]
    os_sso: bool,
    /// The refused-SSO work profile is dropped once the previous process of a handover let go
    /// of it (see [`drop_work_profile`]).
    #[cfg(windows)]
    drop_profile_later: bool,
    presence: presence_link::Unregister,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    browser: Option<crate::linux_browser::BrowserHost>,
    #[cfg(windows)]
    task_dialog_host: Option<Arc<webview::WebViewTransport>>,
    events: Option<mpsc::UnboundedReceiver<BackendEvent>>,
}

/// The session's backend events on their way into the window's `AppState`.
pub struct SessionEvents {
    receiver: mpsc::UnboundedReceiver<BackendEvent>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    browser: Option<crate::linux_browser::BrowserHost>,
}

impl AccountSession {
    /// Reads the account's context and orgs and opens its cache. Nothing connects yet.
    pub fn open(account: Account, arguments: &Arguments) -> AccountSession {
        // Cold start (ADR 0031): if there is neither a persisted account context nor an existing
        // Work browser profile (WebView2 folder on Windows, managed Chromium on Linux/macOS), ask
        // for an email before opening any browser/backend.
        let mut needs_email_prompt = false;
        let account_context = if arguments.demo {
            AccountContext {
                context: if arguments.demo_personal {
                    TeamsContext::Personal
                } else {
                    TeamsContext::Work
                },
                account_key: String::new(),
            }
        } else if arguments.personal {
            app_base::account_context::adopt_personal(&account, "")
        } else if arguments.endpoint.is_some() {
            // `--endpoint` drives a browser the app does not manage, so there is no profile of
            // ours to migrate from: assume work rather than ask for an email an upgrade cannot
            // answer (ADR 0031).
            app_base::account_context::load_or_assume_work_for_external_endpoint(&account)
        } else {
            match app_base::account_context::load_or_detect_existing(&account) {
                Some(account_context) => account_context,
                None => {
                    needs_email_prompt = true;
                    AccountContext::default()
                }
            }
        };
        let context = account_context.context;
        // A refused consumer token on the work path left the Windows account signed in the work
        // profile. Start without OS single sign-on and drop that profile once, so Microsoft's
        // account picker shows instead of the same silent sign-in (issue #350). The personal path
        // keeps both: there the personal account is the point.
        #[cfg(windows)]
        let os_sso = arguments.demo
            || context == TeamsContext::Personal
            || !app_base::account_context::os_sso_refused(&account);
        // After a handover the profile is dropped only once the previous process let go of it.
        #[cfg(windows)]
        let drop_profile = !arguments.demo
            && arguments.database.is_none()
            && arguments.endpoint.is_none()
            && !os_sso
            && context == TeamsContext::Work
            && !app_base::account_context::os_sso_profile_dropped(&account);
        #[cfg(windows)]
        let drop_profile_later = drop_profile && arguments.handover.is_some();
        #[cfg(windows)]
        if drop_profile && !drop_profile_later {
            drop_work_profile(&account);
        }
        let mode = Mode {
            demo: arguments.demo,
            read_only: arguments.read_only,
            demo_sync: arguments.demo_sync,
            context,
            needs_email_prompt,
            demo_downloads: true,
        };
        #[cfg(windows)]
        if arguments.demo {
            crate::inline_video::configure(
                std::env::temp_dir().join(&*account.scoped(DEMO_WEBVIEW_FOLDER)),
                true,
            );
        }
        let orgs = if arguments.demo || context == TeamsContext::Personal {
            Orgs::default()
        } else {
            Orgs::path(&account)
                .map(|path| Orgs::load(&path))
                .unwrap_or_default()
        };
        let store = if arguments.demo {
            let store = Store::open_in_memory().expect("in-memory store");
            if arguments.demo_personal {
                crate::demo::seed_personal(&store);
            } else {
                crate::demo::seed(&store);
            }
            store
        } else {
            let path = arguments.database.clone().unwrap_or_else(|| {
                let file = match context {
                    TeamsContext::Personal => account_context.database_file_name(),
                    TeamsContext::Work => orgs.database_file(),
                };
                data_path(&account, &file)
            });
            open_store(&path)
        };
        AccountSession {
            account,
            mode,
            store: Arc::new(store),
            context,
            orgs,
            #[cfg(windows)]
            os_sso,
            #[cfg(windows)]
            drop_profile_later,
            presence: presence_link::Unregister::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            browser: None,
            #[cfg(windows)]
            task_dialog_host: None,
            events: None,
        }
    }

    /// Starts the sign-in browser and the backend at once. Not while the demo runs or the
    /// cold-start email prompt is up (see [`Self::prepare`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(
        &mut self,
        arguments: &Arguments,
        user_input: &Arc<user_activity::UserInput>,
        #[cfg(windows)] sign_in_title: String,
    ) {
        #[cfg(windows)]
        let start = self.prepare(arguments, user_input, sign_in_title);
        #[cfg(not(windows))]
        let start = self.prepare(arguments, user_input);
        if let Some(start) = start {
            self.run(start);
        }
    }

    /// Readies the sign-in browser and the backend: the events channel exists from here on,
    /// the browser, sign-in and sync start with [`Self::run`] or [`BackendStart::run`], at once or
    /// after a handover. `None` while the demo runs or the cold-start email prompt is up:
    /// nothing is known yet about which path (work/personal) to even try (ADR 0031).
    pub fn prepare(
        &mut self,
        arguments: &Arguments,
        user_input: &Arc<user_activity::UserInput>,
        #[cfg(windows)] sign_in_title: String,
    ) -> Option<BackendStart> {
        if self.mode.demo || self.mode.needs_email_prompt {
            return None;
        }
        let (ui_events, receiver) = mpsc::unbounded_channel();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if arguments.endpoint.is_none() {
            let stale_guest_logins = match self.orgs.active_guest() {
                Some(_) => Vec::new(),
                None => self
                    .orgs
                    .list
                    .iter()
                    .filter(|org| org.guest)
                    .map(|org| org.id.clone())
                    .collect(),
            };
            self.browser = Some(crate::linux_browser::BrowserHost::new(
                self.account.clone(),
                self.context,
                ui_events.clone(),
                stale_guest_logins,
                self.orgs.active_guest().is_some(),
            ));
        }
        self.events = Some(receiver);
        Some(BackendStart {
            account: self.account.clone(),
            store: self.store.clone(),
            context: self.context,
            #[cfg(windows)]
            os_sso: self.os_sso,
            #[cfg(windows)]
            sign_in_title,
            endpoint: arguments.endpoint.clone(),
            database: arguments.database.clone(),
            send_allowed: !arguments.read_only && self.mode.capabilities().work_presence,
            user_input: user_input.clone(),
            guest_tenant: self.orgs.active_guest().map(|org| org.id.clone()),
            refused_org: arguments.refused_org.clone(),
            presence: self.presence.clone(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            browser: self.browser.clone(),
            ui_events,
        })
    }

    /// Runs a prepared start before the session is connected to the window's state.
    pub fn run(&mut self, start: BackendStart) {
        #[cfg(windows)]
        {
            self.task_dialog_host = start.run();
        }
        #[cfg(not(windows))]
        start.run();
    }

    /// Whether the refused-SSO work profile still has to be dropped once the previous process
    /// of a handover let go of it.
    #[cfg(windows)]
    pub fn drop_profile_later(&self) -> bool {
        self.drop_profile_later
    }

    /// Unregisters the session's presence endpoint when the app quits.
    pub fn presence(&self) -> presence_link::Unregister {
        self.presence.clone()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn browser(&self) -> Option<crate::linux_browser::BrowserHost> {
        self.browser.clone()
    }

    /// Hands the session's account, orgs and sign-in browser to the window's state. The
    /// events, when the backend runs, follow with [`SessionEvents::forward`].
    pub fn connect(self, state: &mut AppState) -> Option<SessionEvents> {
        state.account = self.account;
        state.orgs = self.orgs;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            state.browser = self.browser.clone().map(|browser| {
                Arc::new(browser) as Arc<dyn crate::browser_control::BrowserControl>
            });
        }
        #[cfg(windows)]
        {
            state.task_dialog_host = self.task_dialog_host;
        }
        Some(SessionEvents {
            receiver: self.events?,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            browser: self.browser,
        })
    }
}

/// The session's sign-in browser, sign-in and sync, ready to start (see
/// [`AccountSession::prepare`]).
pub struct BackendStart {
    account: Account,
    store: Arc<Store>,
    context: TeamsContext,
    #[cfg(windows)]
    os_sso: bool,
    #[cfg(windows)]
    sign_in_title: String,
    endpoint: Option<String>,
    database: Option<PathBuf>,
    send_allowed: bool,
    user_input: Arc<user_activity::UserInput>,
    guest_tenant: Option<String>,
    refused_org: Option<String>,
    presence: presence_link::Unregister,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    browser: Option<crate::linux_browser::BrowserHost>,
    ui_events: mpsc::UnboundedSender<BackendEvent>,
}

impl BackendStart {
    /// Starts the browser and the backend. On Windows returns the WebView2 host that shows
    /// Teams' task dialogs, when the app runs its own.
    #[cfg(windows)]
    pub fn run(self) -> Option<Arc<webview::WebViewTransport>> {
        crate::windows_guest_sign_in::attach_ui_events(self.ui_events.clone());
        let (transport, host) = self.transport();
        self.start_backend(transport);
        host
    }

    #[cfg(not(windows))]
    pub fn run(self) {
        let transport = self.transport();
        self.start_backend(transport);
    }

    fn start_backend(self, transport: Arc<dyn session::Transport>) {
        let mut backend_events = backend::start_with_context(
            self.account,
            self.store,
            transport,
            self.send_allowed,
            user_activity::track(self.user_input),
            self.guest_tenant,
            self.refused_org,
            self.context,
            self.presence,
        );
        let ui_events = self.ui_events;
        app_base::runtime::handle().spawn(async move {
            while let Some(event) = backend_events.recv().await {
                if ui_events.send(event).is_err() {
                    break;
                }
            }
        });
    }

    #[cfg(windows)]
    fn transport(
        &self,
    ) -> (
        Arc<dyn session::Transport>,
        Option<Arc<webview::WebViewTransport>>,
    ) {
        let Some(endpoint) = self.endpoint.as_deref() else {
            let webview_folder = match self.context {
                TeamsContext::Work => WEBVIEW_FOLDER,
                TeamsContext::Personal => PERSONAL_WEBVIEW_FOLDER,
            };
            let user_data_folder = match self.database.as_deref().and_then(Path::parent) {
                Some(directory) => directory.join(webview_folder),
                None => data_path(&self.account, webview_folder),
            };
            crate::inline_video::configure(user_data_folder.clone(), self.os_sso);
            let transport = webview::start(webview::HostConfig {
                user_data_folder,
                os_sso: self.os_sso,
                window_title: self.sign_in_title.clone(),
                log: |line| app_base::diagnostics::record_host_line(line),
                apps: match self.context {
                    TeamsContext::Work => &session::App::ALL,
                    TeamsContext::Personal => &session::App::PERSONAL,
                },
            });
            crate::windows_guest_sign_in::install(transport.clone());
            return (transport.clone(), Some(transport));
        };
        (Arc::new(session::CdpTransport::new(endpoint)), None)
    }

    #[cfg(not(windows))]
    fn transport(&self) -> Arc<dyn session::Transport> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(browser) = &self.browser {
            return browser.start(self.store.clone());
        }
        Arc::new(session::CdpTransport::new(
            self.endpoint
                .as_deref()
                .unwrap_or(session::DEFAULT_ENDPOINT),
        ))
    }
}

impl SessionEvents {
    pub fn forward(self, state: Entity<AppState>, cx: &mut App) {
        let SessionEvents {
            mut receiver,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            browser,
        } = self;
        cx.spawn(async move |cx| {
            while let Some(event) = receiver.recv().await {
                let kind = event.kind();
                let started = std::time::Instant::now();
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if let Some(browser) = &browser {
                    browser.note_backend_event(&event);
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if let BackendEvent::GuestOrgRefused { tenant_id, scope } = &event
                    && let Some(browser) = &browser
                    && !state.read_with(cx, |state, _| state.in_call())
                    && browser.request_guest_sign_in(tenant_id, scope)
                {
                    continue;
                }
                #[cfg(windows)]
                crate::windows_guest_sign_in::note_backend_event(&event);
                #[cfg(windows)]
                if let BackendEvent::GuestOrgRefused { tenant_id, scope } = &event
                    && !state.read_with(cx, |state, _| state.in_call())
                    && crate::windows_guest_sign_in::request_guest_sign_in(tenant_id, scope)
                {
                    continue;
                }
                state.update(cx, |state, cx| state.apply(event, cx));
                app_base::diagnostics::record_if_slow(&kind, started.elapsed());
            }
        })
        .detach();
    }
}

fn data_path(account: &Account, name: &str) -> PathBuf {
    account
        .data_local_dir()
        .map(|folder| folder.join(name))
        .unwrap_or_else(|| PathBuf::from(name))
}

fn open_store(path: &Path) -> Store {
    for _ in 1..STORE_OPEN_ATTEMPTS {
        match Store::open(path) {
            Ok(store) => return store,
            Err(_) => std::thread::sleep(STORE_OPEN_INTERVAL),
        }
    }
    Store::open(path).expect("cache database")
}

/// Drops the work WebView2 profile once, so Microsoft's account picker shows after a refused
/// consumer token. The previous process may hold it a moment longer, hence the retries.
#[cfg(windows)]
pub fn drop_work_profile(account: &Account) {
    let folder = data_path(account, WEBVIEW_FOLDER);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while folder.exists() && std::time::Instant::now() < deadline {
        if std::fs::remove_dir_all(&folder).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if folder.exists() {
        app_base::diagnostics::record("os sso: the work profile could not be removed");
    } else {
        // Keep OS SSO off, but do not drop a fresh sign-in on every later start.
        app_base::account_context::mark_os_sso_profile_dropped(account);
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, AccountSession, AppState, Arguments, TeamsContext, user_activity};

    #[test]
    fn a_demo_session_stays_out_of_the_account_folder_and_starts_no_backend() {
        let arguments = Arguments {
            demo: true,
            ..Arguments::default()
        };
        let account = Account::named("session-test-demo").unwrap();
        let mut session = AccountSession::open(account.clone(), &arguments);
        #[cfg(windows)]
        session.start(&arguments, &user_activity::UserInput::new(), String::new());
        #[cfg(not(windows))]
        session.start(&arguments, &user_activity::UserInput::new());
        assert_eq!(session.account, account);
        assert!(session.mode.demo && !session.mode.needs_email_prompt);
        assert!(!account.data_local_dir().unwrap().exists());

        let mut state = AppState::new(session.store.clone(), session.mode);
        assert!(session.connect(&mut state).is_none());
        assert_eq!(state.account, account);
        assert!(state.browser.is_none());
    }

    #[test]
    fn a_session_opens_the_cache_the_database_flag_names() {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("cache.sqlite3");
        let arguments = Arguments {
            endpoint: Some("http://127.0.0.1:1".to_owned()),
            database: Some(database.clone()),
            ..Arguments::default()
        };
        let account = Account::named("session-test-database").unwrap();
        let session = AccountSession::open(account.clone(), &arguments);
        assert_eq!(session.mode.context, TeamsContext::Work);
        assert!(!session.mode.needs_email_prompt);
        assert!(database.is_file());
        assert!(!account.data_local_dir().unwrap().exists());
    }
}
