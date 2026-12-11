use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;
use session::guest_sign_in::GuestCheck;
use session::{App, Error, TabCommand, TabEvent, is_login_url};
use tokio::sync::watch;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, NavigationCompletedEventHandler,
    ProcessFailedEventHandler, SourceChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::cdp_failure::{CallContext, failure_reason, tab_state};
use crate::fanout::Subscribers;
use crate::host_dialog::{self, Dialog};
use crate::park::{ParkDecision, ParkGate};
use crate::sleep::{Activity, CallTally, Sleep, blocker, call_label};
use crate::transport::{GuestSignIn, HostState, UiRequest, WebViewTransport};
use crate::{BROWSER_ARGUMENTS, FORWARDED_EVENTS};

const WINDOW_CLASS: PCWSTR = w!("RustyTeamsWebView");
const WM_DRAIN: u32 = WM_APP;
const WM_RESTART: u32 = WM_APP + 1;
const LOGIN_TIMER: usize = 1;
const LOGIN_SHOW_DELAY_MS: u32 = 4000;
const PARK_TIMER: usize = 2;
const PARK_DELAY_MS: u32 = 60_000;
const SLEEP_TIMER: usize = 3;
const SLEEP_CHECK_MS: u32 = 60_000;
const BUSY_REPORT_EVERY: u32 = 10;
const GUEST_TIMER: usize = 4;
const GUEST_CHECK_MS: u32 = 500;
/// Checks in a row that see the guest token before the window hides, as on Linux.
const GUEST_READY_CHECKS: u32 = 4;
const GUEST_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the guest tenant is asked for a token of the refused scope while its window shows.
const GUEST_TOKEN_PROBE_EVERY: Duration = Duration::from_secs(4);
/// A guest sign-in window left this long counts as given up, so it no longer keeps the tab up.
const GUEST_SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const FULL_APP_TIMER: usize = 5;
/// The full Teams app loads this long after a parked start, once the first sync had the CPU.
const FULL_APP_DELAY_MS: u32 = 10_000;
const FULL_APP_RETRY_MS: u32 = 1_000;
/// As long as parking waits for running page calls (5 checks a minute apart).
const MAX_FULL_APP_WAITS: u32 = 300;
const LOGIN_PROMPT_INTERVAL: Duration = Duration::from_secs(600);
const WINDOW_WIDTH: i32 = 1100;
const WINDOW_HEIGHT: i32 = 800;

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub user_data_folder: PathBuf,
    /// OS single sign-on for the sign-in webview. Off once a consumer token was refused, so the
    /// account picker shows instead of the Windows account signing in again.
    pub os_sso: bool,
    pub window_title: String,
    pub log: fn(&str),
    /// Work or personal surface(s) this host opens and parks (ADR 0031).
    pub apps: &'static [App],
}

struct View {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
}

/// A guest org's sign-in in the Teams window: it hides once the page holds what finishes `check`.
struct GuestWait {
    id: u64,
    check: GuestCheck,
    opened: Instant,
    /// The tenant's Teams, until the page told which account is active before it navigates.
    pending_url: Option<String>,
    ready_checks: u32,
    probing: Option<Instant>,
    /// The token probe in flight (its number, when it started); one at a time.
    token_probe: Option<(u64, Instant)>,
    token_probes: u64,
    last_token_probe: Option<Instant>,
    /// The page's active account is not the expected one.
    other_account: bool,
}

pub(crate) struct Shared {
    config: HostConfig,
    windows: HashMap<App, HWND>,
    views: RefCell<HashMap<App, View>>,
    pub(crate) environment: RefCell<Option<ICoreWebView2Environment>>,
    pub(crate) dialogs: RefCell<HashMap<u64, Dialog>>,
    subscribers: RefCell<Subscribers>,
    park_gate: RefCell<ParkGate>,
    state: watch::Sender<HostState>,
    requests: mpsc::Receiver<UiRequest>,
    restarting: Cell<bool>,
    last_login_prompt: Cell<Option<Instant>>,
    sleep: RefCell<Sleep<TabCommand>>,
    sleep_blocker: Cell<Option<&'static str>>,
    calls: RefCell<CallTally>,
    busy_checks: Cell<u32>,
    guest: RefCell<Option<GuestWait>>,
    /// Since when the Teams window is shown for the home account's sign-in.
    home_sign_in: Cell<Option<Instant>>,
    full_app_waits: Cell<u32>,
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

pub(crate) fn shared() -> Option<Rc<Shared>> {
    SHARED.with(|slot| slot.borrow().clone())
}

/// Starts the WebView2 UI thread; the transport answers once both apps are loaded.
pub fn start(config: HostConfig) -> Arc<WebViewTransport> {
    let (requests_sender, requests) = mpsc::channel();
    let (state_sender, state) = watch::channel(HostState::default());
    let (window_sender, window_receiver) = mpsc::channel::<isize>();
    let failure_state = state_sender.clone();
    let spawned = std::thread::Builder::new()
        .name("webview2".into())
        .spawn(move || run(config, requests, state_sender, window_sender));
    if let Err(error) = spawned {
        failure_state
            .send_modify(|state| state.failure = Some(format!("no webview thread: {error}")));
    }
    let window = window_receiver.recv().ok();
    let waker = Arc::new(move || {
        if let Some(raw) = window {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_DRAIN, WPARAM(0), LPARAM(0));
            }
        }
    });
    Arc::new(WebViewTransport::new(requests_sender, waker, state))
}

