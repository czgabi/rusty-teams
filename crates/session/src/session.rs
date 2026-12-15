use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use crate::app::App;
use crate::error::{Error, Result};
use crate::events::TabControl;
use crate::home_refusal::{HomeRefusal, Turn};
use crate::native::NativeHttp;
use crate::request::{ApiResponse, Method, Outcome, Request, WireRequest, WireResult};
use crate::scope::Scope;
use crate::trace::{self, Phase, RequestTrace, seconds};
use crate::transport::{CdpTransport, Transport};
use crate::trusted_url::may_carry_credentials;

pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:9222";
pub const UNSEAL_SCRIPT: &str = include_str!("../assets/unseal.js");
pub(crate) static FETCH_SCRIPT: LazyLock<String> =
    LazyLock::new(|| include_str!("../assets/fetch.js").replace("__UNSEAL__", UNSEAL_SCRIPT));
pub(crate) const NOT_GRANTED_PREFIX: &str = "the app is not granted";
const MAX_DOWNLOAD_BYTES: u64 = 60 * 1024 * 1024;
const DEFAULT_CONCURRENCY: usize = 6;

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub refresh_margin: Duration,
    pub token_wait: Duration,
    /// After a wait for a scope's token times out, further requests for it fail without waiting for this long.
    pub token_cooldown: Duration,
    pub token_poll: Duration,
    /// How long the reloaded tab must stay on the Microsoft sign-in page before a token wait gives
    /// up early. A silent sign-in passes through that page too, e.g. WebView2 signing in with the
    /// Windows account under device-based Conditional Access.
    pub login_page_wait: Duration,
    /// How long refusals of the home session do not count after a reload: Teams web still loads
    /// then and renews the session in a hidden frame.
    pub renewal_wait: Duration,
    pub evaluate_timeout: Duration,
    pub max_throttle_retries: usize,
    pub max_retry_wait: Duration,
    pub default_retry_wait: Duration,
    pub unauthorized_reload_wait: Duration,
    /// After a forced token refresh did not cure a scope's 401, further 401s on it skip the tab
    /// reload for this long. The token is still refreshed each time, so a revoked one heals.
    pub unauthorized_cooldown: Duration,
    pub native_http: bool,
    /// Which Teams surfaces this session attaches to.
    pub apps: &'static [App],
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            refresh_margin: Duration::from_secs(120),
            token_wait: Duration::from_secs(60),
            token_cooldown: Duration::from_secs(180),
            token_poll: Duration::from_secs(3),
            login_page_wait: Duration::from_secs(15),
            renewal_wait: Duration::from_secs(30),
            evaluate_timeout: Duration::from_secs(60),
            max_throttle_retries: 3,
            max_retry_wait: Duration::from_secs(30),
            default_retry_wait: Duration::from_secs(2),
            unauthorized_reload_wait: Duration::from_secs(5),
            unauthorized_cooldown: Duration::from_secs(10 * 60),
            native_http: false,
            apps: &App::ALL,
        }
    }
}

impl SessionConfig {
    /// Work path: requests go out from Rust unless TEAMS_PAGE_FETCH is set.
    pub fn for_app() -> Self {
        SessionConfig {
            native_http: std::env::var_os("TEAMS_PAGE_FETCH").is_none(),
            apps: &App::ALL,
            ..SessionConfig::default()
        }
    }

    /// Personal Teams Free: page-fetch only, `teams.live.com` tab (ADR 0031).
    pub fn for_personal() -> Self {
        SessionConfig {
            native_http: false,
            apps: &App::PERSONAL,
            ..SessionConfig::default()
        }
    }
}

#[derive(Default)]
struct TokenSearch {
    refresh_error: Option<String>,
    pages: Vec<String>,
    ungranted: HashSet<App>,
}

#[derive(Clone)]
pub struct Session {
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) config: SessionConfig,
    tabs: Arc<HashMap<App, Mutex<Option<TabControl>>>>,
    /// Scope -> how many batches currently retry a 401 on it and need a forced token refresh.
    force_refresh: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    /// Scope -> end of the reload cooldown after a 401 that a forced refresh did not cure.
    unauthorized_until: Arc<std::sync::Mutex<HashMap<String, Instant>>>,
    /// Scope -> end of the cooldown after a token wait that found nothing.
    no_token_until: Arc<std::sync::Mutex<HashMap<String, Instant>>>,
    /// Scope -> lock held by the one caller that reloads and waits for its token.
    token_waits: Arc<std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    native: Option<Arc<NativeHttp>>,
    tenant: Option<Arc<str>>,
    /// Scope -> when this guest tenant last refused the refresh token, and its answer. Token
    /// lookups that were already waiting for the tab then take that answer instead of asking the
    /// page again: they queue on one tab, and each answer costs the page a refused token request.
    refusals: Arc<std::sync::Mutex<HashMap<String, (Instant, String)>>>,
    /// The home account's refused session: one quiet reload per refusal, then a mark until a
    /// refused scope renews. Shared with the account's guest-tenant sessions, which renew with
    /// the same account tokens and only read it.
    home_refusal: Arc<std::sync::Mutex<HomeRefusal>>,
}

impl Session {
    pub async fn connect(endpoint: &str) -> Result<Self> {
        Self::connect_with(endpoint, SessionConfig::default()).await
    }

    pub async fn connect_with(endpoint: &str, config: SessionConfig) -> Result<Self> {
        Self::with_transport(Arc::new(CdpTransport::new(endpoint)), config).await
    }

    pub async fn with_transport(
        transport: Arc<dyn Transport>,
        config: SessionConfig,
    ) -> Result<Self> {
        transport.check().await?;
        let tabs = Arc::new(
            config
                .apps
                .iter()
                .copied()
                .map(|app| (app, Mutex::new(None)))
                .collect(),
        );
        Ok(Session {
            native: native_http(&config),
            tenant: None,
            transport,
            config,
            // The personal path runs a narrower app set, so the queue follows the config.
            tabs,
            force_refresh: Arc::default(),
            unauthorized_until: Arc::default(),
            no_token_until: Arc::default(),
            token_waits: Arc::default(),
            refusals: Arc::default(),
            home_refusal: Arc::default(),
        })
    }

    fn page_connections() -> Arc<HashMap<App, Mutex<Option<TabControl>>>> {
        Arc::new(
            App::ALL
                .into_iter()
                .map(|app| (app, Mutex::new(None)))
                .collect(),
        )
    }

    /// Opens independent command connections to the same signed-in pages, on first use.
    /// Clones of the returned session share its queue and still serialize with each other.
    pub fn with_independent_page_queue(&self) -> Session {
        Session {
            tabs: Self::page_connections(),
            ..self.clone()
        }
    }

