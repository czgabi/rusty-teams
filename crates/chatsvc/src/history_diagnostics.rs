//! TEMPORARY diagnostics for chat history paging (a chat shows only its newest message and never
//! loads older ones). Only runs while the diagnostics log is on; logs safe facts per page (no
//! content, names, user ids, conversation ids, tokens or URLs) and, once per conversation per run,
//! compares with the plain message list Teams web uses. Stores nothing.
//! Remove this module and its call in `chat_listing.rs` once the paging fix lands.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Mutex;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use session::Request;

use crate::messages::MessageTransport;

const PLAIN_LIST_QUERY: &str = "view=msnp24Equivalent&pageSize=200&startTime=1";
const MAX_BACKWARD_FOLLOWS: usize = 3;
/// At most this many plain-list comparisons per run, so a startup sync of many chats stays cheap.
const MAX_COMPARISONS_PER_RUN: usize = 10;
const CONVERSATIONS_MARKER: &str = "/users/ME/conversations/";

static COMPARED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub(crate) fn enabled() -> bool {
    log::log_enabled!(log::Level::Info)
}

/// One `chat-history` line for an epochTimeStamp page; `kept` is what survived the anchor filter.
pub(crate) fn log_epoch_page(conversation_id: &str, older: bool, body: &Value, kept: usize) {
    let request = if older { "epoch-older" } else { "epoch-newest" };
    log::info!(
        "chat-history kind={} req={request} status=200 {} kept={kept}",
        conversation_kind(conversation_id),
        page_facts(body)
    );
}

/// Whether a BACKWARD page suggests history is cut short: empty or without `backwardLink`.
pub(crate) fn looks_cut_short(body: &Value) -> bool {
    messages_of(body).is_empty() || backward_link(body).is_none()
}

/// Plain list plus up to three `backwardLink` pages, logged; once per conversation per run.
pub(crate) async fn compare_plain_list<T: MessageTransport>(
    transport: &T,
    conversations_url: &str,
    conversation_id: &str,
) {
    {
        let mut compared = COMPARED.lock().unwrap_or_else(|poison| poison.into_inner());
        let compared = compared.get_or_insert_with(HashSet::new);
        if compared.len() >= MAX_COMPARISONS_PER_RUN || !compared.insert(conversation_id.to_owned())
        {
            return;
        }
    }
    let kind = conversation_kind(conversation_id);
    let mut url = format!(
        "{conversations_url}/{}/messages?{PLAIN_LIST_QUERY}",
        crate::messages::encode(conversation_id)
    );
    let mut seen: BTreeSet<i64> = BTreeSet::new();
    for page in 0..=MAX_BACKWARD_FOLLOWS {
        let request = if page == 0 {
            "plain-list".to_owned()
        } else {
            format!("plain-backward-{page}")
        };
        let answer = match transport.send(Request::get(url.as_str())).await {
            Ok(answer) => answer,
            Err(crate::Error::Session(session::Error::Api { status, .. })) => {
                log::info!("chat-history kind={kind} req={request} status={status}");
                return;
            }
            Err(_) => {
                log::info!("chat-history kind={kind} req={request} status=failed");
                return;
            }
        };
        let body = &answer.body;
        seen.extend(messages_of(body).iter().filter_map(arrival_ms));
        log::info!(
            "chat-history kind={kind} req={request} status={} {} distinct={}",
            answer.status,
            page_facts(body),
            seen.len()
        );
        let next = backward_link(body).and_then(|link| {
            let index = link.find(CONVERSATIONS_MARKER)?;
            Some(format!(
                "{conversations_url}/{}",
                &link[index + CONVERSATIONS_MARKER.len()..]
            ))
        });
        match next {
            Some(next) if next != url && page < MAX_BACKWARD_FOLLOWS => url = next,
            _ => return,
        }
    }
}

fn messages_of(body: &Value) -> &[Value] {
    body.get("messages")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn backward_link(body: &Value) -> Option<&str> {
    body.pointer("/_metadata/backwardLink")
        .and_then(Value::as_str)
        .filter(|link| !link.is_empty())
}

fn arrival_ms(message: &Value) -> Option<i64> {
    crate::json_id::id_text(message.get("id")?)?.parse().ok()
}

fn date(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).map_or_else(
        || "?".to_owned(),
        |time| time.to_rfc3339_opts(SecondsFormat::Secs, true),
    )
}

/// `count=.. backwardLink=.. syncState=.. arrival=..|.. types=..` for one page.
fn page_facts(body: &Value) -> String {
    let messages = messages_of(body);
    let sync_state = body
        .pointer("/_metadata/syncState")
        .and_then(Value::as_str)
        .is_some_and(|state| !state.is_empty());
    let arrivals = messages.iter().filter_map(arrival_ms);
    let arrival = match (arrivals.clone().min(), arrivals.max()) {
        (Some(low), Some(high)) => format!("{}..{}", date(low), date(high)),
        _ => "none".to_owned(),
    };
    let mut types: BTreeMap<String, usize> = BTreeMap::new();
    for message in messages {
        *types.entry(type_name(message)).or_default() += 1;
    }
    let types: Vec<String> = types
        .into_iter()
        .map(|(name, count)| format!("{name}:{count}"))
        .collect();
    format!(
        "count={} backwardLink={} syncState={} arrival={arrival} types={}",
        messages.len(),
        yes_no(backward_link(body).is_some()),
        yes_no(sync_state),
        if types.is_empty() {
            "-".to_owned()
        } else {
            types.join(",")
        }
    )
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// A server-defined message type name, cut to safe characters.
fn type_name(message: &Value) -> String {
    let clean: String = message
        .get("messagetype")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-'))
        .take(48)
        .collect();
    if clean.is_empty() {
        "other".to_owned()
    } else {
        clean
    }
}

/// The conversation's kind, never its id.
fn conversation_kind(id: &str) -> &'static str {
    match id {
        "48:notes" => "48:notes",
        _ if id.starts_with("48:") => "48:other",
        _ if id.starts_with("19:meeting_") => "meeting",
        _ if id.ends_with("@unq.gbl.spaces") => "19:…@unq",
        _ if id.ends_with("@thread.tacv2") => "channel",
        _ if id.ends_with("@thread.v2") => "group",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn facts_carry_no_content_or_ids() {
        let body = json!({
            "messages": [
                {"id": "1700000000000", "messagetype": "RichText/Html", "content": "secret", "from": "8:orgid:x"},
                {"id": "1700000001000", "messagetype": "Text", "content": "secret"}
            ],
            "_metadata": {"backwardLink": "https://h/v1/users/ME/conversations/19%3Aabc/messages?x=1"}
        });
        let facts = page_facts(&body);
        assert_eq!(
            facts,
            "count=2 backwardLink=yes syncState=no arrival=2023-11-14T22:13:20Z..2023-11-14T22:13:21Z types=RichText/Html:1,Text:1"
        );
        assert!(!looks_cut_short(&body));
        assert!(looks_cut_short(&json!({"messages": []})));
        assert_eq!(conversation_kind("19:a_b@unq.gbl.spaces"), "19:…@unq");
        assert_eq!(conversation_kind("19:meeting_x@thread.v2"), "meeting");
    }
}