fn run(
    config: HostConfig,
    requests: mpsc::Receiver<UiRequest>,
    state: watch::Sender<HostState>,
    window_sender: mpsc::Sender<isize>,
) {
    let fail = |reason: String| state.send_modify(|state| state.failure = Some(reason));
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        return fail(format!("COM: {error}"));
    }
    let Some(primary) = config.apps.first().copied() else {
        return fail("window: no apps configured".to_owned());
    };
    let windows = match create_windows(&config.window_title, config.apps) {
        Ok(windows) => windows,
        Err(error) => return fail(format!("window: {error}")),
    };
    // Copy the HWND: `windows` moves into `Shared` before `SetTimer` uses it.
    let Some(primary_window) = windows.get(&primary).copied() else {
        return fail(format!("window: missing {primary:?}"));
    };
    let _ = window_sender.send(primary_window.0 as isize);
    let shared = Rc::new(Shared {
        config,
        windows,
        views: RefCell::new(HashMap::new()),
        environment: RefCell::new(None),
        dialogs: RefCell::new(HashMap::new()),
        subscribers: RefCell::new(Subscribers::default()),
        park_gate: RefCell::new(ParkGate::default()),
        state,
        requests,
        restarting: Cell::new(false),
        last_login_prompt: Cell::new(None),
        sleep: RefCell::new(Sleep::default()),
        sleep_blocker: Cell::new(None),
        calls: RefCell::new(CallTally::default()),
        busy_checks: Cell::new(0),
        guest: RefCell::new(None),
        home_sign_in: Cell::new(None),
        full_app_waits: Cell::new(0),
    });
    SHARED.with(|slot| *slot.borrow_mut() = Some(shared.clone()));
    load(&shared);
    unsafe { SetTimer(Some(primary_window), SLEEP_TIMER, SLEEP_CHECK_MS, None) };
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn create_windows(title: &str, apps: &[App]) -> windows::core::Result<HashMap<App, HWND>> {
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_procedure),
        hInstance: instance,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassW(&class) };
    let title = HSTRING::from(title);
    let mut windows = HashMap::new();
    for app in apps {
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                WINDOW_CLASS,
                &title,
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                WINDOW_WIDTH,
                WINDOW_HEIGHT,
                None,
                None,
                Some(instance),
                None,
            )
        }?;
        windows.insert(*app, window);
    }
    Ok(windows)
}

/// `perf: ` lines to `HostConfig::log` are timing milestones; the app adds the time.
static FIRST_PAGE_LOADED: AtomicBool = AtomicBool::new(false);
/// `load` runs again after a host restart; only the first ready is a startup milestone.
static FIRST_READY: AtomicBool = AtomicBool::new(false);

/// With a profile from an earlier run, Teams starts on its park page: the MSAL cache there is
/// enough for tokens, so sync does not wait for the full web app, which loads a little later.
/// Without a usable cache the session finds no token and wakes the tab onto the full app.
fn load(shared: &Rc<Shared>) {
    let parked =
        shared.config.user_data_folder.exists() && shared.windows.contains_key(&App::Teams);
    if parked {
        shared.sleep.borrow_mut().starting(App::Teams);
    }
    let first_url = |app: App| {
        if parked && app == App::Teams {
            app.park_url(false)
        } else {
            app.start_url(false)
        }
    };
    match create_views(shared, first_url) {
        Ok(()) => {
            if !FIRST_READY.swap(true, Ordering::Relaxed) {
                (shared.config.log)("perf: webview2 ready");
            }
            if parked {
                (shared.config.log)("webview2: Teams starts on its park page");
                shared.full_app_waits.set(0);
                unsafe {
                    SetTimer(
                        Some(shared.windows[&App::Teams]),
                        FULL_APP_TIMER,
                        FULL_APP_DELAY_MS,
                        None,
                    )
                };
            }
            shared.state.send_modify(|state| {
                state.ready = true;
                state.failure = None;
            })
        }
        Err(reason) => shared.state.send_modify(|state| {
            state.ready = false;
            state.failure = Some(reason);
        }),
    }
}

fn create_views(
    shared: &Rc<Shared>,
    first_url: impl Fn(App) -> &'static str,
) -> std::result::Result<(), String> {
    let environment = create_environment(&shared.config.user_data_folder, shared.config.os_sso)?;
    *shared.environment.borrow_mut() = Some(environment.clone());
    for app in shared.config.apps.iter().copied() {
        let view = create_view(shared, &environment, app, first_url(app))
            .map_err(|error| format!("{app} webview: {error}"))?;
        shared.views.borrow_mut().insert(app, view);
    }
    Ok(())
}

pub(crate) fn environment_options(os_sso: bool) -> ICoreWebView2EnvironmentOptions {
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(BROWSER_ARGUMENTS.to_owned());
        options.set_allow_single_sign_on_using_os_primary_account(os_sso);
    }
    options.into()
}

fn create_environment(
    user_data_folder: &std::path::Path,
    os_sso: bool,
) -> std::result::Result<ICoreWebView2Environment, String> {
    let options = environment_options(os_sso);
    let folder = HSTRING::from(user_data_folder.as_os_str());
    let (sender, receiver) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, environment| {
            code?;
            let _ = sender.send(environment);
            Ok(())
        }),
    )
    .map_err(|error| format!("WebView2 runtime: {error}"))?;
    receiver
        .recv()
        .ok()
        .flatten()
        .ok_or_else(|| "WebView2 runtime returned no environment".to_owned())
}

