//! Chat history paging probe: for one chat, compares the app's epochTimeStamp pages with the plain
//! message list Teams web uses. Prints only status, counts, metadata key presence, ids-as-times and
//! message types; never content, names, user ids, other conversation ids, tokens or full URLs.
//!
//! usage: history_probe [conversation id, default 48:notes]   (the signed-in app must be running)
use std::collections::{BTreeMap, BTreeSet};

use chatsvc::messages::{MessageTransport, SessionMessageTransport};
use chatsvc::pins::DEFAULT_REGION;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use session::{DEFAULT_ENDPOINT, Request, Session, SessionConfig};

const NEWEST_ANCHOR_SLACK_MS: i64 = 60_000;
const APP_PAGE_SIZE: usize = 50;
const MAX_BACKWARD_FOLLOWS: usize = 3;
/// Query keys whose values are safe to print; all others print as `*`.
const PLAIN_QUERY_KEYS: [&str; 6] = [
    "pageSize",
    "direction",
    "view",
    "startTime",
    "endTime",
    "includeMetadata",
];

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The conversation's kind without its id, e.g. `48:notes` or `19:<group>@thread.v2`.
fn conversation_kind(id: &str) -> String {
    if let Some(name) = id.strip_prefix("48:") {
        return if !name.is_empty()
            && name.len() <= 20
            && name.bytes().all(|b| b.is_ascii_lowercase())
        {
            id.to_owned()
        } else {
            "48:*".to_owned()
        };
    }
    if id.starts_with("19:") {
        for (suffix, kind) in [
            ("@unq.gbl.spaces", "<one-on-one>"),
            ("@thread.v2", "<group or meeting>"),
            ("@thread.tacv2", "<channel>"),
            ("@thread.skype", "<legacy>"),
        ] {
            if id.ends_with(suffix) {
                return format!("19:{kind}{suffix}");
            }
        }
        return "19:<other>".to_owned();
    }
    "<other kind>".to_owned()
}

/// A URL reduced to its path shape: host kind, path with ids replaced, query keys with safe values only.
fn url_shape(url: &str) -> String {
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let (host, rest) = without_scheme
        .split_once('/')
        .unwrap_or((without_scheme, ""));
    let host_kind = if host == "teams.cloud.microsoft" {
        "teams.cloud.microsoft".to_owned()
    } else if host.ends_with(".msg.teams.microsoft.com") {
        "<region>.msg.teams.microsoft.com".to_owned()
    } else {
        "<other host>".to_owned()
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut after_conversations = false;
    let segments: Vec<String> = path
        .split('/')
        .map(|segment| {
            let shape = if after_conversations {
                after_conversations = false;
                "<conversation>".to_owned()
            } else if segment.bytes().all(|b| b.is_ascii_digit()) && !segment.is_empty() {
                "<number>".to_owned()
            } else if matches!(
                segment,
                "api" | "chatsvc" | "v1" | "users" | "ME" | "messages" | "epochTimeStamp"
            ) || segment == DEFAULT_REGION
                || segment.len() <= 6 && segment.bytes().all(|b| b.is_ascii_lowercase())
            {
                segment.to_owned()
            } else {
                "*".to_owned()
            };
            if segment == "conversations" {
                after_conversations = true;
                return segment.to_owned();
            }
            shape
        })
        .collect();
    let query_shape: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = if key.len() <= 30 && key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                key
            } else {
                "<key>"
            };
            if PLAIN_QUERY_KEYS.contains(&key) && value.len() <= 40 {
                format!("{key}={value}")
            } else {
                format!("{key}=*")
            }
        })
        .collect();
    format!(
        "{host_kind}/{}?{}",
        segments.join("/"),
        query_shape.join("&")
    )
}

fn ms_date(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).map_or_else(
        || "?".to_owned(),
        |time| time.to_rfc3339_opts(SecondsFormat::Secs, true),
    )
}

fn iso_date(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn arrival_ms(message: &Value) -> Option<i64> {
    match message.get("id")? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_i64(),
        _ => None,
    }
}

/// A server-defined type name, cut to safe characters.
fn type_name(message: &Value) -> String {
    let raw = message
        .get("messagetype")
        .and_then(Value::as_str)
        .unwrap_or("<none>");
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '<' | '>'))
        .take(48)
        .collect();
    if clean.is_empty() {
        "<other>".to_owned()
    } else {
        clean
    }
}

