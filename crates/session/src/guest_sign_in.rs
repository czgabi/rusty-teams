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

/// Scope the guest-org probe asks Graph for. A leftover token for another resource does not
/// satisfy that call, which is why a guest sign-in must not treat every fresh realm token as done.
pub const GUEST_GRAPH_SCOPE: &str = "User.ReadBasic.All";

/// Page script for a guest sign-in. Returns `{guestReady}`. A fresh bearer access token of `realm`
/// counts only when its `target` grants `GUEST_GRAPH_SCOPE`, or when `cachedAt` is at or after
/// `since_ms` (written during this sign-in). Expired tokens, home tokens and older tokens for
/// another scope do not count.
pub fn guest_page_expression(realm: &str, since_ms: u64) -> String {
    let realm =
        serde_json::to_string(&realm.to_ascii_lowercase()).unwrap_or_else(|_| "\"\"".into());
    GUEST_PAGE_TEMPLATE
        .replace("__UNSEAL__", crate::UNSEAL_SCRIPT)
        .replace("__REALM__", &realm)
        .replace("__SINCE__", &since_ms.to_string())
        .replace("__SCOPE__", GUEST_GRAPH_SCOPE)
}

const GUEST_PAGE_TEMPLATE: &str = r#"(async () => {
  const sealed = [];
  const plain = [];
  for (let index = 0; index < localStorage.length; index++) {
    const key = localStorage.key(index);
    let entry;
    try { entry = JSON.parse(localStorage.getItem(key)); } catch (error) { continue; }
    if (!entry || typeof entry !== 'object') continue;
    if (entry.id && entry.nonce && entry.data) sealed.push([key, entry]);
    else plain.push(entry);
  }
  const unsealEntries = __UNSEAL__;
  const openedEntries = (await unsealEntries(sealed, new Map())).map(([key, entry]) => entry);
  const now = Date.now();
  const realm = __REALM__;
  const since = __SINCE__;
  const scope = "__SCOPE__".toLowerCase();
  const wanted = "https://graph.microsoft.com/" + scope;
  const normalize = (value) => value.toLowerCase().replace(/\/\/+(?=[^/]*$)/, '/');
  const covers = (value, name) => value === name || value === name + '.all';
  const grants = (target) => String(target || '').split(' ').some((part) => {
    const name = normalize(part);
    return covers(name, wanted) || covers(part.toLowerCase(), scope);
  });
  const counts = (entry) => entry && entry.credentialType === 'AccessToken'
    && String(entry.realm || '').toLowerCase() === realm
    && (!entry.tokenType || entry.tokenType === 'Bearer')
    && Number(entry.expiresOn) * 1000 > now
    && typeof entry.secret === 'string' && entry.secret.length > 0
    && (grants(entry.target) || (since > 0 && Number(entry.cachedAt) * 1000 >= since));
  return {guestReady: plain.some(counts) || openedEntries.some(counts)};
})()"#;

/// What the guest page report says. A missing or old-style report is not ready.
pub fn guest_sign_in_ready(value: &Value) -> bool {
    value
        .get("guestReady")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}