fn create_view(
    shared: &Rc<Shared>,
    environment: &ICoreWebView2Environment,
    app: App,
    first_url: &str,
) -> windows::core::Result<View> {
    let window = shared.windows[&app];
    let (sender, receiver) = mpsc::channel();
    let creator = environment.clone();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            creator
                .CreateCoreWebView2Controller(window, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, controller| {
            code?;
            let _ = sender.send(controller);
            Ok(())
        }),
    )
    .map_err(|error| match error {
        webview2_com::Error::WindowsError(error) => error,
        other => windows::core::Error::new(windows::core::HRESULT(-1), other.to_string()),
    })?;
    let controller =
        receiver.recv().ok().flatten().ok_or_else(|| {
            windows::core::Error::new(windows::core::HRESULT(-1), "no controller")
        })?;
    let webview = unsafe { controller.CoreWebView2() }?;
    fit(window, &controller);
    unsafe {
        controller.SetIsVisible(true)?;
        webview.Settings()?.SetIsStatusBarEnabled(false)?;
    }
    watch_source(&webview, app)?;
    watch_loads(&webview, app)?;
    watch_failures(&webview, app)?;
    forward_events(&webview, app)?;
    unsafe { webview.Navigate(&HSTRING::from(first_url)) }?;
    Ok(View {
        controller,
        webview,
    })
}

fn watch_source(webview: &ICoreWebView2, app: App) -> windows::core::Result<()> {
    let mut token = 0;
    let handler = SourceChangedEventHandler::create(Box::new(move |sender, _| {
        if let (Some(sender), Some(shared)) = (sender, shared()) {
            on_source_changed(&shared, app, source_of(&sender));
        }
        Ok(())
    }));
    unsafe { webview.add_SourceChanged(&handler, &mut token) }
}

fn watch_loads(webview: &ICoreWebView2, app: App) -> windows::core::Result<()> {
    let mut token = 0;
    let handler = NavigationCompletedEventHandler::create(Box::new(move |sender, _| {
        let (Some(sender), Some(shared)) = (sender, shared()) else {
            return Ok(());
        };
        if !FIRST_PAGE_LOADED.swap(true, Ordering::Relaxed) {
            (shared.config.log)("perf: webview2 first page loaded");
        }
        let url = current_url(&shared, app);
        let waiting = shared.sleep.borrow_mut().loaded(app);
        for command in waiting {
            call(&shared, app, command);
        }
        if is_running_app(app, &url) {
            unsafe { SetTimer(Some(shared.windows[&app]), PARK_TIMER, PARK_DELAY_MS, None) };
            if shared.park_gate.borrow().held(app) {
                set_memory_level(&sender, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                release_memory(&sender);
            }
        } else if app.is_park_url(&url) {
            release_memory(&sender);
        }
        Ok(())
    }));
    unsafe { webview.add_NavigationCompleted(&handler, &mut token) }
}

fn is_running_app(app: App, url: &str) -> bool {
    app.is_app_url(url) && !app.is_park_url(url)
}

fn park(shared: &Shared, app: App) {
    if let Some(webview) = webview_of(shared, app)
        && is_running_app(app, &current_url(shared, app))
    {
        set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
        unsafe {
            let _ = webview.Navigate(&HSTRING::from(app.park_url(false)));
        }
    }
}

/// A held tab stays loaded for the whole call, so its renderer is told to shrink instead of being parked.
fn hold(shared: &Rc<Shared>, app: App, held: bool) {
    if held {
        wake_views(shared, None);
    }
    shared.park_gate.borrow_mut().hold(app, held);
    if held
        && let Some(webview) = webview_of(shared, app)
        && is_running_app(app, &current_url(shared, app))
    {
        set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
        release_memory(&webview);
    }
}

fn set_memory_level(webview: &ICoreWebView2, level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL) {
    if let Ok(webview) = webview.cast::<ICoreWebView2_19>() {
        unsafe {
            let _ = webview.SetMemoryUsageTargetLevel(level);
        }
    }
}

// The park page stays same-site, so the renderer keeps the app heap until it is told to shrink.
fn release_memory(webview: &ICoreWebView2) {
    let ignore = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    unsafe {
        let _ = webview.CallDevToolsProtocolMethod(
            w!("Memory.simulatePressureNotification"),
            w!(r#"{"level":"critical"}"#),
            &ignore,
        );
    }
}

fn watch_failures(webview: &ICoreWebView2, app: App) -> windows::core::Result<()> {
    let mut token = 0;
    let handler = ProcessFailedEventHandler::create(Box::new(move |sender, arguments| {
        let (Some(sender), Some(arguments), Some(shared)) = (sender, arguments, shared()) else {
            return Ok(());
        };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        unsafe { arguments.ProcessFailedKind(&mut kind) }?;
        if shared.sleep.borrow().asleep() {
            return Ok(());
        }
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
            if !shared.restarting.replace(true) {
                unsafe {
                    PostMessageW(Some(shared.windows[&app]), WM_RESTART, WPARAM(0), LPARAM(0))
                }?;
            }
        } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
        {
            unsafe { sender.Reload() }?;
        }
        Ok(())
    }));
    unsafe { webview.add_ProcessFailed(&handler, &mut token) }
}

fn forward_events(webview: &ICoreWebView2, app: App) -> windows::core::Result<()> {
    for name in FORWARDED_EVENTS {
        let receiver = unsafe { webview.GetDevToolsProtocolEventReceiver(&HSTRING::from(name)) }?;
        let mut token = 0;
        let handler =
            DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, arguments| {
                let (Some(arguments), Some(shared)) = (arguments, shared()) else {
                    return Ok(());
                };
                let mut parameters = PWSTR::null();
                unsafe { arguments.ParameterObjectAsJson(&mut parameters) }?;
                let event = TabEvent {
                    method: name.to_owned(),
                    params: serde_json::from_str(&take_pwstr(parameters)).unwrap_or(Value::Null),
                };
                shared.subscribers.borrow_mut().publish(app, &event);
                Ok(())
            }));
        unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token) }?;
    }
    Ok(())
}

