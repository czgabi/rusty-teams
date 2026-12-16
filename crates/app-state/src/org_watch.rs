//! Keeps an org that is not open in the window live for notifications, like Teams does for other orgs:
//! its own realtime socket, and a toast for every new chat message from someone else.
use std::collections::HashMap;
use std::time::Duration;

use app_base::orgs::Org;
use chatsvc::{ChatListing, Conversations, EventKind, Realtime, RealtimeConfig, RealtimeEvent};
use serde_json::Value;
use session::Session;
use tokio::sync::mpsc;

use crate::backend::BackendEvent;

const RETRY: Duration = Duration::from_secs(30);
/// When the org refuses to renew the session (multi-factor sign-in, revoked consent), or the
/// account's home session waits for a sign-in, asking again every 30 s only fills the log: the
/// wait doubles up to this.
const REFUSED_RETRY_MAX: Duration = Duration::from_secs(30 * 60);
/// While the home session waits for a sign-in, how often a waiting watch looks whether it came:
/// a local check, so the org is live again soon after the sign-in, not after the long wait.
const HOME_SIGN_IN_POLL: Duration = Duration::from_secs(5);
/// Other failures double the wait too, but only up to this: each start looks up a token in the tab.
const OTHER_RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// The log gets the first other failure and then every 2nd (about every 10 minutes once the
/// wait is at its cap), so a change of cause still shows.
const LOG_EVERY: u32 = 2;
const PREVIEW_CHARS: usize = 200;
/// Chats only, like the default Teams settings for other orgs; channel posts and system threads stay quiet.
const CHANNEL_SUFFIX: &str = "@thread.tacv2";
const SYSTEM_PREFIX: &str = "48:";
const MESSAGE_TYPES: [&str; 2] = ["RichText/Html", "Text"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgMessage {
    pub org: Org,
    pub conversation_id: String,
    pub message_id: String,
    pub chat_title: String,
    pub sender_name: String,
    pub preview: String,
    pub direct: bool,
}

pub(crate) async fn watch(
    session: Session,
    org: Org,
    me: Option<String>,
    events: mpsc::UnboundedSender<BackendEvent>,
) {
    let me = match me {
        Some(me) => Some(me),
        None => own_object_id(&session).await,
    };
    let listing = ChatListing::new(&session);
    let conversations = Conversations::new(&session);
    let mut muted: HashMap<String, bool> = HashMap::new();
    let mut failures = Failures::default();
    // Whether the app was told this org needs sign-in. Only a start that works takes the sign
    // off again, whatever failed in between.
    let mut told_sign_in = false;
    loop {
        let mut waits_for_home = false;
        let (start, woke) = crate::live_backoff::noticing_resume(Realtime::start_with(
            &session,
            RealtimeConfig::default(),
        ))
        .await;
        match start {
            Ok(mut realtime) => {
                if std::mem::take(&mut told_sign_in)
                    && events
                        .send(BackendEvent::OrgSignIn {
                            org_id: org.id.clone(),
                            needed: false,
                        })
                        .is_err()
                {
                    return;
                }
                if let Some(tries) = failures.recovered() {
                    crate::diagnostics::record(format!(
                        "orgs: live updates for another org work again after {tries} failed tries"
                    ));
                }
                while let Some(event) = realtime.recv().await {
                    let RealtimeEvent::Message(event) = event else {
                        continue;
                    };
                    let (EventKind::NewMessage, Some(conversation_id), Some(message_id)) =
                        (event.kind, event.conversation_id, event.message_id)
                    else {
                        continue;
                    };
                    if !is_chat(&conversation_id) {
                        continue;
                    }
                    if !muted.contains_key(&conversation_id)
                        && let Ok(states) = conversations.conversation_states().await
                    {
                        muted.extend(states.into_iter().map(|state| (state.id, state.muted)));
                    }
                    if muted.get(&conversation_id).copied().unwrap_or(false) {
                        continue;
                    }
                    let Ok(message) = listing.message(&conversation_id, &message_id).await else {
                        continue;
                    };
                    let conversation = listing.conversation(&conversation_id).await.ok();
                    let parsed = org_message(
                        &org,
                        me.as_deref(),
                        &conversation_id,
                        &message_id,
                        &message,
                        conversation.as_ref(),
                    );
                    if let Some(parsed) = parsed
                        && events.send(BackendEvent::OrgMessage(parsed)).is_err()
                    {
                        return;
                    }
                }
            }
            Err(error) => {
                if woke {
                    failures = Failures::default();
                }
                let failure = StartFailure::new(
                    crate::backend::live_start_refused(&error),
                    session.needs_sign_in(),
                );
                waits_for_home = failure.waits_for_home;
                if failure.tell_sign_in
                    && !std::mem::replace(&mut told_sign_in, true)
                    && events
                        .send(BackendEvent::OrgSignIn {
                            org_id: org.id.clone(),
                            needed: true,
                        })
                        .is_err()
                {
                    return;
                }
                if let Some(tries) = failures.failed(failure.refused) {
                    crate::diagnostics::record(format!(
                        "orgs: live updates for another org failed (try {tries}, next in {} s): {error}",
                        failures.wait().as_secs()
                    ));
                }
            }
        }
        if waits_for_home {
            // Also stops when the app no longer listens (sign-out, backend restart).
            sleep_until_signed_in(failures.wait(), HOME_SIGN_IN_POLL, || {
                !session.needs_sign_in() || events.is_closed()
            })
            .await;
        } else if crate::live_backoff::sleep_noticing_resume(crate::live_backoff::jittered(
            failures.wait(),
        ))
        .await
        {
            failures.resumed();
        }
        if events.is_closed() {
            return;
        }
    }
}

/// What a failed start of this org's live updates means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StartFailure {
    /// The org itself refused the session: its row shows that it needs a sign-in. The home
    /// session waiting for a sign-in is the home account's sign, not this org's.
    tell_sign_in: bool,
    /// Ask less and less often: the org refused, or the account's home session waits for a
    /// sign-in, which refuses this org as well even when its page gives no reason of its own.
    refused: bool,
    /// Retry as soon as the home session is signed in again.
    waits_for_home: bool,
}