fn range<T: Ord + Copy>(values: impl Iterator<Item = T>) -> Option<(T, T)> {
    values.fold(None, |range, value| match range {
        None => Some((value, value)),
        Some((low, high)) => Some((low.min(value), high.max(value))),
    })
}

fn print_date_range(label: &str, messages: &[Value], field: &str) {
    let dates = messages
        .iter()
        .filter_map(|message| message.get(field)?.as_str())
        .filter_map(iso_date);
    let missing = messages
        .iter()
        .filter(|message| {
            message
                .get(field)
                .and_then(Value::as_str)
                .and_then(iso_date)
                .is_none()
        })
        .count();
    match range(dates) {
        Some((low, high)) => println!(
            "    {label}: {} .. {}{}",
            low.to_rfc3339_opts(SecondsFormat::Secs, true),
            high.to_rfc3339_opts(SecondsFormat::Secs, true),
            if missing > 0 {
                format!(" ({missing} without)")
            } else {
                String::new()
            }
        ),
        None => println!("    {label}: none"),
    }
}

struct PageFacts {
    arrival_ids: Vec<i64>,
    backward_link: Option<String>,
}

/// Fetches one page and prints its facts; `None` when the request failed.
async fn probe_page(
    transport: &SessionMessageTransport,
    kind: &str,
    url: &str,
) -> Option<PageFacts> {
    println!("  [{kind}] {}", url_shape(url));
    let answer = match transport.send(Request::get(url)).await {
        Ok(answer) => answer,
        Err(chatsvc::Error::Session(session::Error::Api { status, .. })) => {
            println!("    HTTP {status} (request error)");
            return None;
        }
        Err(error) => {
            let variant = format!("{error:?}");
            let variant: String = variant
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            println!("    request failed: {variant}");
            return None;
        }
    };
    let body = &answer.body;
    let Some(messages) = body.get("messages").and_then(Value::as_array) else {
        let code = body
            .pointer("/errorCode")
            .or_else(|| body.pointer("/error/code"))
            .map(|code| code.to_string().chars().take(40).collect::<String>())
            .unwrap_or_else(|| "-".to_owned());
        println!(
            "    HTTP {} no messages list (error code {code})",
            answer.status
        );
        return None;
    };
    println!("    HTTP {}, messages {}", answer.status, messages.len());

    let metadata = body.get("_metadata");
    let link = |name: &str| {
        metadata
            .and_then(|metadata| metadata.get(name))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let keys: Vec<String> = metadata
        .and_then(Value::as_object)
        .map(|object| {
            object
                .keys()
                .filter(|key| key.len() <= 40 && key.bytes().all(|b| b.is_ascii_alphanumeric()))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    println!(
        "    _metadata: backwardLink {}, syncState {}, forwardLink {}; keys [{}]",
        if link("backwardLink").is_some() {
            "yes"
        } else {
            "no"
        },
        if link("syncState").is_some() {
            "yes (not followed)"
        } else {
            "no"
        },
        if link("forwardLink").is_some() {
            "yes"
        } else {
            "no"
        },
        keys.join(", ")
    );
    if let Some(link) = link("backwardLink") {
        println!("    backwardLink shape: {}", url_shape(link));
    }
    for name in ["lastCompleteSegmentStartTime", "lastCompleteSegmentEndTime"] {
        if let Some(ms) = metadata
            .and_then(|metadata| metadata.get(name))
            .and_then(Value::as_i64)
        {
            println!("    {name}: {}", ms_date(ms));
        }
    }

    let arrival_ids: Vec<i64> = messages.iter().filter_map(arrival_ms).collect();
    match range(arrival_ids.iter().copied()) {
        Some((low, high)) => println!(
            "    arrival id: {low} ({}) .. {high} ({}){}",
            ms_date(low),
            ms_date(high),
            match messages.len() - arrival_ids.len() {
                0 => String::new(),
                missing => format!(" ({missing} without a numeric id)"),
            }
        ),
        None => println!("    arrival id: none"),
    }
    print_date_range("composetime", messages, "composetime");
    print_date_range("originalarrivaltime", messages, "originalarrivaltime");

    let mut types: BTreeMap<String, usize> = BTreeMap::new();
    for message in messages {
        *types.entry(type_name(message)).or_default() += 1;
    }
    let deleted = messages
        .iter()
        .filter(|message| message.pointer("/properties/deletetime").is_some())
        .count();
    let types: Vec<String> = types
        .into_iter()
        .map(|(name, count)| format!("{name} x{count}"))
        .collect();
    println!("    messagetype: {}", types.join(", "));
    if deleted > 0 {
        println!("    with properties.deletetime: {deleted}");
    }

    Some(PageFacts {
        arrival_ids,
        backward_link: link("backwardLink").map(str::to_owned),
    })
}

/// The link re-rooted on the app's chat service base, as the app sends its requests there.
fn rebase_link(link: &str, conversations_url: &str) -> Option<String> {
    const MARKER: &str = "/users/ME/conversations/";
    let index = link.find(MARKER)?;
    Some(format!(
        "{conversations_url}/{}",
        &link[index + MARKER.len()..]
    ))
}

#[tokio::main]
async fn main() {
    let conversation_id = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "48:notes".to_owned());
    let region = std::env::var("CHATSVC_REGION").unwrap_or_else(|_| DEFAULT_REGION.to_owned());
    let endpoint = std::env::var("CDP_ENDPOINT").unwrap_or_else(|_| DEFAULT_ENDPOINT.to_owned());
    let session = match Session::connect_with(&endpoint, SessionConfig::for_app()).await {
        Ok(session) => session,
        Err(_) => {
            eprintln!("no browser on the CDP endpoint; start rusty-teams (signed in) first");
            std::process::exit(1);
        }
    };
    let transport = SessionMessageTransport::new(&session);
    let conversations_url =
        format!("https://teams.cloud.microsoft/api/chatsvc/{region}/v1/users/ME/conversations");
    let base = format!("{conversations_url}/{}/messages", encode(&conversation_id));
    println!(
        "# conversation kind {}, region {region}, now {}",
        conversation_kind(&conversation_id),
        ms_date(Utc::now().timestamp_millis())
    );

    println!("\n## 1. app newest page: epochTimeStamp now+60s, BACKWARD, pageSize {APP_PAGE_SIZE}");
    let anchor = Utc::now().timestamp_millis() + NEWEST_ANCHOR_SLACK_MS;
    let epoch_url = |anchor_ms: i64| {
        format!(
            "{base}/epochTimeStamp/{anchor_ms}?pageSize={APP_PAGE_SIZE}&direction=BACKWARD&includeMetadata=true&locationType=Primary"
        )
    };
    let first = probe_page(&transport, "epoch newest", &epoch_url(anchor)).await;

    println!("\n## 2. app older page: epochTimeStamp (oldest arrival id of page 1) - 1, BACKWARD");
    match first
        .as_ref()
        .and_then(|page| page.arrival_ids.iter().min().copied())
    {
        Some(oldest) => {
            probe_page(&transport, "epoch before oldest", &epoch_url(oldest - 1)).await;
        }
        None => println!("  skipped: page 1 has no arrival id"),
    }

    println!(
        "\n## 3. Teams web plain list: messages?view=msnp24Equivalent&pageSize=200&startTime=1, then backwardLink x{MAX_BACKWARD_FOLLOWS}"
    );
    let mut seen: BTreeSet<i64> = BTreeSet::new();
    let mut url = format!("{base}?view=msnp24Equivalent&pageSize=200&startTime=1");
    let mut label = "plain list".to_owned();
    for follow in 0..=MAX_BACKWARD_FOLLOWS {
        let Some(page) = probe_page(&transport, &label, &url).await else {
            break;
        };
        let before = seen.len();
        seen.extend(page.arrival_ids.iter().copied());
        println!(
            "    new distinct arrival ids: {} (total {})",
            seen.len() - before,
            seen.len()
        );
        if follow == MAX_BACKWARD_FOLLOWS {
            break;
        }
        let Some(link) = page.backward_link else {
            println!("  no backwardLink: end of list");
            break;
        };
        let Some(next) = rebase_link(&link, &conversations_url) else {
            println!("  backwardLink has no conversations path; not followed");
            break;
        };
        if next == url {
            println!("  backwardLink points at the same page; stopped");
            break;
        }
        url = next;
        label = format!("backwardLink {}", follow + 1);
    }
    if let Some((low, high)) = range(seen.iter().copied()) {
        println!(
            "  plain list total: {} distinct arrival ids, {} .. {}",
            seen.len(),
            ms_date(low),
            ms_date(high)
        );
    }
}