fn source_of(webview: &ICoreWebView2) -> String {
    let mut source = PWSTR::null();
    match unsafe { webview.Source(&mut source) } {
        Ok(()) => take_pwstr(source),
        Err(_) => String::new(),
    }
}

/// Loads the full Teams app on a tab that started parked. A sign-in, a wake or a guest sign-in
/// that moved the tab on already did it; a guest sign-in that is about to move it does too.
fn load_full_app(shared: &Shared, app: App) {
    if shared.guest.borrow().is_some()
        || shared.sleep.borrow().asleep()
        || !app.is_park_url(&current_url(shared, app))
    {
        return;
    }
    let Some(webview) = webview_of(shared, app) else {
        return;
    };
    // The navigation ends the page context of running calls, so it waits for them as parking
    // does: as long as the tab is held, and up to MAX_FULL_APP_WAITS checks for a call whose
    // page promise never settles.
    let gate = shared.park_gate.borrow();
    let held = gate.held(app);
    let waits = shared.full_app_waits.get();
    let busy = !held && gate.in_flight(app) > 0 && waits < MAX_FULL_APP_WAITS;
    if held || busy {
        if busy {
            shared.full_app_waits.set(waits + 1);
        }
        unsafe {
            SetTimer(
                Some(shared.windows[&app]),
                FULL_APP_TIMER,
                FULL_APP_RETRY_MS,
                None,
            )
        };
        return;
    }
    drop(gate);
    (shared.config.log)("perf: webview2 full Teams app loading");
    shared.sleep.borrow_mut().starting(app);
    set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
    unsafe {
        // The parked tab's origin says whether the tenant reaches Teams through MCAS.
        let _ = webview.Navigate(&HSTRING::from(
            app.start_url_like(&current_url(shared, app)),
        ));
    }
}

/// Shows the Teams window on a guest tenant's Teams (`url`), where that tenant asks for its
/// sign-in. It stays up on the app until the page holds what finishes `check` (ADR 0017). The
/// page is asked first which account is active, so another one picked there does not finish it.
fn start_guest_sign_in(shared: &Rc<Shared>, id: u64, url: String, mut check: GuestCheck) {
    let app = App::Teams;
    end_guest_sign_in(shared, GuestSignIn::Abandoned);
    let webview = shared
        .windows
        .contains_key(&app)
        .then(|| {
            wake_views(shared, None);
            webview_of(shared, app)
        })
        .flatten();
    let Some(webview) = webview else {
        shared.state.send_modify(|state| {
            state.guest_sign_in = GuestSignIn::Abandoned;
            state.guest_sign_in_id = id;
        });
        return;
    };
    check.since_ms = unix_millis();
    check.home_account = session::guest_sign_in::home_account().map(str::to_owned);
    let expression = session::guest_sign_in::guest_page_expression(&check.realm);
    *shared.guest.borrow_mut() = Some(GuestWait {
        id,
        check,
        opened: Instant::now(),
        pending_url: Some(url),
        ready_checks: 0,
        probing: None,
        token_probe: None,
        token_probes: 0,
        last_token_probe: None,
        other_account: false,
    });
    let on_app = app.is_app_url(&current_url(shared, app));
    let asked = on_app
        && evaluate_guest_page(&webview, &expression, move |report| {
            if let Some(shared) = self::shared() {
                if let Some(guest) = shared.guest.borrow_mut().as_mut()
                    && guest.id == id
                {
                    guest.check.home_account = session::guest_sign_in::expected_home_account(
                        report
                            .as_ref()
                            .and_then(session::guest_sign_in::active_home_account),
                    );
                }
                navigate_guest_sign_in(&shared, id);
            }
        });
    if asked {
        // Checks also move on when the page does not answer.
        unsafe {
            SetTimer(
                Some(shared.windows[&app]),
                GUEST_TIMER,
                GUEST_CHECK_MS,
                None,
            )
        };
    } else {
        navigate_guest_sign_in(shared, id);
    }
}

/// Moves the Teams window of guest sign-in `id` onto that tenant's Teams and shows it.
fn navigate_guest_sign_in(shared: &Shared, id: u64) {
    let app = App::Teams;
    let url = match shared.guest.borrow_mut().as_mut() {
        Some(guest) if guest.id == id => guest.pending_url.take(),
        _ => None,
    };
    let (Some(url), Some(webview)) = (url, webview_of(shared, app)) else {
        return;
    };
    set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
    unsafe {
        let _ = webview.Navigate(&HSTRING::from(url));
    }
    shared.state.send_modify(|state| {
        state.guest_sign_in = GuestSignIn::Shown;
        state.guest_sign_in_id = id;
        state.guest_other_account = false;
    });
    show(shared, app);
    unsafe {
        SetTimer(
            Some(shared.windows[&app]),
            GUEST_TIMER,
            GUEST_CHECK_MS,
            None,
        )
    };
}