impl StartFailure {
    fn new(org_refused: bool, home_needs_sign_in: bool) -> Self {
        Self {
            tell_sign_in: org_refused,
            refused: org_refused || home_needs_sign_in,
            waits_for_home: home_needs_sign_in,
        }
    }
}

/// Sleeps `wait`, but returns early once `signed_in` holds; it is asked every `poll`.
async fn sleep_until_signed_in(
    wait: Duration,
    poll: Duration,
    mut signed_in: impl FnMut() -> bool,
) {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return;
        }
        tokio::time::sleep(poll.min(deadline - now)).await;
        if signed_in() {
            return;
        }
    }
}

/// Failed starts in a row, by kind.
#[derive(Debug, Default)]
struct Failures {
    refused: u32,
    other: u32,
}

impl Failures {
    /// Counts a failure; the number of tries in a row when it should be logged. A refused
    /// session is logged every time: its wait grows, so that stays rare.
    fn failed(&mut self, refused: bool) -> Option<u32> {
        if refused {
            self.other = 0;
            self.refused += 1;
            Some(self.refused)
        } else {
            self.refused = 0;
            self.other += 1;
            (self.other == 1 || self.other % LOG_EVERY == 0).then_some(self.other)
        }
    }

    /// After a resume from system sleep the wait starts over. One failure stays counted, so a start
    /// that works now is still logged as a recovery; another failure waits twice the base.
    fn resumed(&mut self) {
        self.other = self.other.min(1);
        self.refused = self.refused.min(1);
    }

