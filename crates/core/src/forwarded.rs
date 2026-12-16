use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Deserialize;
use store::MessageRecord;

use crate::markdown::escape_html;
use crate::spans::html_to_spans;
use crate::stored::{AttachmentInfo, attachments, push_plain};

pub const FORWARDED_CONTENT_TYPE: &str = "forwardedMessageReference";
pub(crate) const FORWARD_ITEMTYPE: &str = "schema.skype.com/Forward";
pub const FORWARD_LOADING_TEXT: &str = "Loading forwarded message";
pub const FORWARD_UNAVAILABLE_TEXT: &str = "Original message not available";
pub(crate) const FORWARD_LABEL_ELEMENT: &str = "forwardlabel";
/// Chat service thread ids of channel replies end in the id of the post they answer.
const THREAD_MESSAGE_SUFFIX: &str = ";messageid=";

static MENTION_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<at\b[^>]*>").expect("mention tag pattern"));
static FORWARD_LABEL_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)</?{FORWARD_LABEL_ELEMENT}\b[^>]*>")).expect("label tag pattern")
});

/// Message text may hold a label of its own; only the ones `ForwardInfo::html` adds may name a
/// sender and open a conversation.
fn without_labels(html: &str) -> String {
    FORWARD_LABEL_TAG.replace_all(html, "").into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardState {
    Ready,
    /// Cached without its original; the heal fetches it.
    Loading,
    Unavailable,
}

/// The message a forward was made from: in a chain of forwards, the step before, not the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardOrigin {
    pub conversation_id: String,
    /// The channel post a forwarded channel reply belongs to.
    pub root_message_id: Option<String>,
    pub message_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForwardLabel {
    pub sender: Option<String>,
    pub time: Option<String>,
    pub origin: Option<ForwardOrigin>,
}

impl ForwardLabel {
    pub fn text(&self) -> String {
        [self.sender.as_deref(), self.time.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The original message carried by a Graph `forwardedMessageReference` attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardInfo {
    pub state: ForwardState,
    pub attachment_id: Option<String>,
    pub message_id: String,
    pub conversation_id: Option<String>,
    pub sender_id: Option<String>,
    pub sender_name: Option<String>,
    pub sent_at: Option<DateTime<Utc>>,
    pub content_html: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForwardContent {
    original_message_id: Option<String>,
    #[serde(default)]
    original_message_content: String,
    original_conversation_id: Option<String>,
    original_sent_date_time: Option<DateTime<Utc>>,
    original_message_sender: Option<graph::Sender>,
}

impl ForwardInfo {
    pub fn from_attachment(attachment: &AttachmentInfo) -> Option<ForwardInfo> {
        if attachment.content_type.as_deref() != Some(FORWARDED_CONTENT_TYPE) {
            return None;
        }
        let Some(raw) = attachment.content.as_deref() else {
            return Some(ForwardInfo::without_content(attachment));
        };
        let content: ForwardContent = serde_json::from_str(raw).ok()?;
        let sender = content.original_message_sender.as_ref();
        Some(ForwardInfo {
            state: ForwardState::Ready,
            message_id: content
                .original_message_id
                .or_else(|| attachment.id.clone())?,
            attachment_id: attachment.id.clone(),
            conversation_id: content.original_conversation_id,
            sender_id: sender
                .and_then(|sender| sender.user_id())
                .map(str::to_owned),
            sender_name: sender
                .and_then(|sender| sender.display_name())
                .map(str::to_owned),
            sent_at: content.original_sent_date_time,
            content_html: content.original_message_content,
        })
    }

    fn without_content(attachment: &AttachmentInfo) -> ForwardInfo {
        ForwardInfo {
            state: if attachment.unavailable {
                ForwardState::Unavailable
            } else {
                ForwardState::Loading
            },
            attachment_id: attachment.id.clone(),
            message_id: attachment.id.clone().unwrap_or_default(),
            conversation_id: None,
            sender_id: None,
            sender_name: None,
            sent_at: None,
            content_html: String::new(),
        }
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        push_plain(&mut text, &html_to_spans(&self.content_html));
        text.trim().to_owned()
    }

    /// Where this forward was made from. Only this forward's own reference counts: a forward
    /// quoted inside its content belongs to an earlier step of the chain.
    pub fn origin(&self) -> Option<ForwardOrigin> {
        if self.state != ForwardState::Ready {
            return None;
        }
        let thread = self.conversation_id.as_deref()?.trim();
        let message_id = self.message_id.trim();
        if message_id.is_empty() {
            return None;
        }
        let (conversation_id, root_message_id) = match thread.split_once(THREAD_MESSAGE_SUFFIX) {
            Some((channel, root)) => (channel, Some(root.trim()).filter(|root| !root.is_empty())),
            None => (thread, None),
        };
        (!conversation_id.is_empty()).then(|| ForwardOrigin {
            conversation_id: conversation_id.to_owned(),
            root_message_id: root_message_id.map(str::to_owned),
            message_id: message_id.to_owned(),
        })
    }

    pub fn html(&self, header: &ForwardHeader) -> String {
        let mut label = format!("<{FORWARD_LABEL_ELEMENT}");
        let mut attribute = |name: &str, value: Option<&str>| {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                label.push_str(&format!(" {name}=\"{}\"", escape_html(value)));
            }
        };
        attribute(
            "sender",
            header.sender.as_deref().or(self.sender_name.as_deref()),
        );
        attribute("time", header.time.as_deref());
        let origin = self.origin();
        attribute(
            "conversation",
            origin
                .as_ref()
                .map(|origin| origin.conversation_id.as_str()),
        );
        attribute(
            "root",
            origin
                .as_ref()
                .and_then(|origin| origin.root_message_id.as_deref()),
        );
        attribute(
            "message",
            origin.as_ref().map(|origin| origin.message_id.as_str()),
        );
        label.push_str(&format!("></{FORWARD_LABEL_ELEMENT}>"));
        let content = match self.state {
            ForwardState::Ready => MENTION_ID
                .replace_all(&without_labels(&self.content_html), "<at>")
                .into_owned(),
            ForwardState::Loading => format!(
                "<p><em>{}</em></p>",
                escape_html(header.loading.as_deref().unwrap_or(FORWARD_LOADING_TEXT))
            ),
            ForwardState::Unavailable => format!(
                "<p><em>{}</em></p>",
                escape_html(
                    header
                        .unavailable
                        .as_deref()
                        .unwrap_or(FORWARD_UNAVAILABLE_TEXT)
                )
            ),
        };
        format!(
            "<blockquote itemscope=\"\" itemtype=\"http://{FORWARD_ITEMTYPE}\" itemid=\"{}\">{label}{content}</blockquote>",
            escape_html(&self.message_id),
        )
    }
}

/// What the forward quote names above the original: sender display name and sent time label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForwardHeader {
    pub sender: Option<String>,
    pub time: Option<String>,
    pub loading: Option<String>,
    pub unavailable: Option<String>,
}

pub fn forwards(record: &MessageRecord) -> Vec<ForwardInfo> {
    if record.deleted || !record.attachments_json.contains(FORWARDED_CONTENT_TYPE) {
        return Vec::new();
    }
    attachments(record)
        .iter()
        .filter_map(ForwardInfo::from_attachment)
        .collect()
}

pub fn forwarded_texts(record: &MessageRecord) -> Vec<String> {
    forwards(record)
        .iter()
        .map(ForwardInfo::text)
        .filter(|text| !text.is_empty())
        .collect()
}

pub fn is_forwarded(record: &MessageRecord) -> bool {
    !record.deleted && (record.body_html.contains(FORWARD_ITEMTYPE) || !forwards(record).is_empty())
}

fn is_stale_forward(attachment: &AttachmentInfo) -> bool {
    attachment.content_type.as_deref() == Some(FORWARDED_CONTENT_TYPE)
        && attachment.content.is_none()
        && !attachment.unavailable
}

/// A forward attachment cached before its content was kept, and not given up on.
pub(crate) fn lacks_forward_content(record: &MessageRecord) -> bool {
    attachments(record).iter().any(is_stale_forward)
}

/// `record` with each stale forward marked as unavailable, so it is not fetched again.
pub(crate) fn mark_forwards_unavailable(record: &MessageRecord) -> Option<MessageRecord> {
    let mut stored = attachments(record);
    let mut changed = false;
    for attachment in stored
        .iter_mut()
        .filter(|attachment| is_stale_forward(attachment))
    {
        attachment.unavailable = true;
        changed = true;
    }
    let attachments_json = serde_json::to_string(&stored).ok()?;
    changed.then(|| MessageRecord {
        attachments_json,
        ..record.clone()
    })
}

/// `html` with each forward's `<attachment id>` tag replaced by its forward blockquote; a forward without a tag goes last.
pub(crate) fn inline_forwards(
    record: &MessageRecord,
    html: String,
    header: &dyn Fn(&ForwardInfo) -> ForwardHeader,
) -> String {
    let mut html = without_labels(&html);
    for forward in forwards(record) {
        let block = forward.html(&header(&forward));
        let tag = forward
            .attachment_id
            .as_deref()
            .map(|id| format!("<attachment id=\"{id}\"></attachment>"))
            .filter(|tag| html.contains(tag));
        match tag {
            Some(tag) => html = html.replacen(&tag, &block, 1),
            None => html.push_str(&block),
        }
    }
    html
}

pub fn no_forward_header(_: &ForwardInfo) -> ForwardHeader {
    ForwardHeader::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::message_record;
    use crate::spans::Span;
    use crate::stored::{copy_text, edit_preserved, linked_message_spans_with, readable_text};

    const CHAT_ID: &str = "19:11111111-1111-4111-8111-111111111111_22222222-2222-4222-8222-222222222222@unq.gbl.spaces";
    const ORIGINAL_SENDER_ID: &str = "33333333-3333-4333-8333-333333333333";
    const ORIGINAL_TEXT: &str = "Keep it short and make sure everyone gets the key part";

    fn forwarded_record() -> MessageRecord {
        let message: graph::Message =
            serde_json::from_str(include_str!("../tests/fixtures/forwarded_message.json")).unwrap();
        message_record(CHAT_ID, &message).unwrap()
    }

    fn plain(spans: &[Span]) -> String {
        let mut text = String::new();
        push_plain(&mut text, spans);
        text
    }

    #[test]
    fn a_graph_forward_keeps_the_original_message() {
        let record = forwarded_record();
        assert!(is_forwarded(&record));
        let found = forwards(&record);
        assert_eq!(found.len(), 1);
        let forward = &found[0];
        assert_eq!(forward.message_id, "1792149081221");
        assert_eq!(forward.attachment_id.as_deref(), Some("1792149081221"));
        assert_eq!(forward.sender_id.as_deref(), Some(ORIGINAL_SENDER_ID));
        assert_eq!(forward.sender_name, None);
        assert_eq!(
            forward.conversation_id.as_deref(),
            Some("19:5555555555554555a5555555555555aa@thread.v2")
        );
        assert_eq!(
            forward.sent_at,
            Some("2026-10-16T11:11:21.221Z".parse().unwrap())
        );
        assert!(forward.text().starts_with(ORIGINAL_TEXT));
    }

    #[test]
    fn the_forward_replaces_its_attachment_tag_with_a_quote_naming_the_original_sender() {
        let record = forwarded_record();
        let spans = linked_message_spans_with(&record, &|_| None, &|forward| ForwardHeader {
            sender: (forward.sender_id.as_deref() == Some(ORIGINAL_SENDER_ID))
                .then(|| "Ada Original".to_owned()),
            time: Some("13:11".to_owned()),
            ..ForwardHeader::default()
        });
        let [Span::BlockQuote(children)] = spans.as_slice() else {
            panic!("expected one forward blockquote, got {spans:?}");
        };
        let text = plain(children);
        assert!(text.starts_with("Ada Original 13:11"), "{text}");
        assert!(text.contains(ORIGINAL_TEXT), "{text}");
    }

    #[test]
    fn the_forwarded_text_is_copied_but_not_part_of_the_own_text() {
        let record = forwarded_record();
        assert_eq!(readable_text(&record), "");
        assert!(copy_text(&record).starts_with(ORIGINAL_TEXT));
        assert_eq!(forwarded_texts(&record).len(), 1);
    }

    #[test]
    fn an_edit_keeps_the_forward_attachment() {
        let preserved = edit_preserved(&forwarded_record());
        assert_eq!(preserved.kept.len(), 1);
        assert_eq!(
            preserved.kept[0].content_type.as_deref(),
            Some(FORWARDED_CONTENT_TYPE)
        );
    }

    #[test]
    fn a_mention_inside_the_forward_does_not_borrow_the_forwarders_mention() {
        let mut record = forwarded_record();
        record.body_html = format!(r#"<p><at id="0">Bob Sample</at></p>{}"#, record.body_html);
        record.attachments_json = record
            .attachments_json
            .replace("<p>Keep", r#"<p><at id=\\\"0\\\">Cleo Other</at> Keep"#);
        record.mentions_json = r#"[{"user_id":"user-bob","name":"Bob Sample","id":0}]"#.to_owned();
        assert!(forwards(&record)[0].content_html.contains("Cleo Other"));
        let spans = linked_message_spans_with(&record, &|_| None, &no_forward_header);
        let mut mentions = Vec::new();
        collect_mentions(&spans, &mut mentions);
        assert_eq!(
            mentions,
            [
                (
                    "Bob Sample".to_owned(),
                    Some("teams-profile:user-bob".to_owned())
                ),
                ("Cleo Other".to_owned(), None),
            ]
        );
    }

    fn collect_mentions(spans: &[Span], found: &mut Vec<(String, Option<String>)>) {
        for span in spans {
            match span {
                Span::Mention { name, id } => found.push((name.clone(), id.clone())),
                Span::BlockQuote(children) | Span::Bold(children) => {
                    collect_mentions(children, found);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn a_forward_cached_without_its_content_needs_a_refetch() {
        let mut record = forwarded_record();
        assert!(!lacks_forward_content(&record));
        record.attachments_json = r#"[{"content_type":"forwardedMessageReference","name":null,"url":null,"text":null,"size":null,"quote":null,"id":"1792149081221","content":null}]"#.to_owned();
        assert!(lacks_forward_content(&record));
        let found = forwards(&record);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].state, ForwardState::Loading);
        assert!(forwarded_texts(&record).is_empty());
    }

    fn quote_text(record: &MessageRecord) -> String {
        let spans = linked_message_spans_with(record, &|_| None, &no_forward_header);
        let [Span::BlockQuote(children)] = spans.as_slice() else {
            panic!("expected one forward blockquote, got {spans:?}");
        };
        plain(children)
    }

    #[test]
    fn a_forward_without_content_shows_a_loading_line_until_it_is_given_up() {
        let mut record = forwarded_record();
        record.attachments_json = r#"[{"content_type":"forwardedMessageReference","name":null,"url":null,"text":null,"size":null,"quote":null,"id":"1792149081221","content":null}]"#.to_owned();
        assert!(is_forwarded(&record));
        assert_eq!(quote_text(&record).trim(), FORWARD_LOADING_TEXT);

        let given_up = mark_forwards_unavailable(&record).unwrap();
        assert!(!lacks_forward_content(&given_up));
        assert_eq!(forwards(&given_up)[0].state, ForwardState::Unavailable);
        assert_eq!(quote_text(&given_up).trim(), FORWARD_UNAVAILABLE_TEXT);
        assert!(mark_forwards_unavailable(&given_up).is_none());
        assert!(edit_preserved(&given_up).kept.is_empty());
    }

    #[test]
    fn a_forwarded_video_clip_shows_its_thumbnail_and_plays_the_clip() {
        const CLIP: &str = "https://eu-api.asm.skype.com/v1/objects/0-weu-d19-abc/views/video";
        let mut record = forwarded_record();
        let content = serde_json::json!({
            "originalMessageId": "1792149081221",
            "originalMessageContent": format!(
                r#"<p><video src="{CLIP}" itemtype="http://schema.skype.com/AMSVideo" width="720" height="1280"></video></p>"#
            ),
        });
        record.attachments_json = serde_json::json!([{
            "content_type": FORWARDED_CONTENT_TYPE,
            "id": "1792149081221",
            "content": content.to_string(),
        }])
        .to_string();
        let found = crate::stored::images(&record);
        let [clip] = found.as_slice() else {
            panic!("expected the clip thumbnail, got {found:?}");
        };
        assert_eq!((clip.width, clip.height), (Some(720), Some(1280)));
        assert_eq!(clip.video_url().as_deref(), Some(CLIP));
        let spans = linked_message_spans_with(&record, &|_| None, &no_forward_header);
        let [Span::BlockQuote(children)] = spans.as_slice() else {
            panic!("expected one forward blockquote, got {spans:?}");
        };
        assert!(children.contains(&Span::Image {
            hosted_content_url: clip.url.clone()
        }));
    }

    const PREVIOUS_CHAT: &str = "19:66666666666646668666666666666666@thread.v2";
    const FIRST_MESSAGE_ID: &str = "1792000000000";

    fn label_of(record: &MessageRecord) -> ForwardLabel {
        let spans = linked_message_spans_with(record, &|_| None, &|_| ForwardHeader {
            sender: Some("Ada Original".to_owned()),
            time: Some("13:11".to_owned()),
            ..ForwardHeader::default()
        });
        let [Span::BlockQuote(children)] = spans.as_slice() else {
            panic!("expected one forward blockquote, got {spans:?}");
        };
        let Some(Span::ForwardLabel(label)) = children.first() else {
            panic!("expected the label first, got {children:?}");
        };
        (**label).clone()
    }

    #[test]
    fn a_forward_points_at_the_message_it_was_forwarded_from() {
        let record = forwarded_record();
        let expected = ForwardOrigin {
            conversation_id: "19:5555555555554555a5555555555555aa@thread.v2".to_owned(),
            root_message_id: None,
            message_id: "1792149081221".to_owned(),
        };
        assert_eq!(forwards(&record)[0].origin(), Some(expected.clone()));
        let label = label_of(&record);
        assert_eq!(label.origin, Some(expected));
        assert_eq!(label.sender.as_deref(), Some("Ada Original"));
        assert_eq!(label.time.as_deref(), Some("13:11"));
    }

    #[test]
    fn a_forward_of_a_forward_points_one_step_back_not_to_the_first_message() {
        let mut record = forwarded_record();
        let content = serde_json::json!({
            "originalMessageId": "1792149081221",
            "originalMessageContent": format!(
                r#"<p>see below</p><blockquote itemscope="" itemtype="http://schema.skype.com/Forward" itemid="{FIRST_MESSAGE_ID}"><p>{ORIGINAL_TEXT}</p></blockquote>"#
            ),
            "originalConversationId": PREVIOUS_CHAT,
        });
        record.attachments_json = serde_json::json!([{
            "content_type": FORWARDED_CONTENT_TYPE,
            "id": "1792149081221",
            "content": content.to_string(),
        }])
        .to_string();
        let found = forwards(&record);
        assert_eq!(found.len(), 1);
        let origin = found[0].origin().unwrap();
        assert_eq!(origin.conversation_id, PREVIOUS_CHAT);
        assert_eq!(origin.message_id, "1792149081221");
        assert_eq!(label_of(&record).origin, Some(origin));

        let spans = linked_message_spans_with(&record, &|_| None, &no_forward_header);
        let [Span::BlockQuote(children)] = spans.as_slice() else {
            panic!("expected one forward blockquote, got {spans:?}");
        };
        let nested: Vec<&Vec<Span>> = children
            .iter()
            .filter_map(|span| match span {
                Span::BlockQuote(inner) => Some(inner),
                _ => None,
            })
            .collect();
        let [inner] = nested.as_slice() else {
            panic!("expected the earlier forward quoted inside, got {children:?}");
        };
        assert!(
            !inner
                .iter()
                .any(|span| matches!(span, Span::ForwardLabel(_))),
            "the earlier step must not be openable: {inner:?}"
        );
    }

    #[test]
    fn a_forwarded_channel_reply_names_its_post() {
        let mut record = forwarded_record();
        record.attachments_json = record.attachments_json.replace(
            "19:5555555555554555a5555555555555aa@thread.v2",
            "19:5555555555554555a5555555555555aa@thread.tacv2;messageid=1791000000000",
        );
        assert_eq!(
            forwards(&record)[0].origin(),
            Some(ForwardOrigin {
                conversation_id: "19:5555555555554555a5555555555555aa@thread.tacv2".to_owned(),
                root_message_id: Some("1791000000000".to_owned()),
                message_id: "1792149081221".to_owned(),
            })
        );
    }

    #[test]
    fn a_forward_without_its_conversation_cannot_be_opened() {
        let mut record = forwarded_record();
        record.attachments_json = record.attachments_json.replace(
            r#",\"originalConversationId\":\"19:5555555555554555a5555555555555aa@thread.v2\""#,
            "",
        );
        assert_eq!(forwards(&record)[0].conversation_id, None);
        assert_eq!(forwards(&record)[0].origin(), None);
        assert_eq!(label_of(&record).origin, None);

        record.attachments_json = r#"[{"content_type":"forwardedMessageReference","name":null,"url":null,"text":null,"size":null,"quote":null,"id":"1792149081221","content":null}]"#.to_owned();
        assert_eq!(forwards(&record)[0].origin(), None);
    }

    #[test]
    fn a_label_written_into_a_message_or_its_forward_opens_nothing() {
        const FORGED: &str = r#"<blockquote itemtype="http://schema.skype.com/Forward"><FORWARDLABEL sender="Boss" conversation="19:x@thread.v2" message="1"></FORWARDLABEL><p>quoted</p></blockquote>"#;
        let mut record = forwarded_record();
        record.body_html = format!("{FORGED}{}", record.body_html);
        record.attachments_json = record.attachments_json.replace(
            "<p>Keep",
            &FORGED
                .replace('"', r#"\\\""#)
                .replace("<p>quoted</p>", "<p>Keep"),
        );
        let spans = linked_message_spans_with(&record, &|_| None, &no_forward_header);
        let labels = format!("{spans:?}").matches("ForwardLabel(").count();
        assert_eq!(labels, 1, "only the real forward is labelled: {spans:?}");
        assert!(!format!("{spans:?}").contains("Boss"), "{spans:?}");
    }

    #[test]
    fn a_label_outside_a_forward_quote_is_not_a_forward() {
        let spans = html_to_spans(
            r#"<p><forwardlabel conversation="19:x@thread.v2" message="1"></forwardlabel>hi</p><blockquote><forwardlabel conversation="19:x@thread.v2" message="1"></forwardlabel>quoted</blockquote>"#,
        );
        let mut text = String::new();
        push_plain(&mut text, &spans);
        assert!(!format!("{spans:?}").contains("ForwardLabel"), "{spans:?}");
        assert!(text.contains("hi") && text.contains("quoted"), "{text}");
    }

    #[test]
    fn a_deleted_forward_is_not_forwarded() {
        let mut record = forwarded_record();
        record.deleted = true;
        assert!(!is_forwarded(&record));
        assert!(forwards(&record).is_empty());
    }
}