/// Runs the guest page report in `webview`; `answered` gets it, or `None` when the page could
/// not answer. `false` when the call could not start (then `answered` never runs).
fn evaluate_guest_page(
    webview: &ICoreWebView2,
    expression: &str,
    answered: impl FnOnce(Option<Value>) + 'static,
) -> bool {
    let parameters = serde_json::json!({
        "expression": expression,
        "returnByValue": true,
        "awaitPromise": true,
    })
    .to_string();
    let mut answered = Some(answered);
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |code, json| {
            let report = code
                .is_ok()
                .then(|| serde_json::from_str::<Value>(&json).ok())
                .flatten()
                .and_then(|answer| answer.pointer("/result/value").cloned());
            if let Some(answered) = answered.take() {
                answered(report);
            }
            Ok(())
        }));
    unsafe {
        webview.CallDevToolsProtocolMethod(
            w!("Runtime.evaluate"),
            &HSTRING::from(parameters),
            &handler,
        )
    }
    .is_ok()
}

/// Asks the page whether the guest tenant has its token yet, one report at a time, and every
/// GUEST_TOKEN_PROBE_EVERY asks the tenant itself for a token of the refused scope (one probe at a
/// time): Teams web may never ask for that resource on its own. A window left open for
/// GUEST_SIGN_IN_TIMEOUT is given up.
fn check_guest_sign_in(shared: &Rc<Shared>) {
    let app = App::Teams;
    let (id, report, probe) = {
        let mut slot = shared.guest.borrow_mut();
        let Some(guest) = slot.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(shared.windows[&app]), GUEST_TIMER);
            }
            return;
        };
        if guest.opened.elapsed() >= GUEST_SIGN_IN_TIMEOUT {
            drop(slot);
            (shared.config.log)("webview2: guest org sign-in timed out");
            end_guest_sign_in(shared, GuestSignIn::Abandoned);
            return;
        }
        if guest.pending_url.is_some() {
            if guest.opened.elapsed() >= GUEST_PROBE_TIMEOUT {
                let id = guest.id;
                drop(slot);
                navigate_guest_sign_in(shared, id);
            }
            return;
        }
        if !is_running_app(app, &current_url(shared, app)) {
            guest.ready_checks = 0;
            return;
        }
        let now = Instant::now();
        let reporting = guest
            .probing
            .is_some_and(|started| started.elapsed() < GUEST_PROBE_TIMEOUT);
        let report = (!reporting).then(|| {
            guest.probing = Some(now);
            (
                session::guest_sign_in::guest_page_expression(&guest.check.realm),
                guest.check.clone(),
            )
        });
        let probe_due = !guest
            .token_probe
            .is_some_and(|(_, started)| started.elapsed() < GUEST_PROBE_TIMEOUT)
            && guest
                .last_token_probe
                .is_none_or(|last| last.elapsed() >= GUEST_TOKEN_PROBE_EVERY);
        let probe = probe_due
            .then(|| session::guest_sign_in::guest_token_probe_expression(&guest.check))
            .flatten()
            .map(|expression| {
                guest.token_probes += 1;
                guest.token_probe = Some((guest.token_probes, now));
                guest.last_token_probe = Some(now);
                (guest.token_probes, expression)
            });
        (guest.id, report, probe)
    };
    let Some(webview) = webview_of(shared, app) else {
        if let Some(guest) = shared.guest.borrow_mut().as_mut() {
            guest.probing = None;
            guest.token_probe = None;
        }
        return;
    };
    if let Some((expression, check)) = report {
        let sent = evaluate_guest_page(&webview, &expression, move |report| {
            let (ready, other_account) = report.map_or((false, false), |report| {
                (
                    session::guest_sign_in::guest_sign_in_ready(&report, &check, unix_millis()),
                    session::guest_sign_in::other_account_active(&report, &check),
                )
            });
            if let Some(shared) = self::shared() {
                guest_checked(&shared, id, ready, other_account);
            }
        });
        if !sent && let Some(guest) = shared.guest.borrow_mut().as_mut() {
            guest.probing = None;
        }
    }
    if let Some((number, expression)) = probe {
        let sent = evaluate_guest_page(&webview, &expression, move |answer| {
            let token = answer
                .as_ref()
                .is_some_and(session::guest_sign_in::guest_token_probe_ready);
            if let Some(shared) = self::shared() {
                guest_token_probed(&shared, id, number, token);
            }
        });
        if !sent
            && let Some(guest) = shared.guest.borrow_mut().as_mut()
            && guest.token_probe.is_some_and(|(probe, _)| probe == number)
        {
            guest.token_probe = None;
        }
    }
}

fn guest_checked(shared: &Shared, id: u64, ready: bool, other_account: bool) {
    let finished = {
        let mut slot = shared.guest.borrow_mut();
        let Some(guest) = slot.as_mut().filter(|guest| guest.id == id) else {
            return;
        };
        guest.probing = None;
        guest.ready_checks = if ready { guest.ready_checks + 1 } else { 0 };
        if guest.other_account != other_account {
            guest.other_account = other_account;
            shared
                .state
                .send_modify(|state| state.guest_other_account = other_account);
        }
        guest.ready_checks >= GUEST_READY_CHECKS
    };
    if finished {
        (shared.config.log)("webview2: guest org sign-in finished");
        end_guest_sign_in(shared, GuestSignIn::Finished);
    }
}