    /// The same browser session with tokens for `tenant_id`, e.g. a tenant the account is a guest in.
    /// Tokens are held apart from the home tenant's, so both can run side by side.
    pub fn in_tenant(&self, tenant_id: &str) -> Session {
        Session {
            native: native_http(&self.config),
            force_refresh: Arc::default(),
            unauthorized_until: Arc::default(),
            no_token_until: Arc::default(),
            token_waits: Arc::default(),
            refusals: Arc::default(),
            tenant: Some(tenant_id.to_ascii_lowercase().into()),
            ..self.clone()
        }
    }

    /// The tenant set with [`Session::in_tenant`]; `None` is the account's home tenant.
    pub fn tenant(&self) -> Option<&str> {
        self.tenant.as_deref()
    }

    pub async fn request(
        &self,
        method: Method,
        url: &str,
        scope: &Scope,
        body: Option<Value>,
    ) -> Result<ApiResponse> {
        let request = Request {
            method,
            body,
            ..Request::get(url)
        };
        self.send(request, scope).await
    }

    pub async fn send(&self, request: Request, scope: &Scope) -> Result<ApiResponse> {
        let url = request.url.clone();
        let response = self.batch(&[request], scope).await?.remove(0);
        if response.status >= 400 || response.status == 0 {
            return Err(Error::api(response.status, &url, response.body));
        }
        Ok(response)
    }

    /// Requests with credentials to a host outside [`crate::trusted_url::MICROSOFT_HOSTS`] answer status 0 and are never sent.
    pub async fn batch(&self, requests: &[Request], scope: &Scope) -> Result<Vec<ApiResponse>> {
        self.batch_with(requests, scope, None).await
    }

    /// [`Session::batch`] that writes each attempt, token fetch, new connection and wait to `trace`.
    pub async fn batch_traced(
        &self,
        requests: &[Request],
        scope: &Scope,
        trace: &RequestTrace,
    ) -> Result<Vec<ApiResponse>> {
        self.batch_with(requests, scope, Some(trace)).await
    }

    async fn batch_with(
        &self,
        requests: &[Request],
        scope: &Scope,
        trace: Option<&RequestTrace>,
    ) -> Result<Vec<ApiResponse>> {
        let mut results: Vec<Option<ApiResponse>> = vec![None; requests.len()];
        let mut pending: Vec<usize> = Vec::with_capacity(requests.len());
        for (index, request) in requests.iter().enumerate() {
            if request.anonymous || may_carry_credentials(&request.url) {
                pending.push(index);
            } else {
                results[index] = Some(refused_untrusted_host());
            }
        }
        // A batch dropped during the reload wait must not leave every later request refreshing its token.
        let mut forced = ForcedRefresh::new(&self.force_refresh, scope.to_string());
        let cancellation = trace.map(RequestTrace::cancellation);
        for attempt in 0..=self.config.max_throttle_retries {
            if pending.is_empty() {
                break;
            }
            let batch: Vec<&Request> = pending.iter().map(|&index| &requests[index]).collect();
            for request in &batch {
                crate::request_count::note(&request.url);
            }
            if let Some(trace) = trace {
                trace.begin(attempt + 1);
            }
            let outcome = trace::attempt(trace, self.run_with_fresh_token(&batch, scope)).await;
            let (answers, path) = match outcome {
                Ok(done) => done,
                Err(error) => {
                    if let Some(trace) = trace {
                        trace.failed();
                    }
                    if let Some(cancellation) = cancellation {
                        cancellation.done();
                    }
                    return Err(error);
                }
            };
            if let Some(trace) = trace {
                let statuses: Vec<u16> = answers.iter().map(|answer| answer.status).collect();
                trace.finish(&statuses, path == Path::Page);
                trace.set_phase(Phase::RetryWait);
            }
            let unauthorized = answers.iter().any(|answer| answer.status == 401);
            let unauthorized_first_try = attempt == 0 && unauthorized;
            if attempt == 1 && forced.armed() {
                self.note_forced_outcome(scope, unauthorized);
            }
            if unauthorized_first_try {
                // A CAE-revoked token stays unexpired in the app cache, so only a refresh-token grant replaces it.
                forced.arm();
                if self.unauthorized_cooling_down(scope) {
                    if let Some(trace) = trace {
                        trace.record("401: forced token, reload skipped (cooldown)".to_owned());
                    }
                } else {
                    if let Some(trace) = trace {
                        trace.record(format!(
                            "401: reload + {} s",
                            seconds(self.config.unauthorized_reload_wait)
                        ));
                    }
                    self.reload_all().await;
                    sleep(self.config.unauthorized_reload_wait).await;
                    self.drop_all().await;
                }
            }
            let mut retry = Vec::new();
            let mut throttled_any = false;
            for (&index, answer) in pending.iter().zip(answers) {
                throttled_any |= answer.status == 429;
                let throttled = answer.status == 429 || (attempt == 0 && answer.status == 401);
                results[index] = Some(answer);
                if throttled {
                    retry.push(index);
                }
            }
            if !unauthorized_first_try {
                forced.release();
            }
            if retry.is_empty() || attempt == self.config.max_throttle_retries {
                break;
            }
            let wait = retry
                .iter()
                .filter_map(|&index| results[index].as_ref())
                .map(|answer| {
                    retry_wait(
                        answer.retry_after.as_deref(),
                        self.config.default_retry_wait,
                    )
                })
                .max()
                .unwrap_or_default()
                .min(self.config.max_retry_wait);
            if let Some(trace) = trace {
                let why = if throttled_any {
                    "429: wait"
                } else {
                    "retry wait"
                };
                trace.record(format!("{why} {} s", seconds(wait)));
            }
            sleep(wait).await;
            pending = retry;
        }
        if let Some(cancellation) = cancellation {
            cancellation.done();
        }
        Ok(results.into_iter().flatten().collect())
    }

    /// An access token for `scope` from `app`'s tab. With native requests on, it is held in Rust
    /// until shortly before it expires, and callers that miss together share one lookup.
    pub async fn access_token(
        &self,
        app: App,
        scope: &Scope,
        force_refresh: bool,
    ) -> Result<String> {
        if let Some(native) = &self.native {
            return native.token_in(self, app, scope, force_refresh).await;
        }
        match self
            .run_with_token(
                app,
                scope,
                crate::native::TOKEN_BODY,
                &json!({}),
                force_refresh,
            )
            .await?
        {
            Value::String(token) => Ok(token),
            _ => Err(Error::Cdp("token lookup gave no text".into())),
        }
    }