    /// The failed tries before a start that works, if there were any.
    fn recovered(&mut self) -> Option<u32> {
        let tries = self.refused + self.other;
        *self = Failures::default();
        (tries > 0).then_some(tries)
    }

    fn wait(&self) -> Duration {
        if self.refused == 0 {
            return crate::live_backoff::doubling(RETRY, OTHER_RETRY_MAX, self.other);
        }
        crate::live_backoff::doubling(RETRY, REFUSED_RETRY_MAX, self.refused)
    }
}

async fn own_object_id(session: &Session) -> Option<String> {
    match graph::Graph::new(session.clone()).me().await {
        Ok(user) => Some(user.id.to_ascii_lowercase()),
        Err(error) => {
            crate::diagnostics::record(format!("orgs: own id in another org not read: {error}"));
            None
        }
    }
}

fn is_chat(conversation_id: &str) -> bool {
    !conversation_id.starts_with(SYSTEM_PREFIX) && !conversation_id.ends_with(CHANNEL_SUFFIX)
}

fn org_message(
    org: &Org,
    me: Option<&str>,
    conversation_id: &str,
    message_id: &str,
    message: &Value,
    conversation: Option<&Value>,
) -> Option<OrgMessage> {
    let message_type = message["messagetype"].as_str()?;
    if !MESSAGE_TYPES.contains(&message_type) {
        return None;
    }
    let from = message["from"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if me.is_some_and(|me| from.ends_with(me)) {
        return None;
    }
    let sender_name = message["imdisplayname"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let text = store::plain_text(message["content"].as_str().unwrap_or_default());
    let preview: String = teams_core::first_chars(text.trim(), PREVIEW_CHARS).to_owned();
    if preview.is_empty() {
        return None;
    }
    let properties = conversation.map(|conversation| &conversation["threadProperties"]);
    let topic = properties
        .and_then(|properties| properties["topic"].as_str())
        .map(str::trim)
        .filter(|topic| !topic.is_empty());
    let direct = properties
        .and_then(|properties| properties["uniquerosterthread"].as_str())
        .is_some_and(|flag| flag == "true")
        || conversation_id.ends_with("@unq.gbl.spaces");
    Some(OrgMessage {
        org: org.clone(),
        conversation_id: conversation_id.to_owned(),
        message_id: message_id.to_owned(),
        chat_title: topic.unwrap_or(&sender_name).to_owned(),
        sender_name,
        preview,
        direct,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_orgs_own_refusal_shows_it_needs_a_sign_in() {
        // The home account waiting for a sign-in backs off, but is not this org's sign.
        let home = StartFailure::new(false, true);
        assert!(!home.tell_sign_in);
        assert!(home.refused);
        assert!(home.waits_for_home);

        let own = StartFailure::new(true, false);
        assert!(own.tell_sign_in);
        assert!(own.refused);
        assert!(!own.waits_for_home);

        let both = StartFailure::new(true, true);
        assert!(both.tell_sign_in && both.refused && both.waits_for_home);

        let other = StartFailure::new(false, false);
        assert!(!other.tell_sign_in && !other.refused && !other.waits_for_home);
    }

    #[tokio::test]
    async fn a_watch_waiting_for_the_home_sign_in_retries_once_it_came() {
        let mut asked = 0;
        let started = std::time::Instant::now();
        sleep_until_signed_in(REFUSED_RETRY_MAX, Duration::from_millis(1), || {
            asked += 1;
            asked == 3
        })
        .await;
        assert_eq!(asked, 3);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn without_a_sign_in_the_watch_sleeps_the_whole_wait() {
        let wait = Duration::from_millis(20);
        let started = std::time::Instant::now();
        sleep_until_signed_in(wait, Duration::from_millis(1), || false).await;
        assert!(started.elapsed() >= wait);
    }

    #[test]
    fn a_refused_session_is_asked_less_and_less_often() {
        let mut failures = Failures::default();
        assert_eq!(failures.failed(true), Some(1));
        assert_eq!(failures.wait(), RETRY);
        let mut waits = Vec::new();
        for try_number in 2..=12 {
            assert_eq!(failures.failed(true), Some(try_number));
            waits.push(failures.wait());
        }
        assert_eq!(waits[0], RETRY * 2);
        assert_eq!(waits[1], RETRY * 4);
        assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
        // Try 6 waits 30 s doubled five times (16 min); from try 7 the 30-minute cap.
        assert_eq!(waits[4], RETRY * 32);
        assert_eq!(waits[5], REFUSED_RETRY_MAX);
        assert_eq!(*waits.last().unwrap(), REFUSED_RETRY_MAX);
    }

    #[test]
    fn other_failures_back_off_to_five_minutes_and_are_logged_now_and_then() {
        let mut failures = Failures::default();
        assert_eq!(failures.recovered(), None);
        assert_eq!(failures.wait(), RETRY);
        failures.failed(false);
        assert_eq!(failures.wait(), RETRY);
        failures.failed(false);
        assert_eq!(failures.wait(), RETRY * 2);
        let logged: Vec<u32> = (3..=9).filter_map(|_| failures.failed(false)).collect();
        assert_eq!(logged, [4, 6, 8]);
        assert_eq!(failures.wait(), OTHER_RETRY_MAX);
        assert_eq!(failures.recovered(), Some(9));
        assert_eq!(failures.wait(), RETRY, "a start that works starts over");
    }

    #[test]
    fn a_resume_from_sleep_starts_the_wait_over() {
        let mut failures = Failures::default();
        for _ in 0..6 {
            failures.failed(false);
        }
        assert_eq!(failures.wait(), OTHER_RETRY_MAX);
        failures.resumed();
        assert_eq!(failures.wait(), RETRY);
        failures.failed(false);
        assert_eq!(failures.wait(), RETRY * 2);
    }

    #[test]
    fn a_change_of_kind_starts_over() {
        let mut failures = Failures::default();
        for _ in 0..5 {
            failures.failed(true);
        }
        assert!(failures.wait() > RETRY * 2);
        assert_eq!(failures.failed(false), Some(1));
        assert_eq!(failures.wait(), RETRY);
        assert_eq!(failures.failed(true), Some(1));
    }

    fn org() -> Org {
        Org {
            id: "bbbb".into(),
            name: "Guest Org".into(),
            guest: true,
        }
    }

    fn message(from: &str, kind: &str, content: &str) -> Value {
        json!({"messagetype": kind, "from": format!("https://x/v1/users/ME/contacts/8:orgid:{from}"), "imdisplayname": "Ann Example", "content": content})
    }

    #[test]
    fn a_chat_message_from_someone_else_becomes_a_toast_with_the_topic() {
        let parsed = org_message(
            &org(),
            Some("me-1"),
            "19:abc@thread.v2",
            "1",
            &message("ann-2", "RichText/Html", "<p>Hello <b>there</b></p>"),
            Some(&json!({"threadProperties": {"topic": "Release"}})),
        )
        .unwrap();
        assert_eq!(parsed.chat_title, "Release");
        assert_eq!(parsed.sender_name, "Ann Example");
        assert!(parsed.preview.starts_with("Hello"));
        assert!(!parsed.direct);
    }

    #[test]
    fn own_messages_control_messages_and_channels_stay_quiet() {
        let own = message("ME-1", "RichText/Html", "hi");
        assert_eq!(
            org_message(&org(), Some("me-1"), "19:a@thread.v2", "1", &own, None),
            None
        );
        let control = message("ann-2", "ThreadActivity/AddMember", "x");
        assert_eq!(
            org_message(&org(), Some("me-1"), "19:a@thread.v2", "1", &control, None),
            None
        );
        assert!(!is_chat("19:general@thread.tacv2"));
        assert!(!is_chat("48:notifications"));
        assert!(is_chat("19:a_b@unq.gbl.spaces"));
    }
}