/// The answer of token probe `number` of guest sign-in `id`: a token finishes the sign-in.
fn guest_token_probed(shared: &Shared, id: u64, number: u64, token: bool) {
    {
        let mut slot = shared.guest.borrow_mut();
        let Some(guest) = slot.as_mut().filter(|guest| guest.id == id) else {
            return;
        };
        if guest.token_probe.is_some_and(|(probe, _)| probe == number) {
            guest.token_probe = None;
        }
        if !token {
            return;
        }
    }
    (shared.config.log)("webview2: guest org gave a token: sign-in finished");
    end_guest_sign_in(shared, GuestSignIn::Finished);
}

/// Whether the Teams window is up for the home account's sign-in; one left alone too long no
/// longer counts, so the tab can park again.
fn home_sign_in_shown(shared: &Shared) -> bool {
    let started = shared.home_sign_in.get();
    let shown = crate::park::sign_in_keeps_tab(started, Instant::now(), GUEST_SIGN_IN_TIMEOUT);
    if started.is_some() && !shown {
        shared.home_sign_in.set(None);
        (shared.config.log)("webview2: home sign-in window left alone, given up");
        // Hidden now, as the tab may park on its next tick.
        if shared.guest.borrow().is_none()
            && let Some(&window) = shared.windows.get(&App::Teams)
        {
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
            }
        }
    }
    shown
}

/// Shows the Teams window for the home account's sign-in on the running Teams app, where Teams
/// web asks for it. A sleeping or parked tab is brought back to Teams first: the park page has
/// nothing to sign in on. A tab already on Teams (or on Microsoft's sign-in) stays where it is.
/// MSAL's popup, if Teams uses one, opens as WebView2's own window, which shares this profile.
fn start_home_sign_in(shared: &Rc<Shared>) {
    let app = App::Teams;
    if !shared.windows.contains_key(&app) {
        (shared.config.log)("webview2: no Teams window to show for the home sign-in");
        return;
    }
    shared.home_sign_in.set(Some(Instant::now()));
    (shared.config.log)("webview2: Teams window shown for the home sign-in");
    unsafe {
        let _ = KillTimer(Some(shared.windows[&app]), PARK_TIMER);
    }
    if shared.sleep.borrow().asleep() {
        wake_views(shared, Some(app));
    } else {
        let url = current_url(shared, app);
        if !is_running_app(app, &url)
            && !is_login_url(&url)
            && let Some(webview) = webview_of(shared, app)
        {
            shared.sleep.borrow_mut().starting(app);
            set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            unsafe {
                let _ = webview.Navigate(&HSTRING::from(app.start_url_like(&url)));
            }
        }
    }
    show(shared, app);
}

/// The home sign-in is over (`why`): the window hides and the tab may park again.
fn end_home_sign_in(shared: &Shared, why: &str) {
    if shared.home_sign_in.take().is_none() {
        return;
    }
    (shared.config.log)(&format!("webview2: home sign-in ended: {why}"));
    let app = App::Teams;
    let Some(&window) = shared.windows.get(&app) else {
        return;
    };
    if shared.guest.borrow().is_none() {
        unsafe {
            let _ = ShowWindow(window, SW_HIDE);
        }
    }
    if is_running_app(app, &current_url(shared, app)) {
        unsafe { SetTimer(Some(window), PARK_TIMER, PARK_DELAY_MS, None) };
    }
}

fn end_guest_sign_in(shared: &Shared, outcome: GuestSignIn) {
    let Some(guest) = shared.guest.borrow_mut().take() else {
        return;
    };
    if let Some(&window) = shared.windows.get(&App::Teams) {
        unsafe {
            let _ = KillTimer(Some(window), GUEST_TIMER);
            let _ = ShowWindow(window, SW_HIDE);
        }
    }
    shared.state.send_modify(|state| {
        state.guest_sign_in = outcome;
        state.guest_sign_in_id = guest.id;
        state.guest_other_account = false;
    });
}

fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn on_source_changed(shared: &Shared, app: App, url: String) {
    let window = shared.windows[&app];
    let login = is_login_url(&url);
    let on_app = app.is_app_url(&url);
    shared.state.send_modify(|state| {
        state.urls.insert(app, url);
    });
    unsafe {
        if login {
            SetTimer(Some(window), LOGIN_TIMER, LOGIN_SHOW_DELAY_MS, None);
        } else if on_app {
            let _ = KillTimer(Some(window), LOGIN_TIMER);
            // A guest sign-in hides once that tenant has its token, not on the first app page,
            // and a home sign-in once the session works again: Teams' own route changes also
            // land here.
            if shared.guest.borrow().is_none() && !home_sign_in_shown(shared) {
                let _ = ShowWindow(window, SW_HIDE);
            }
        }
    }
}

fn webview_of(shared: &Shared, app: App) -> Option<ICoreWebView2> {
    shared
        .views
        .borrow()
        .get(&app)
        .map(|view| view.webview.clone())
}

fn current_url(shared: &Shared, app: App) -> String {
    shared
        .state
        .borrow()
        .urls
        .get(&app)
        .cloned()
        .unwrap_or_default()
}