    /// Whether a batch on `scope` is retrying a 401 and needs a refresh-token grant.
    fn forced(&self, scope: &Scope) -> bool {
        self.force_refresh
            .lock()
            .unwrap()
            .get(&scope.to_string())
            .is_some_and(|count| *count > 0)
    }

    fn unauthorized_cooling_down(&self, scope: &Scope) -> bool {
        self.unauthorized_until
            .lock()
            .unwrap()
            .get(&scope.to_string())
            .is_some_and(|until| Instant::now() < *until)
    }

    /// After a retry on a forced token: a 401 again means the token was not the cause, so the
    /// reload cooldown starts, or starts again once an earlier one ran out.
    fn note_forced_outcome(&self, scope: &Scope, still_unauthorized: bool) {
        let mut until = self.unauthorized_until.lock().unwrap();
        if still_unauthorized {
            let now = Instant::now();
            let end = until.entry(scope.to_string()).or_insert(now);
            if *end <= now {
                *end = now + self.config.unauthorized_cooldown;
            }
        } else {
            until.remove(&scope.to_string());
        }
    }

    /// Keeps the app tab where it is until the guard drops, e.g. for the length of a call.
    pub fn hold_tab(&self, app: App) -> TabHold {
        self.transport.hold(app, true);
        TabHold {
            transport: self.transport.clone(),
            app,
        }
    }

    pub async fn close(&self) {
        self.drop_all().await;
    }

    async fn run_with_fresh_token(
        &self,
        requests: &[&Request],
        scope: &Scope,
    ) -> Result<(Vec<ApiResponse>, Path)> {
        let results = self.find_token_and_run(requests, scope).await?;
        self.forget_refusal(scope);
        self.no_token_until
            .lock()
            .unwrap()
            .remove(&scope.to_string());
        Ok(results)
    }

    /// Lets the next request for every scope wait for a token again, e.g. right after sign-in.
    pub fn end_token_cooldowns(&self) {
        self.no_token_until.lock().unwrap().clear();
    }

    async fn find_token_and_run(
        &self,
        requests: &[&Request],
        scope: &Scope,
    ) -> Result<(Vec<ApiResponse>, Path)> {
        let asked = Instant::now();
        if let Some(native) = &self.native
            && let Some(results) = native
                .run(self, requests, scope, self.forced(scope), asked)
                .await
        {
            return Ok((results, Path::Native));
        }
        if let Some(trace) = trace::current() {
            trace.set_phase(Phase::Page);
        }
        let mut search = TokenSearch::default();
        if let Some(results) = self
            .run_in_any_tab(requests, scope, &mut search, asked)
            .await?
        {
            return Ok((results, Path::Page));
        }
        if search.ungranted.len() == self.config.apps.len() {
            return Err(Error::LoginRequired(format!(
                "the Teams web app is not granted {scope}"
            )));
        }
        // A consumer account refusal is permanent. Reloading the tab would spin the sign-in page.
        if let Some(reason) = &search.refresh_error
            && crate::is_consumer_token_refused(reason)
        {
            return Err(Error::NoFreshToken {
                scope: scope.to_string(),
                detail: format!(" (token refresh failed in {reason})"),
            });
        }
        // A guest tenant's refusal does not heal by waiting, and a reload would reload the home org's tabs.
        let refused_guest = self.refused_in_tenant(&search);
        // A refused home session gets one reload per refusal, for all scopes (Teams web may
        // renew it on a fresh load); after that only a sign-in helps, and reloading again would
        // loop. Missing consent refuses one scope only, and no reload can grant it.
        let home_refused = self.tenant.is_none()
            && search
                .refresh_error
                .as_deref()
                .is_some_and(crate::error::needs_sign_in);
        let lacks_consent = search
            .refresh_error
            .as_deref()
            .is_some_and(crate::error::lacks_consent);
        let refusal_turn = home_refused.then(|| {
            let now = Instant::now();
            let wait = self.recovery_wait();
            self.home_refusal
                .lock()
                .unwrap()
                .refused(&scope.to_string(), now, wait)
        });
        if refusal_turn == Some(Turn::Wait) {
            self.await_refusal_recovery().await;
            if let Some(results) = self
                .run_in_any_tab(requests, scope, &mut search, asked)
                .await?
            {
                return Ok((results, Path::Page));
            }
        }
        if !refused_guest && !lacks_consent && matches!(refusal_turn, None | Some(Turn::Reload)) {
            // One caller per scope reloads and waits; the rest queue here, then see its result or the cooldown.
            let turn = self
                .token_waits
                .lock()
                .unwrap()
                .entry(scope.to_string())
                .or_default()
                .clone();
            let _turn = match turn.try_lock() {
                Ok(turn) => turn,
                Err(_) => {
                    if let Some(trace) = trace::current() {
                        trace.set_phase(Phase::TokenQueue);
                    }
                    let turn = turn.lock().await;
                    if let Some(trace) = trace::current() {
                        trace.set_phase(Phase::Page);
                    }
                    // The caller ahead of us may have found the token.
                    if let Some(results) = self
                        .run_in_any_tab(requests, scope, &mut search, asked)
                        .await?
                    {
                        return Ok((results, Path::Page));
                    }
                    turn
                }
            };
            let cooling_down = self
                .no_token_until
                .lock()
                .unwrap()
                .get(&scope.to_string())
                .is_some_and(|until| Instant::now() < *until);
            // A refusal's one reload does not wait out the cooldown of an earlier plain miss (e.g.
            // a lookup before the page was ready after a wake): marking the account without the
            // reload would skip the recovery.
            let refusal_reload = refusal_turn == Some(Turn::Reload);
            if !cooling_down || refusal_reload {
                if let Some(trace) = trace::current() {
                    trace.set_phase(Phase::TokenReload);
                }
                if refusal_reload {
                    self.home_refusal
                        .lock()
                        .unwrap()
                        .reload_started(Instant::now());
                }
                self.reload_all().await;
                let deadline = Instant::now() + self.config.token_wait;
                let renewed_by = Instant::now() + self.config.renewal_wait;
                let mut refusals = 0;
                let mut on_login_page_since: Option<Instant> = None;
                while Instant::now() < deadline {
                    sleep(self.config.token_poll).await;
                    self.drop_all().await;
                    let mut round = TokenSearch::default();
                    let found = self
                        .run_in_any_tab(requests, scope, &mut round, asked)
                        .await?;
                    if let Some(results) = found {
                        return Ok((results, Path::Page));
                    }
                    if let Some(reason) = &round.refresh_error {
                        keep_refresh_error(&mut search.refresh_error, reason);
                    }
                    // Each app keeps its latest line, as when a single search runs on.
                    for line in round.pages {
                        let app = line.split_once(':').map_or(line.as_str(), |(app, _)| app);
                        let prefix = format!("{app}:");
                        search.pages.retain(|seen| !seen.starts_with(&prefix));
                        search.pages.push(line);
                    }
                    // The reloaded page already tried its silent renewal: waiting out the rest of
                    // token_wait cannot help once it refuses twice in a row, a clear answer, or
                    // stays on the sign-in page for login_page_wait. A reload can pass through
                    // the sign-in page and come back signed in by itself, so that is timed. A guest
                    // tenant's one refusal is final.
                    let refused = round.refresh_error.as_deref().is_some_and(|reason| {
                        // Missing consent does not heal while the page loads.
                        crate::error::is_refusal(reason)
                            && (!crate::error::needs_sign_in(reason)
                                || Instant::now() >= renewed_by)
                    });
                    refusals = if refused { refusals + 1 } else { 0 };
                    let login_pending = self
                        .transport
                        .diagnose()
                        .await
                        .is_ok_and(|diagnosis| diagnosis.login_pending);
                    on_login_page_since = if login_pending {
                        Some(on_login_page_since.unwrap_or_else(Instant::now))
                    } else {
                        None
                    };
                    let stuck_on_login_page = on_login_page_since
                        .is_some_and(|since| since.elapsed() >= self.config.login_page_wait);
                    if refusals >= 2 || stuck_on_login_page || self.refused_in_tenant(&search) {
                        break;
                    }
                }
                self.no_token_until.lock().unwrap().insert(
                    scope.to_string(),
                    Instant::now() + self.config.token_cooldown,
                );
                if refusal_reload {
                    self.refusal_recovery_failed();
                }
            }
        }
        let diagnosis = self.transport.diagnose().await?;
        if diagnosis.login_pending {
            return Err(Error::LoginRequired("sign in in the browser window".into()));
        }
        if !diagnosis.app_tab_open {
            return Err(Error::NoAppTab);
        }
        let mut detail = search
            .refresh_error
            .map(|reason| format!(" (token refresh failed in {reason})"))
            .unwrap_or_default();
        if !search.pages.is_empty() {
            detail.push_str(&format!(" [{}]", search.pages.join("; ")));
        }
        Err(Error::NoFreshToken {
            scope: scope.to_string(),
            detail,
        })
    }

