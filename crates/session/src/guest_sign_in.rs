//! Pages for a guest org's sign-in: Teams opened in that tenant, and the check that the sign-in
//! there finished. Shared by the managed browser (Linux, macOS) and the WebView2 host (Windows).

use serde_json::Value;

use crate::App;

/// Teams opened in a guest tenant, as its deep links do; that tenant's sign-in (e.g. MFA) shows
/// there. `None` for anything that is not a tenant id.
pub fn tenant_start_url(tenant_id: &str, mcas: bool) -> Option<String> {
    let is_tenant_id = !tenant_id.is_empty()
        && tenant_id
            .chars()
            .all(|character| character.is_ascii_hexdigit() || character == '-');
    is_tenant_id.then(|| format!("{}?tenantId={tenant_id}", App::Teams.start_url(mcas)))
}

/// What finishes a guest org's sign-in: a fresh access token for the resource that tenant refused,
/// cached after the sign-in started, of the account the app signs in with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuestCheck {
    /// The guest tenant id.
    pub realm: String,
    /// The refused scope, `<resource>/<name>` as `Error::refused_scope` gives it.
    pub scope: String,
    /// Unix millis when the sign-in window opened. Tokens cached earlier do not count.
    pub since_ms: u64,
    /// MSAL `homeAccountId` of the account that was active before the window opened. `None`
    /// when the page could not tell: then the account active at each check counts.
    pub home_account: Option<String>,
}

/// Page script for a guest sign-in. Returns `{activeHome, tokens}`: MSAL's active account and,
/// without their secrets, the access tokens of `realm`. [`guest_sign_in_ready`] decides.
pub fn guest_page_expression(realm: &str) -> String {
    let realm =
        serde_json::to_string(&realm.to_ascii_lowercase()).unwrap_or_else(|_| "\"\"".into());
    GUEST_PAGE_TEMPLATE
        .replace("__UNSEAL__", crate::UNSEAL_SCRIPT)
        .replace("__REALM__", &realm)
}

const GUEST_PAGE_TEMPLATE: &str = r#"(async () => {
  const sealed = [];
  const entries = [];
  for (let index = 0; index < localStorage.length; index++) {
    const key = localStorage.key(index);
    let entry;
    try { entry = JSON.parse(localStorage.getItem(key)); } catch (error) { continue; }
    if (!entry || typeof entry !== 'object') continue;
    if (entry.id && entry.nonce && entry.data) sealed.push([key, entry]);
    else entries.push([key, entry]);
  }
  const unsealEntries = __UNSEAL__;
  entries.push(...await unsealEntries(sealed, new Map()));
  const realm = __REALM__;
  let activeHome = null;
  const tokens = [];
  for (const [key, entry] of entries) {
    if (!entry) continue;
    if (key.endsWith('active-account-filters') && entry.homeAccountId) activeHome = entry.homeAccountId;
    if (entry.credentialType !== 'AccessToken' || String(entry.realm || '').toLowerCase() !== realm) continue;
    if (typeof entry.secret !== 'string' || entry.secret.length === 0) continue;
    tokens.push({
      homeAccountId: entry.homeAccountId || null,
      target: entry.target || '',
      tokenType: entry.tokenType || null,
      cachedAt: Number(entry.cachedAt) || 0,
      expiresOn: Number(entry.expiresOn) || 0,
    });
  }
  return {activeHome, tokens};
})()"#;