fn drain(shared: &Rc<Shared>) {
    while let Ok(request) = shared.requests.try_recv() {
        match request {
            UiRequest::Call { app, command } => call(shared, app, command),
            UiRequest::Subscribe { app, sink } => shared.subscribers.borrow_mut().add(app, sink),
            UiRequest::Wake { app } => wake(shared, app),
            UiRequest::Hold { app, held } => hold(shared, app, held),
            UiRequest::GuestSignIn { id, url, check } => {
                start_guest_sign_in(shared, id, url, check)
            }
            UiRequest::Show { app } => {
                if shared.windows.contains_key(&app) {
                    show(shared, app);
                }
            }
            UiRequest::HomeSignIn { active: true } => start_home_sign_in(shared),
            UiRequest::HomeSignIn { active: false } => end_home_sign_in(shared, "session works"),
            UiRequest::Retry => {
                if !shared.state.borrow().ready && !shared.restarting.replace(true) {
                    restart(shared);
                }
            }
            UiRequest::OpenDialog { id, spec, events } => {
                wake_views(shared, None);
                host_dialog::open(shared, id, spec, events)
            }
            UiRequest::Dialog { id, command } => host_dialog::run(shared, id, command),
        }
    }
}

fn call(shared: &Rc<Shared>, app: App, command: TabCommand) {
    shared.sleep.borrow_mut().touch(Instant::now());
    shared.calls.borrow_mut().note(format!(
        "{app} {}",
        call_label(&command.method, &command.params)
    ));
    wake_views(shared, None);
    let Some(command) = shared.sleep.borrow_mut().admit(app, command) else {
        return;
    };
    let Some(webview) = webview_of(shared, app) else {
        return command.respond(Err(Error::Cdp("webview is restarting".into())));
    };
    let parameters_json = command.params.to_string();
    let parameters_bytes = parameters_json.len();
    let method = HSTRING::from(command.method.as_str());
    let parameters = HSTRING::from(parameters_json);
    let pending = Rc::new(RefCell::new(Some(command)));
    let answered = pending.clone();
    shared.park_gate.borrow_mut().command_started(app);
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |code, json| {
            if let Some(command) = answered.borrow_mut().take() {
                let result = match code {
                    Ok(()) => Ok(serde_json::from_str(&json).unwrap_or(Value::Null)),
                    Err(error) => Err(Error::Cdp(describe_failure(
                        app,
                        &command.method,
                        parameters_bytes,
                        &error.to_string(),
                        &json,
                    ))),
                };
                if let Some(shared) = self::shared() {
                    shared.park_gate.borrow_mut().command_finished(app);
                }
                command.respond(result);
            }
            Ok(())
        }));
    if let Err(error) =
        unsafe { webview.CallDevToolsProtocolMethod(&method, &parameters, &handler) }
        && let Some(command) = pending.borrow_mut().take()
    {
        let reason = describe_failure(
            app,
            &command.method,
            parameters_bytes,
            &error.to_string(),
            "",
        );
        shared.park_gate.borrow_mut().command_finished(app);
        command.respond(Err(Error::Cdp(reason)));
    }
}

fn describe_failure(
    app: App,
    method: &str,
    parameters_bytes: usize,
    hresult: &str,
    json: &str,
) -> String {
    let (tab, in_flight) = match shared() {
        Some(shared) => (
            tab_state(app, &current_url(&shared, app)),
            shared.park_gate.borrow().in_flight(app),
        ),
        None => ("unknown", 0),
    };
    let context = CallContext {
        method,
        params_bytes: parameters_bytes,
        tab,
        in_flight,
    };
    failure_reason(&context, hresult, json)
}