    async fn run_in_any_tab(
        &self,
        requests: &[&Request],
        scope: &Scope,
        search: &mut TokenSearch,
        asked: Instant,
    ) -> Result<Option<Vec<ApiResponse>>> {
        let payload = self.payload(requests, scope);
        let expression = format!("({})({payload})", FETCH_SCRIPT.as_str());
        let has_write = requests.iter().any(|request| request.method != Method::Get);
        for app in self.config.apps.iter().copied() {
            let outcome = match self
                .evaluate_token_lookup(app, &expression, scope, asked)
                .await
            {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(error) => {
                    self.drop_connection(app).await;
                    if has_write {
                        return Err(Error::WriteInterrupted(error.to_string()));
                    }
                    continue;
                }
            };
            let remembered = is_remembered_refusal(&outcome);
            let outcome: Outcome = serde_json::from_value(outcome)
                .map_err(|error| Error::Cdp(format!("unexpected page answer: {error}")))?;
            if let Some(results) = outcome.results {
                self.forget_refusal(scope);
                return Ok(Some(results.into_iter().map(WireResult::into).collect()));
            }
            if let Some(page) = &outcome.page {
                let line = format!("{app}: {page}");
                search
                    .pages
                    .retain(|seen| !seen.starts_with(&format!("{app}:")));
                search.pages.push(line);
            }
            if let Some(reason) = outcome.refresh_error {
                if reason.starts_with(NOT_GRANTED_PREFIX) {
                    search.ungranted.insert(app);
                }
                if !remembered {
                    self.note_refusal(scope, &reason);
                }
                keep_refresh_error(&mut search.refresh_error, &format!("{app}: {reason}"));
            }
        }
        Ok(None)
    }

    fn payload(&self, requests: &[&Request], scope: &Scope) -> String {
        let wire: Vec<WireRequest> = requests.iter().map(|&request| request.into()).collect();
        json!({
            "requests": wire,
            "resource": scope.resource,
            "scope": scope.name,
            "nestedApp": scope.nested_app_json(),
            "marginMs": self.config.refresh_margin.as_millis() as u64,
            "concurrency": DEFAULT_CONCURRENCY,
            "maxBytes": MAX_DOWNLOAD_BYTES,
            "forceRefresh": self.forced(scope),
            "tenant": self.tenant(),
            "homeAccount": crate::guest_sign_in::home_account(),
        })
        .to_string()
    }

    /// Runs one CDP method in the app tab, opening the tab when needed.
    pub(crate) async fn cdp_in(
        &self,
        app: App,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        let mut slot = self.tabs[&app].lock().await;
        if slot.is_none() {
            let Some((control, _)) = self.transport.open(app, false).await? else {
                return Ok(None);
            };
            *slot = Some(control);
        }
        let control = slot.as_ref().expect("connection set above");
        let outcome = control.call(method, params).await;
        if outcome.is_err() {
            *slot = None;
        }
        outcome.map(Some)
    }

    /// Whether [`Session::persist_msal_key`] can run on this transport.
    pub fn can_persist_msal_key(&self) -> bool {
        self.transport.supports_cookie_storage()
    }

    /// Gives MSAL's session-cookie cache key an expiry so the next start can still read the token
    /// cache. Works over CDP for WebView2 and a managed Chrome session, and over BiDi for Firefox
    /// through the `storage` module.
    pub async fn persist_msal_key(&self) -> Result<bool> {
        if !self.can_persist_msal_key() {
            return Ok(false);
        }
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let Some(cookies) = self
            .cdp_in(App::Teams, "Storage.getCookies", json!({}))
            .await?
        else {
            return Ok(false);
        };
        let Some(params) = crate::msal_key::persisted_key_cookies(&cookies, now_secs) else {
            return Ok(false);
        };
        let Some(_) = self
            .cdp_in(App::Teams, "Storage.setCookies", params)
            .await?
        else {
            return Ok(false);
        };
        Ok(true)
    }

    pub(crate) async fn evaluate_in(&self, app: App, expression: &str) -> Result<Option<Value>> {
        self.evaluate_in_allowing(app, expression, Duration::ZERO)
            .await
    }

