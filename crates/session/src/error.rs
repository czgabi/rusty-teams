use serde_json::Value;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no browser on {endpoint}: {reason}")]
    NoBrowser { endpoint: String, reason: String },
    #[error("no open Teams or Outlook tab in the browser")]
    NoAppTab,
    #[error("Microsoft 365 login required: {0}")]
    LoginRequired(String),
    #[error("no fresh token for {scope}{detail}")]
    NoFreshToken { scope: String, detail: String },
    #[error("HTTP {status}: {message} ({url})")]
    Api {
        status: u16,
        url: String,
        message: String,
        body: Box<Value>,
    },
    #[error("browser protocol error: {0}")]
    Cdp(String),
    #[error("tab connection lost during a write ({0}); check whether it was sent before retrying")]
    WriteInterrupted(String),
}

impl Error {
    pub fn api(status: u16, url: &str, body: Value) -> Self {
        let message = match body.pointer("/error/message").and_then(Value::as_str) {
            Some(text) => text.to_owned(),
            None => body.to_string().chars().take(300).collect(),
        };
        Error::Api {
            status,
            url: url.to_owned(),
            message,
            body: Box::new(body),
        }
    }

    /// Microsoft refused the refresh token, e.g. a tenant that wants MFA: only a sign-in page can help.
    pub fn refresh_refused(&self) -> bool {
        self.refused_scope().is_some()
    }

    /// Microsoft refused the account's session as a whole (MFA, ended session, expired refresh
    /// token): only the user signing in again helps. A scope's missing consent is not that.
    pub fn needs_sign_in(&self) -> bool {
        matches!(self, Error::NoFreshToken { detail, .. } if needs_sign_in(detail))
    }

    /// The scope (`<resource>/<name>`) whose refresh token Microsoft refused.
    pub fn refused_scope(&self) -> Option<&str> {
        match self {
            Error::NoFreshToken { scope, detail } if is_refusal(detail) => Some(scope),
            _ => None,
        }
    }
}

/// Error codes of Microsoft's token endpoint (and MSAL) that only a sign-in by the user can
/// answer, for the whole account: MFA or Conditional Access (`interaction_required`, e.g.
/// AADSTS50076/50079), an ended session (`login_required`, e.g. AADSTS50058), and a refresh token
/// that is expired or revoked (`invalid_grant`, e.g. AADSTS70043/700082).
const SIGN_IN_CODES: [&str; 3] = ["invalid_grant", "interaction_required", "login_required"];
/// Missing consent refuses one scope; the account's other scopes still renew. Microsoft's token
/// endpoint words it as `invalid_grant` with AADSTS65001.
const SCOPE_REFUSALS: [&str; 2] = ["consent_required", "AADSTS65001"];

/// Whether a token refresh failure, as the page or Microsoft words it, needs the user to sign in
/// again: no reload or retry can renew the session.
pub fn needs_sign_in(reason: &str) -> bool {
    !lacks_consent(reason) && SIGN_IN_CODES.iter().any(|code| reason.contains(code))
}

pub(crate) fn lacks_consent(reason: &str) -> bool {
    SCOPE_REFUSALS.iter().any(|code| reason.contains(code))
}

/// Microsoft refused the refresh for this scope: the account's sign-in or the scope's consent.
pub(crate) fn is_refusal(reason: &str) -> bool {
    needs_sign_in(reason) || lacks_consent(reason)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn api_error_uses_graph_message() {
        let error = Error::api(
            403,
            "https://graph.microsoft.com/v1.0/me",
            json!({"error": {"message": "Forbidden"}}),
        );
        assert_eq!(
            error.to_string(),
            "HTTP 403: Forbidden (https://graph.microsoft.com/v1.0/me)"
        );
    }

    #[test]
    fn a_refused_refresh_is_told_apart_from_a_missing_token() {
        let refused = |detail: &str| {
            Error::NoFreshToken {
                scope: "s".into(),
                detail: detail.into(),
            }
            .refresh_refused()
        };
        assert!(refused(
            " (token refresh failed in teams: invalid_grant: AADSTS50076: MFA)"
        ));
        assert!(refused(
            " (token refresh failed in teams: interaction_required)"
        ));
        assert!(!refused(" [teams: https://teams.cloud.microsoft/]"));
        assert!(!Error::LoginRequired("x".into()).refresh_refused());
    }

    #[test]
    fn every_code_that_wants_the_user_counts_as_needing_sign_in() {
        for reason in [
            "teams: interaction_required: AADSTS50076: multi-factor authentication",
            "teams: interaction_required: Teams web asks to sign in again",
            "teams: login_required: AADSTS50058: no session",
            "teams: invalid_grant: AADSTS70043: the refresh token has expired",
            "teams: invalid_grant: AADSTS700082",
        ] {
            assert!(needs_sign_in(reason), "{reason}");
        }
        for reason in [
            "teams: timeout",
            "teams: TypeError: Failed to fetch",
            "teams: the app is not granted https://ic3.teams.office.com/.default",
            "teams: HTTP 503: temporarily_unavailable",
            "",
        ] {
            assert!(!needs_sign_in(reason), "{reason}");
        }
    }

    #[test]
    fn missing_consent_refuses_the_scope_but_not_the_account() {
        for code in ["consent_required", "invalid_grant"] {
            let consent = Error::NoFreshToken {
                scope: "s".into(),
                detail: format!(
                    " (token refresh failed in teams: {code}: AADSTS65001: no consent)"
                ),
            };
            assert!(consent.refresh_refused(), "{code}");
            assert!(!consent.needs_sign_in(), "{code}");
        }
        let mfa = Error::NoFreshToken {
            scope: "s".into(),
            detail: " (token refresh failed in teams: interaction_required: AADSTS50076)".into(),
        };
        assert!(mfa.refresh_refused());
        assert!(mfa.needs_sign_in());
    }

    #[test]
    fn the_logged_ic3_refusal_needs_a_sign_in() {
        let error = Error::NoFreshToken {
            scope: "https://ic3.teams.office.com/Teams.AccessAsUser.All".into(),
            detail: " (token refresh failed in teams: interaction_required: Teams web asks to \
                     sign in again) [teams: page visible]"
                .into(),
        };
        assert!(error.refresh_refused());
        assert!(error.to_string().starts_with("no fresh token for "));
    }

    #[test]
    fn a_refusal_names_its_scope() {
        let refused = Error::NoFreshToken {
            scope: "https://ic3.teams.office.com/.default".into(),
            detail: " (token refresh failed in teams: invalid_grant)".into(),
        };
        assert_eq!(
            refused.refused_scope(),
            Some("https://ic3.teams.office.com/.default")
        );
        let timeout = Error::NoFreshToken {
            scope: "https://ic3.teams.office.com/.default".into(),
            detail: " (token refresh failed in teams: timeout)".into(),
        };
        assert_eq!(timeout.refused_scope(), None);
    }

    #[test]
    fn api_error_truncates_plain_bodies() {
        let Error::Api { message, .. } = Error::api(0, "u", json!("x".repeat(1000))) else {
            unreachable!()
        };
        assert_eq!(message.chars().count(), 300);
    }
}