fn wake(shared: &Rc<Shared>, app: App) {
    if shared.sleep.borrow().asleep() {
        wake_views(shared, Some(app));
        return;
    }
    let Some(webview) = webview_of(shared, app) else {
        return;
    };
    let url = current_url(shared, app);
    if is_login_url(&url) {
        prompt_login(shared, app);
        return;
    }
    set_memory_level(&webview, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
    unsafe {
        let _ = if is_running_app(app, &url) {
            webview.Reload()
        } else {
            webview.Navigate(&HSTRING::from(app.start_url(false)))
        };
    }
}

fn prompt_login(shared: &Shared, app: App) {
    let recently = shared
        .last_login_prompt
        .get()
        .is_some_and(|shown| shown.elapsed() < LOGIN_PROMPT_INTERVAL);
    let visible = unsafe { IsWindowVisible(shared.windows[&app]) }.as_bool();
    if !recently && !visible {
        shared.last_login_prompt.set(Some(Instant::now()));
        show(shared, app);
    }
}

fn show(shared: &Shared, app: App) {
    let window = shared.windows[&app];
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
    if let Some(view) = shared.views.borrow().get(&app) {
        fit(window, &view.controller);
    }
}

fn restart(shared: &Rc<Shared>) {
    end_guest_sign_in(shared, GuestSignIn::Abandoned);
    shared.state.send_modify(|state| state.ready = false);
    let stranded = shared.sleep.borrow_mut().reset();
    for command in stranded {
        command.respond(Err(Error::Cdp("webview is restarting".into())));
    }
    shared.subscribers.borrow_mut().clear();
    shared.park_gate.borrow_mut().forget_commands();
    host_dialog::close_all(shared);
    let views: Vec<View> = shared
        .views
        .borrow_mut()
        .drain()
        .map(|(_, view)| view)
        .collect();
    for view in views {
        unsafe {
            let _ = view.controller.Close();
        }
    }
    load(shared);
    shared.restarting.set(false);
}

/// All apps parked and unused for a while: the web views close so the browser processes exit.
fn maybe_sleep(shared: &Rc<Shared>) {
    let apps = shared.config.apps;
    let urls: Vec<String> = apps.iter().map(|&app| current_url(shared, app)).collect();
    let activity = Activity {
        restarting: shared.restarting.get(),
        all_parked: apps
            .iter()
            .zip(&urls)
            .all(|(app, url)| app.is_park_url(url)),
        login_pending: urls.iter().any(|url| is_login_url(url)),
        held: apps.iter().any(|&app| shared.park_gate.borrow().held(app)),
        in_flight: apps
            .iter()
            .any(|&app| shared.park_gate.borrow().in_flight(app) > 0),
        dialogs_open: !shared.dialogs.borrow().is_empty(),
        subscribed: shared.subscribers.borrow_mut().has_live(),
    };
    if !shared.sleep.borrow().quiet(Instant::now()) {
        let checks = shared.busy_checks.get() + 1;
        shared.busy_checks.set(checks % BUSY_REPORT_EVERY);
        if checks == BUSY_REPORT_EVERY && !shared.sleep.borrow().asleep() {
            let summary = shared.calls.borrow_mut().summary();
            (shared.config.log)(&format!(
                "webview: busy, calls in the last {BUSY_REPORT_EVERY} min: {summary}"
            ));
        }
        return;
    }
    shared.busy_checks.set(0);
    let blocked = blocker(activity);
    if blocked != shared.sleep_blocker.replace(blocked)
        && let Some(reason) = blocked
    {
        (shared.config.log)(&format!("webview: stays awake, {reason}"));
    }
    if blocked.is_some() {
        return;
    }
    shared.sleep.borrow_mut().fall_asleep();
    (shared.config.log)("webview: asleep");
    let views: Vec<View> = shared
        .views
        .borrow_mut()
        .drain()
        .map(|(_, view)| view)
        .collect();
    for view in views {
        unsafe {
            let _ = view.controller.Close();
        }
    }
    *shared.environment.borrow_mut() = None;
}

/// Brings the web views back at the park page, or `full` at the running app when it was asked to reload.
fn wake_views(shared: &Rc<Shared>, full: Option<App>) {
    if !shared.sleep.borrow_mut().wake(shared.config.apps) {
        return;
    }
    (shared.config.log)(&match full {
        Some(app) => format!("webview: awake, {app} reloads"),
        None => "webview: awake".to_owned(),
    });
    let outcome = create_views(shared, |app| {
        if Some(app) == full {
            app.start_url(false)
        } else {
            app.park_url(false)
        }
    });
    if let Err(reason) = outcome {
        let stranded = shared.sleep.borrow_mut().reset();
        for command in stranded {
            command.respond(Err(Error::Cdp(reason.clone())));
        }
        shared.state.send_modify(|state| {
            state.ready = false;
            state.failure = Some(reason);
        });
    }
}

pub(crate) fn fit(window: HWND, controller: &ICoreWebView2Controller) {
    let mut bounds = RECT::default();
    unsafe {
        if GetClientRect(window, &mut bounds).is_ok() {
            let _ = controller.SetBounds(bounds);
        }
    }
}

fn app_of(shared: &Shared, window: HWND) -> Option<App> {
    shared
        .windows
        .iter()
        .find_map(|(&app, &candidate)| (candidate == window).then_some(app))
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(shared) = shared() else {
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    };
    match message {
        WM_DRAIN => drain(&shared),
        WM_RESTART => restart(&shared),
        WM_SIZE => {
            if let Some(app) = app_of(&shared, window)
                && let Some(view) = shared.views.borrow().get(&app)
            {
                fit(window, &view.controller);
            }
        }
        WM_TIMER if wparam.0 == LOGIN_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), LOGIN_TIMER);
            }
            if let Some(app) = app_of(&shared, window)
                && is_login_url(&current_url(&shared, app))
            {
                show(&shared, app);
                shared.last_login_prompt.set(Some(Instant::now()));
            }
        }
        WM_TIMER if wparam.0 == SLEEP_TIMER => maybe_sleep(&shared),
        WM_TIMER if wparam.0 == PARK_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), PARK_TIMER);
            }
            if let Some(app) = app_of(&shared, window) {
                let decision = if shared.guest.borrow().is_some()
                    || (app == App::Teams && home_sign_in_shown(&shared))
                {
                    ParkDecision::Wait
                } else {
                    shared.park_gate.borrow_mut().decide(app)
                };
                match decision {
                    ParkDecision::Park => park(&shared, app),
                    ParkDecision::Wait => unsafe {
                        SetTimer(Some(window), PARK_TIMER, PARK_DELAY_MS, None);
                    },
                }
            }
        }
        WM_TIMER if wparam.0 == GUEST_TIMER => check_guest_sign_in(&shared),
        WM_TIMER if wparam.0 == FULL_APP_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), FULL_APP_TIMER);
            }
            if let Some(app) = app_of(&shared, window) {
                load_full_app(&shared, app);
            }
        }
        WM_CLOSE => {
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
            }
            // Closing the guest sign-in gives it up, as on Linux: the app leaves that org.
            if app_of(&shared, window) == Some(App::Teams) {
                end_guest_sign_in(&shared, GuestSignIn::Abandoned);
                end_home_sign_in(&shared, "window closed");
            }
        }
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}