    pub(crate) async fn evaluate_in_allowing(
        &self,
        app: App,
        expression: &str,
        extra: Duration,
    ) -> Result<Option<Value>> {
        let mut slot = self.tabs[&app].lock().await;
        self.evaluate_locked(&mut slot, app, expression, extra)
            .await
    }

    /// [`Session::evaluate_in`] for a token lookup that started at `asked`: when this guest tenant
    /// refused the scope's refresh token since, the answer is that refusal, as the page gives it.
    pub(crate) async fn evaluate_token_lookup(
        &self,
        app: App,
        expression: &str,
        scope: &Scope,
        asked: Instant,
    ) -> Result<Option<Value>> {
        let mut slot = self.tabs[&app].lock().await;
        if let Some(reason) = self.refusal_since(scope, asked) {
            return Ok(Some(
                json!({"noToken": true, "refreshError": reason, REMEMBERED_REFUSAL: true}),
            ));
        }
        self.evaluate_locked(&mut slot, app, expression, Duration::ZERO)
            .await
    }

    async fn evaluate_locked(
        &self,
        slot: &mut Option<TabControl>,
        app: App,
        expression: &str,
        extra: Duration,
    ) -> Result<Option<Value>> {
        if slot.is_none() {
            let Some((control, _)) = self.transport.open(app, false).await? else {
                return Ok(None);
            };
            *slot = Some(control);
        }
        let control = slot.as_ref().expect("connection set above");
        let outcome = control
            .evaluate_within(expression, self.config.evaluate_timeout + extra)
            .await;
        if outcome.is_err() {
            *slot = None;
        }
        outcome.map(Some)
    }

    /// A guest tenant refused the refresh token: that does not heal by waiting or reloading.
    fn refused_in_tenant(&self, search: &TokenSearch) -> bool {
        self.tenant().is_some()
            && search
                .refresh_error
                .as_deref()
                .is_some_and(crate::error::is_refusal)
    }

    pub(crate) fn note_refusal(&self, scope: &Scope, reason: &str) {
        if self.tenant.is_some() && crate::error::is_refusal(reason) {
            self.refusals
                .lock()
                .unwrap()
                .insert(scope.to_string(), (Instant::now(), reason.to_owned()));
        }
    }

    /// `scope` found a token: earlier refusals of it no longer count. A home scope refused
    /// before that renews ends the account's refusal.
    pub(crate) fn forget_refusal(&self, scope: &Scope) {
        if self.tenant.is_some() {
            self.refusals.lock().unwrap().remove(&scope.to_string());
        } else {
            self.home_refusal
                .lock()
                .unwrap()
                .token_found(&scope.to_string());
        }
    }

    /// How long one quiet reload may look for a renewed token before it counts as failed.
    fn recovery_wait(&self) -> Duration {
        self.config.token_wait + self.config.token_poll * 2
    }

    /// The quiet recovery after Microsoft refused the home account's session (asking for
    /// `scope`): reloads the app tabs, so Teams web can renew it on a fresh load (as it does after
    /// a long sleep). `true` when this caller reloaded: it then looks for a token and calls
    /// [`Session::refusal_recovery_failed`] if none comes. `false` without reloading for a guest
    /// tenant's session (its refusal has its own sign-in), or when another caller reloads (this
    /// waits for it) or a reload already failed: one reload per refusal, for all scopes.
    pub async fn reload_for_refusal(&self, scope: &Scope) -> bool {
        if self.tenant.is_some() {
            return false;
        }
        let turn = self.home_refusal.lock().unwrap().refused(
            &scope.to_string(),
            Instant::now(),
            self.recovery_wait(),
        );
        match turn {
            Turn::Reload => {
                self.home_refusal
                    .lock()
                    .unwrap()
                    .reload_started(Instant::now());
                self.drop_all().await;
                self.reload_all().await;
                true
            }
            Turn::Wait => {
                self.await_refusal_recovery().await;
                false
            }
            Turn::SignIn => false,
        }
    }

    /// The quiet reload brought no token back: the account needs a sign-in.
    pub fn refusal_recovery_failed(&self) {
        self.home_refusal.lock().unwrap().reload_failed();
    }

    /// Waits while another caller's quiet reload runs.
    async fn await_refusal_recovery(&self) {
        while self
            .home_refusal
            .lock()
            .unwrap()
            .reloading(Instant::now(), self.recovery_wait())
        {
            sleep(self.config.token_poll).await;
        }
    }

    /// Whether Microsoft refused the account's home session and the quiet reload did not bring
    /// it back: the user has to sign in again. Guest-tenant sessions of the account see the same
    /// answer, as they renew with the same account tokens.
    pub fn needs_sign_in(&self) -> bool {
        self.home_refusal
            .lock()
            .unwrap()
            .needs_sign_in(Instant::now(), self.recovery_wait())
    }

    /// The refusal of `scope` noted at or after `asked`. Keyed by the whole scope: another scope
    /// of the same resource may still be granted. A lookup that starts later asks the page
    /// again, so a sign-in that finished in the meantime is seen at once.
    fn refusal_since(&self, scope: &Scope, asked: Instant) -> Option<String> {
        self.refusals
            .lock()
            .unwrap()
            .get(&scope.to_string())
            .filter(|(noted, _)| *noted >= asked)
            .map(|(_, reason)| reason.clone())
    }

    async fn drop_connection(&self, app: App) {
        *self.tabs[&app].lock().await = None;
    }

    async fn drop_all(&self) {
        for app in self.config.apps.iter().copied() {
            self.drop_connection(app).await;
        }
    }

    async fn reload_all(&self) {
        for app in self.config.apps.iter().copied() {
            let _ = self.transport.wake(app).await;
        }
    }
}

/// Which way an attempt went out: from Rust or through the app page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    Native,
    Page,
}

/// One batch's share of its scope's forced token refresh for its 401 retry; given back on
/// every exit, drop included. A count, so one batch ending does not lift another batch's refresh.
struct ForcedRefresh<'a> {
    counts: &'a std::sync::Mutex<HashMap<String, usize>>,
    scope: String,
    armed: bool,
}

impl<'a> ForcedRefresh<'a> {
    fn new(counts: &'a std::sync::Mutex<HashMap<String, usize>>, scope: String) -> Self {
        ForcedRefresh {
            counts,
            scope,
            armed: false,
        }
    }

    fn armed(&self) -> bool {
        self.armed
    }

    fn arm(&mut self) {
        if !self.armed {
            *self
                .counts
                .lock()
                .unwrap()
                .entry(self.scope.clone())
                .or_default() += 1;
            self.armed = true;
        }
    }