/// Unix millis now, the clock of [`GuestCheck::since_ms`] and MSAL's `cachedAt`.
pub fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// MSAL's active account in a guest page report.
pub fn active_home_account(report: &Value) -> Option<String> {
    report
        .get("activeHome")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Whether the page report of [`guest_page_expression`] finishes `check` at `now_ms` (unix
/// millis): a fresh bearer token for the refused scope's resource, cached at or after the window
/// opened, of the expected account while that account is still the active one. A missing or
/// old-style report is not ready.
pub fn guest_sign_in_ready(report: &Value, check: &GuestCheck, now_ms: u64) -> bool {
    if check.since_ms == 0 {
        return false;
    }
    let active = active_home_account(report);
    let account = match (&check.home_account, &active) {
        // Another account was picked in the window: its tokens are not the app's account.
        (Some(expected), Some(active)) if expected != active => return false,
        (Some(expected), _) => Some(expected.as_str()),
        (None, active) => active.as_deref(),
    };
    let Some(tokens) = report.get("tokens").and_then(Value::as_array) else {
        return false;
    };
    tokens.iter().any(|token| {
        let text = |name: &str| token.get(name).and_then(Value::as_str).unwrap_or_default();
        let seconds = |name: &str| token.get(name).and_then(Value::as_u64).unwrap_or(0);
        let bearer = token
            .get("tokenType")
            .and_then(Value::as_str)
            .is_none_or(|kind| kind == "Bearer");
        bearer
            && account.is_none_or(|account| text("homeAccountId") == account)
            && seconds("expiresOn").saturating_mul(1000) > now_ms
            && seconds("cachedAt").saturating_mul(1000) >= check.since_ms
            && for_resource(text("target"), &check.scope)
    })
}

/// Whether a token `target` (space-separated scopes) is for the resource of `scope`
/// (`<resource>/<name>`). Graph tokens may also list short scope names.
fn for_resource(target: &str, scope: &str) -> bool {
    let Some((resource, _)) = scope.rsplit_once('/') else {
        return false;
    };
    let base = resource.trim_end_matches('/').to_lowercase();
    let graph = base == GRAPH_RESOURCE;
    target
        .split(' ')
        .filter(|part| !part.is_empty())
        .any(|part| {
            normalize(part).starts_with(&format!("{base}/"))
                || (graph && !part.contains("://") && !OIDC_SCOPES.contains(&part))
        })
}

const GRAPH_RESOURCE: &str = "https://graph.microsoft.com";
/// Sign-in scopes MSAL lists next to any resource's scopes.
const OIDC_SCOPES: [&str; 4] = ["openid", "profile", "email", "offline_access"];

/// Lower case, and a doubled slash before the last segment made single, as `fetch.js` does.
fn normalize(value: &str) -> String {
    let value = value.to_lowercase();
    match value.rsplit_once('/') {
        Some((head, tail)) if head.ends_with('/') => {
            format!("{}/{tail}", head.trim_end_matches('/'))
        }
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SINCE: u64 = 1_700_000_000_000;
    const NOW: u64 = SINCE + 60_000;
    const IC3: &str = "https://ic3.teams.office.com/.default";
    const HOME: &str = "oid-1.home-tid";

    fn check(home_account: Option<&str>) -> GuestCheck {
        GuestCheck {
            realm: "aaaa-01".into(),
            scope: IC3.into(),
            since_ms: SINCE,
            home_account: home_account.map(str::to_owned),
        }
    }

    fn token(target: &str, cached_at_ms: u64, account: &str) -> Value {
        json!({
            "homeAccountId": account,
            "target": target,
            "tokenType": "Bearer",
            "cachedAt": cached_at_ms / 1000,
            "expiresOn": (NOW + 3_600_000) / 1000,
        })
    }

    fn report(active: &str, tokens: Vec<Value>) -> Value {
        json!({"activeHome": active, "tokens": tokens})
    }

    #[test]
    fn the_realm_goes_into_the_script() {
        let script = guest_page_expression("AAAA-01");
        assert!(script.contains(r#"const realm = "aaaa-01";"#));
        assert!(!script.contains("__REALM__"));
        assert!(!script.contains("__UNSEAL__"));
    }

    #[test]
    fn a_new_token_of_the_refused_scope_finishes_the_sign_in() {
        let ic3 = token(
            "https://ic3.teams.office.com/Teams.AccessAsUser.All",
            SINCE,
            HOME,
        );
        assert!(guest_sign_in_ready(
            &report(HOME, vec![ic3.clone()]),
            &check(Some(HOME)),
            NOW
        ));
        assert!(guest_sign_in_ready(
            &report(HOME, vec![ic3]),
            &check(None),
            NOW
        ));
    }

    #[test]
    fn an_older_token_or_one_of_another_resource_does_not() {
        let old = token(
            "https://ic3.teams.office.com/Teams.AccessAsUser.All",
            SINCE - 1_000,
            HOME,
        );
        let graph = token(
            "https://graph.microsoft.com/User.ReadBasic.All",
            SINCE,
            HOME,
        );
        let ready = guest_sign_in_ready(&report(HOME, vec![old, graph]), &check(Some(HOME)), NOW);
        assert!(!ready);
    }

    #[test]
    fn an_expired_token_does_not() {
        let mut expired = token("https://ic3.teams.office.com/.default", SINCE, HOME);
        expired["expiresOn"] = json!(NOW / 1000 - 1);
        assert!(!guest_sign_in_ready(
            &report(HOME, vec![expired]),
            &check(Some(HOME)),
            NOW
        ));
    }

    #[test]
    fn another_account_picked_in_the_window_does_not() {
        let other = token(
            "https://ic3.teams.office.com/.default",
            SINCE,
            "oid-2.home-tid",
        );
        let picked = report("oid-2.home-tid", vec![other.clone()]);
        assert!(!guest_sign_in_ready(&picked, &check(Some(HOME)), NOW));
        // Without the earlier account, only the active one counts.
        let not_active = report(HOME, vec![other]);
        assert!(!guest_sign_in_ready(&not_active, &check(None), NOW));
    }

    #[test]
    fn graph_tokens_may_list_short_scope_names() {
        let graph = GuestCheck {
            scope: "https://graph.microsoft.com/User.ReadBasic.All".into(),
            ..check(Some(HOME))
        };
        let full = token("https://graph.microsoft.com//Chat.Read", SINCE, HOME);
        let short = token("openid User.Read profile", SINCE, HOME);
        let sign_in_only = token("openid profile offline_access", SINCE, HOME);
        assert!(guest_sign_in_ready(&report(HOME, vec![full]), &graph, NOW));
        assert!(guest_sign_in_ready(&report(HOME, vec![short]), &graph, NOW));
        assert!(!guest_sign_in_ready(
            &report(HOME, vec![sign_in_only]),
            &graph,
            NOW
        ));
        let short_ic3 = token("Teams.AccessAsUser.All", SINCE, HOME);
        assert!(!guest_sign_in_ready(
            &report(HOME, vec![short_ic3]),
            &check(Some(HOME)),
            NOW
        ));
    }

    #[test]
    fn a_missing_or_old_style_report_is_not_ready() {
        assert!(!guest_sign_in_ready(
            &json!({"guestReady": true}),
            &check(None),
            NOW
        ));
        assert!(!guest_sign_in_ready(&json!({}), &check(None), NOW));
        let unstarted = GuestCheck {
            since_ms: 0,
            ..check(None)
        };
        let ic3 = token("https://ic3.teams.office.com/.default", SINCE, HOME);
        assert!(!guest_sign_in_ready(
            &report(HOME, vec![ic3]),
            &unstarted,
            NOW
        ));
    }
}