    fn release(&mut self) {
        if self.armed {
            let mut counts = self.counts.lock().unwrap();
            if let Some(count) = counts.get_mut(&self.scope) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    counts.remove(&self.scope);
                }
            }
            self.armed = false;
        }
    }
}

impl Drop for ForcedRefresh<'_> {
    fn drop(&mut self) {
        self.release();
    }
}

pub struct TabHold {
    transport: Arc<dyn Transport>,
    app: App,
}

impl Drop for TabHold {
    fn drop(&mut self) {
        self.transport.hold(self.app, false);
    }
}

fn refused_untrusted_host() -> ApiResponse {
    ApiResponse {
        status: 0,
        body: Value::String("refused: credentials only go to Microsoft hosts over https".into()),
        retry_after: None,
    }
}

fn native_http(config: &SessionConfig) -> Option<Arc<NativeHttp>> {
    config
        .native_http
        .then(|| NativeHttp::new(config.evaluate_timeout, MAX_DOWNLOAD_BYTES))
        .flatten()
        .map(Arc::new)
}

/// Marks an answer [`Session::evaluate_token_lookup`] gave from a noted refusal: it does not
/// count as a new refusal, so the note does not outlive the lookups that were waiting for it.
const REMEMBERED_REFUSAL: &str = "rememberedRefusal";

pub(crate) fn is_remembered_refusal(answer: &Value) -> bool {
    answer.get(REMEMBERED_REFUSAL).is_some()
}

/// The first error, unless a later one is a refusal: that decides what the app does next.
fn keep_refresh_error(kept: &mut Option<String>, line: &str) {
    if kept.is_none() || crate::error::is_refusal(line) {
        *kept = Some(line.to_owned());
    }
}

pub(crate) fn retry_wait(header: Option<&str>, default: Duration) -> Duration {
    header
        .and_then(|value| value.trim().parse::<f64>().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use super::*;
    use crate::test_tab::{ScriptedTab, page_result};
    use crate::transport::{BoxFuture, Diagnosis, OpenedTab};

    #[derive(Default)]
    struct HoldRecorder {
        holds: StdMutex<Vec<(App, bool)>>,
    }

    impl Transport for HoldRecorder {
        fn check(&self) -> BoxFuture<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn open(&self, _app: App, _with_events: bool) -> BoxFuture<'_, Result<Option<OpenedTab>>> {
            Box::pin(async { Ok(None) })
        }

        fn wake(&self, _app: App) -> BoxFuture<'_, Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn diagnose(&self) -> BoxFuture<'_, Result<Diagnosis>> {
            Box::pin(async { Ok(Diagnosis::default()) })
        }

        fn hold(&self, app: App, held: bool) {
            self.holds.lock().unwrap().push((app, held));
        }
    }

    #[tokio::test]
    async fn credentials_never_leave_for_a_foreign_host() {
        let session =
            Session::with_transport(Arc::new(HoldRecorder::default()), SessionConfig::default())
                .await
                .unwrap();
        let answers = session
            .batch(
                &[Request::binary_get(
                    "https://evil.com\\.asyncgw.teams.microsoft.com/x",
                )],
                &Scope::graph("x"),
            )
            .await
            .unwrap();
        assert_eq!(answers[0].status, 0);
    }

    #[tokio::test]
    async fn tab_hold_releases_the_tab_when_dropped() {
        let recorder = Arc::new(HoldRecorder::default());
        let session = Session::with_transport(recorder.clone(), SessionConfig::default())
            .await
            .unwrap();
        let hold = session.hold_tab(App::Teams);
        assert_eq!(*recorder.holds.lock().unwrap(), vec![(App::Teams, true)]);
        drop(hold);
        assert_eq!(
            *recorder.holds.lock().unwrap(),
            vec![(App::Teams, true), (App::Teams, false)]
        );
    }

    #[tokio::test]
    async fn a_tenant_session_asks_the_page_for_that_tenant_only() {
        let home =
            Session::with_transport(Arc::new(HoldRecorder::default()), SessionConfig::default())
                .await
                .unwrap();
        let guest = home.in_tenant("AAAA-Guest");
        let request = Request::get("https://graph.microsoft.com/v1.0/me");
        let tenant_of = |session: &Session| {
            let payload: Value =
                serde_json::from_str(&session.payload(&[&request], &Scope::graph("User.Read")))
                    .unwrap();
            payload["tenant"].clone()
        };
        assert_eq!(tenant_of(&home), Value::Null);
        assert_eq!(tenant_of(&guest), json!("aaaa-guest"));
        assert_eq!(home.tenant(), None);
    }

    #[tokio::test]
    async fn a_home_refusal_reloads_once_until_its_scope_finds_a_token_again() {
        let home =
            Session::with_transport(ScriptedTab::answering(vec![]), SessionConfig::default())
                .await
                .unwrap();
        let guest = home.in_tenant("aaaa-01");
        let scope = Scope::new(crate::IC3, "Teams.AccessAsUser.All");
        let other = Scope::graph("User.Read");
        assert!(!home.needs_sign_in());
        // The guest session's refusal has its own sign-in: it never reloads the home tabs.
        assert!(!guest.reload_for_refusal(&scope).await);
        assert!(home.reload_for_refusal(&scope).await);
        // Not marked while the reload may still help.
        assert!(!home.needs_sign_in());
        home.refusal_recovery_failed();
        // No second reload for the same refusal, from any scope: only a sign-in helps now.
        assert!(!home.reload_for_refusal(&scope).await);
        assert!(!home.reload_for_refusal(&other).await);
        assert!(home.needs_sign_in());
        assert!(guest.needs_sign_in());
        // A refused scope renews (the user signed in): the whole account is fine again.
        home.forget_refusal(&scope);
        assert!(!home.needs_sign_in());
        assert!(!guest.needs_sign_in());
        // A new refusal soon after asks for the sign-in without reloading again.
        assert!(!home.reload_for_refusal(&other).await);
        assert!(home.needs_sign_in());
    }

    #[tokio::test]
    async fn lookups_waiting_for_the_tab_take_a_guest_refusal_and_later_ones_ask_again() {
        let tab = ScriptedTab::answering(vec![json!({"noToken": true, "refreshError": "x"})]);
        let home = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let guest = home.in_tenant("aaaa-01");
        let scope = Scope::graph("User.Read");
        let waiting = Instant::now();
        guest.note_refusal(&scope, "invalid_grant: AADSTS70043");
        let answer = guest
            .evaluate_token_lookup(App::Teams, "1", &scope, waiting)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answer["refreshError"], json!("invalid_grant: AADSTS70043"));
        assert!(is_remembered_refusal(&answer));
        assert!(tab.expressions().is_empty());
        let later = Instant::now() + Duration::from_millis(1);
        let answer = guest
            .evaluate_token_lookup(App::Teams, "2", &scope, later)
            .await
            .unwrap()
            .unwrap();
        assert!(!is_remembered_refusal(&answer));
        assert_eq!(tab.expressions(), ["2"]);
        // Another scope of the same resource asks the page itself.
        let other = Scope::graph("Chat.ReadWrite");
        tab.push(json!({"noToken": true, "refreshError": "x"}));
        let answer = guest
            .evaluate_token_lookup(App::Teams, "3", &other, waiting)
            .await
            .unwrap()
            .unwrap();
        assert!(!is_remembered_refusal(&answer));
        assert_eq!(tab.expressions(), ["2", "3"]);
        // The home tenant notes no refusals: its sign-in window can heal them.
        home.note_refusal(&scope, "invalid_grant");
        assert_eq!(home.refusal_since(&scope, waiting), None);
    }

    fn forced_in(expression: &str) -> bool {
        expression.contains("\"forceRefresh\":true")
    }

    fn token_expiring_in(seconds: u64) -> String {
        use base64::Engine as _;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let claims = format!("{{\"exp\":{}}}", now + seconds);
        format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims)
        )
    }

    async fn native_session(tab: Arc<ScriptedTab>) -> Session {
        let config = SessionConfig {
            native_http: true,
            ..SessionConfig::default()
        };
        Session::with_transport(tab, config).await.unwrap()
    }

    fn ic3() -> Scope {
        Scope::new(crate::scope::IC3, "Teams.AccessAsUser.All")
    }

    /// Lets the spawned callers run until each waits on the tab or on the lookup ahead.
    async fn settle() {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn token_lookups_for_one_scope_are_shared_and_held() {
        let tab = ScriptedTab::answering(Vec::new());
        let session = native_session(tab.clone()).await;
        let callers: Vec<_> = (0..3)
            .map(|_| {
                let session = session.clone();
                tokio::spawn(async move { session.access_token(App::Teams, &ic3(), false).await })
            })
            .collect();
        settle().await;
        assert_eq!(
            tab.expressions().len(),
            1,
            "the others wait for the first lookup"
        );
        let token = token_expiring_in(3600);
        tab.push(json!(token));
        for caller in callers {
            assert_eq!(caller.await.unwrap().unwrap(), token);
        }
        assert_eq!(
            session
                .access_token(App::Teams, &ic3(), false)
                .await
                .unwrap(),
            token
        );
        assert_eq!(tab.expressions().len(), 1, "one lookup for four callers");
        tab.push(json!(token_expiring_in(3000)));
        let refreshed = session
            .access_token(App::Teams, &ic3(), true)
            .await
            .unwrap();
        assert_ne!(
            refreshed, token,
            "a forced call does not take the held token"
        );
        assert_eq!(tab.expressions().len(), 2);
        assert!(forced_in(&tab.expressions()[1]));
    }

    #[tokio::test]
    async fn callers_queued_behind_a_failed_lookup_share_its_failure() {
        let tab = ScriptedTab::answering(Vec::new());
        let session = native_session(tab.clone()).await;
        let callers: Vec<_> = (0..3)
            .map(|_| {
                let session = session.clone();
                tokio::spawn(async move { session.access_token(App::Teams, &ic3(), false).await })
            })
            .collect();
        settle().await;
        tab.push(json!({"noToken": true, "refreshError": "timeout"}));
        for caller in callers {
            assert!(matches!(
                caller.await.unwrap(),
                Err(Error::NoFreshToken { .. })
            ));
        }
        assert_eq!(
            tab.expressions().len(),
            1,
            "the failure is not looked up again in turn"
        );
        let token = token_expiring_in(3600);
        tab.push(json!(token));
        assert_eq!(
            session
                .access_token(App::Teams, &ic3(), false)
                .await
                .unwrap(),
            token,
            "a later caller tries again"
        );
        assert_eq!(tab.expressions().len(), 2);
    }

    #[test]
    fn one_batch_ending_keeps_the_forced_refresh_another_batch_still_needs() {
        let counts = std::sync::Mutex::new(HashMap::new());
        let mut first = ForcedRefresh::new(&counts, "a".into());
        let mut second = ForcedRefresh::new(&counts, "a".into());
        first.arm();
        first.arm();
        second.arm();
        first.release();
        assert_eq!(counts.lock().unwrap().get("a"), Some(&1));
        drop(first);
        drop(second);
        assert!(counts.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_401_forces_a_refresh_for_its_own_scope_only() {
        let session =
            Session::with_transport(Arc::new(HoldRecorder::default()), SessionConfig::default())
                .await
                .unwrap();
        let failing = Scope::graph("User.Read");
        let mut forced = ForcedRefresh::new(&session.force_refresh, failing.to_string());
        forced.arm();
        assert!(session.forced(&failing));
        assert!(!session.forced(&ic3()));
        drop(forced);
        assert!(!session.forced(&failing));
    }

    fn unauthorized_twice_then_ok() -> Arc<ScriptedTab> {
        ScriptedTab::answering(vec![
            page_result(401, None),
            page_result(401, None),
            page_result(401, None),
            page_result(200, None),
        ])
    }

    async fn traced_lines(session: &Session, scope: &Scope) -> (u16, Vec<String>) {
        let (trace, lines) = crate::trace::collecting("GET me");
        let request = [Request::get("https://graph.microsoft.com/v1.0/me")];
        let answers = session.batch_traced(&request, scope, &trace).await.unwrap();
        let lines = lines.lock().unwrap().clone();
        (answers[0].status, lines)
    }

    fn reloaded(lines: &[String]) -> bool {
        lines.iter().any(|line| line.ends_with("401: reload + 5 s"))
    }

    #[tokio::test(start_paused = true)]
    async fn a_401_a_fresh_token_does_not_cure_skips_the_reload_but_still_refreshes() {
        let tab = unauthorized_twice_then_ok();
        let session = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let scope = Scope::graph("User.Read");
        let (status, lines) = traced_lines(&session, &scope).await;
        assert_eq!(status, 401);
        assert!(reloaded(&lines));
        assert!(session.unauthorized_cooling_down(&scope));
        assert!(!session.unauthorized_cooling_down(&Scope::graph("Chat.Read")));

        let (status, lines) = traced_lines(&session, &scope).await;
        assert_eq!(status, 200);
        assert!(
            lines
                .iter()
                .any(|line| line.ends_with("reload skipped (cooldown)"))
        );
        assert!(!reloaded(&lines));
        let expressions = tab.expressions();
        assert!(forced_in(&expressions[1]));
        assert!(
            forced_in(&expressions[3]),
            "a revoked token still gets replaced"
        );
        assert!(
            !session.unauthorized_cooling_down(&scope),
            "a cured 401 ends it"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_cooldown_starts_again_when_a_401_outlasts_it() {
        let tab = ScriptedTab::answering(vec![page_result(401, None), page_result(401, None)]);
        let session = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let scope = Scope::graph("User.Read");
        let (_, lines) = traced_lines(&session, &scope).await;
        assert!(reloaded(&lines));
        tokio::time::advance(SessionConfig::default().unauthorized_cooldown).await;
        assert!(!session.unauthorized_cooling_down(&scope), "ran out");

        tab.push(page_result(401, None));
        tab.push(page_result(401, None));
        let (_, lines) = traced_lines(&session, &scope).await;
        assert!(reloaded(&lines), "the first 401 after it reloads once");
        assert!(
            session.unauthorized_cooling_down(&scope),
            "and starts a new one"
        );

        tab.push(page_result(401, None));
        tab.push(page_result(401, None));
        let (_, lines) = traced_lines(&session, &scope).await;
        assert!(!reloaded(&lines));
    }

    #[tokio::test(start_paused = true)]
    async fn an_abandoned_unauthorized_retry_does_not_force_later_refreshes() {
        let tab = ScriptedTab::answering(vec![page_result(401, None)]);
        let config = SessionConfig {
            unauthorized_reload_wait: Duration::from_secs(30),
            ..SessionConfig::default()
        };
        let session = Session::with_transport(tab.clone(), config).await.unwrap();
        let request = Request::get("https://graph.microsoft.com/v1.0/me");
        let scope = Scope::graph("User.Read");
        let abandoned = tokio::time::timeout(
            Duration::from_millis(100),
            session.batch(std::slice::from_ref(&request), &scope),
        )
        .await;
        assert!(abandoned.is_err(), "the 401 path waits for the reload");
        tab.push(page_result(200, None));
        session
            .batch(std::slice::from_ref(&request), &scope)
            .await
            .unwrap();
        let expressions = tab.expressions();
        assert_eq!(expressions.len(), 2);
        assert!(!forced_in(&expressions[1]), "the next request still forces");
    }

    #[tokio::test(start_paused = true)]
    async fn a_traced_batch_records_each_attempt_and_every_wait() {
        let tab = ScriptedTab::answering(vec![
            page_result(401, None),
            page_result(429, Some("3")),
            page_result(201, None),
        ]);
        let session = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let (trace, lines) = crate::trace::collecting("POST epconv");
        let answers = session
            .batch_traced(
                &[Request::get("https://graph.microsoft.com/v1.0/me")],
                &Scope::graph("User.Read"),
                &trace,
            )
            .await
            .unwrap();
        assert_eq!(answers[0].status, 201);
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "POST epconv attempt 1 HTTP 401 in 0 ms, token and request in page",
                "POST epconv 401: reload + 5 s",
                "POST epconv retry wait 2 s",
                "POST epconv attempt 2 HTTP 429 in 0 ms, token and request in page",
                "POST epconv 429: wait 3 s",
                "POST epconv attempt 3 HTTP 201 in 0 ms, token and request in page",
            ]
        );
        let expressions = tab.expressions();
        assert!(forced_in(&expressions[1]));
        assert!(!forced_in(&expressions[2]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_traced_batch_waiting_for_a_token_says_it_reloads() {
        let tab = ScriptedTab::answering(vec![json!({})]);
        let session = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let (trace, lines) = crate::trace::collecting("POST epconv");
        let request = [Request::get("https://graph.microsoft.com/v1.0/me")];
        let scope = Scope::graph("User.Read");
        let dropped = tokio::time::timeout(
            Duration::from_millis(4500),
            session.batch_traced(&request, &scope, &trace),
        )
        .await;
        assert!(dropped.is_err(), "the token never shows up");
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "POST epconv attempt 1 pending 2000 ms, reloading pages for a token",
                "POST epconv attempt 1 pending 4000 ms, reloading pages for a token",
                "POST epconv attempt 1 cancelled after 4500 ms, reloading pages for a token",
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_traced_batch_says_how_long_it_waited() {
        let tab = ScriptedTab::answering(Vec::new());
        let session = Session::with_transport(tab.clone(), SessionConfig::default())
            .await
            .unwrap();
        let (trace, lines) = crate::trace::collecting("POST epconv");
        let request = [Request::get("https://graph.microsoft.com/v1.0/me")];
        let scope = Scope::graph("User.Read");
        let dropped = tokio::time::timeout(
            Duration::from_millis(4500),
            session.batch_traced(&request, &scope, &trace),
        )
        .await;
        assert!(dropped.is_err(), "the page never answers");
        assert_eq!(
            *lines.lock().unwrap(),
            vec![
                "POST epconv attempt 1 pending 2000 ms, in page",
                "POST epconv attempt 1 pending 4000 ms, in page",
                "POST epconv attempt 1 cancelled after 4500 ms, in page",
            ]
        );
    }

    #[test]
    fn a_refusal_replaces_an_earlier_refresh_error_and_nothing_else_does() {
        let mut kept = None;
        keep_refresh_error(&mut kept, "teams: HTTP 0");
        keep_refresh_error(&mut kept, "outlook: timeout");
        assert_eq!(kept.as_deref(), Some("teams: HTTP 0"));
        keep_refresh_error(&mut kept, "outlook: invalid_grant: AADSTS50076");
        keep_refresh_error(&mut kept, "teams: HTTP 0");
        assert_eq!(kept.as_deref(), Some("outlook: invalid_grant: AADSTS50076"));
    }

    #[test]
    fn retry_after_seconds_parse() {
        let default = Duration::from_secs(2);
        assert_eq!(retry_wait(Some("7"), default), Duration::from_secs(7));
        assert_eq!(
            retry_wait(Some(" 1.5 "), default),
            Duration::from_millis(1500)
        );
    }

    #[test]
    fn retry_after_falls_back() {
        let default = Duration::from_secs(2);
        assert_eq!(retry_wait(None, default), default);
        assert_eq!(
            retry_wait(Some("Wed, 21 Oct 2026 07:28:00 GMT"), default),
            default
        );
        assert_eq!(retry_wait(Some("-3"), default), default);
        assert_eq!(retry_wait(Some("1e20"), default), default);
    }
}
