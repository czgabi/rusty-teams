use std::collections::HashSet;

use chrono::{DateTime, Utc};
use store::ChatRecord;
use teams_core::{MEETING_CHAT_KIND, ReceiptState, same_user};

use crate::reaction_model::UNKNOWN_REACTOR;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadByPerson {
    pub user_id: Option<String>,
    pub name: String,
    /// Only where it is the time this message was read, see [`read_by`].
    pub at: Option<DateTime<Utc>>,
}

/// Who read an own message and the other members who have not, both by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadBy {
    pub read: Vec<ReadByPerson>,
    pub unread: Vec<ReadByPerson>,
}

fn shown_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        UNKNOWN_REACTOR.to_owned()
    } else {
        name.to_owned()
    }
}

/// 1:1 and group chats with someone besides me; meeting chats only say "Sent", channels have no chat record.
pub fn lists_readers(chat: &ChatRecord, my_user_id: &str) -> bool {
    !chat.kind.eq_ignore_ascii_case(MEETING_CHAT_KIND)
        && chat.members.iter().any(|member| {
            member
                .user_id
                .as_deref()
                .is_none_or(|user_id| !same_user(user_id, my_user_id))
        })
}

/// Whether an own message has a "Read by" list. Cheap, for every row; the lists are built when one opens.
pub fn has_read_by(state: &ReceiptState, lists_readers: bool) -> bool {
    lists_readers && !matches!(state, ReceiptState::Unknown)
}

/// The lists of one own message. A horizon's time is when it last moved, so a reader shows a time only while this is
/// the newest own message they read: their horizon is before `next_own_at`, the creation time of the next own
/// message (`DateTime::<Utc>::MAX_UTC` when there is none). `None` shows no times. The engine already dropped readers
/// who left the chat and gives no receipts above Teams' member limit.
pub fn read_by(
    state: &ReceiptState,
    chat: &ChatRecord,
    my_user_id: &str,
    next_own_at: Option<DateTime<Utc>>,
) -> Option<ReadBy> {
    if !lists_readers(chat, my_user_id) {
        return None;
    }
    let readers = match state {
        ReceiptState::Unknown => return None,
        ReceiptState::Sent => &[][..],
        ReceiptState::Read { readers, .. } => readers.as_slice(),
    };
    let mut read: Vec<ReadByPerson> = readers
        .iter()
        .map(|reader| ReadByPerson {
            user_id: Some(reader.user_id.clone()).filter(|id| !id.is_empty()),
            name: shown_name(&reader.name),
            at: next_own_at
                .filter(|next| reader.read_until < *next)
                .map(|_| reader.at),
        })
        .collect();
    let mut listed: HashSet<String> = readers
        .iter()
        .map(|reader| reader.user_id.to_ascii_lowercase())
        .collect();
    listed.insert(my_user_id.to_ascii_lowercase());
    let mut unread: Vec<ReadByPerson> = chat
        .members
        .iter()
        .filter(|member| {
            member
                .user_id
                .as_deref()
                .is_none_or(|user_id| listed.insert(user_id.to_ascii_lowercase()))
        })
        .map(|member| ReadByPerson {
            user_id: member.user_id.clone(),
            name: shown_name(&member.display_name),
            at: None,
        })
        .collect();
    read.sort_by(|left, right| left.name.cmp(&right.name));
    unread.sort_by(|left, right| left.name.cmp(&right.name));
    Some(ReadBy { read, unread })
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::MemberRecord;
    use teams_core::ReceiptReader;

    fn member(user_id: &str, name: &str) -> MemberRecord {
        MemberRecord {
            user_id: Some(user_id.to_owned()),
            display_name: name.to_owned(),
        }
    }

    fn chat(kind: &str, members: Vec<MemberRecord>) -> ChatRecord {
        ChatRecord {
            id: "c".into(),
            kind: kind.into(),
            members,
            ..Default::default()
        }
    }

    fn minute(minute: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute)
    }

    fn reader(user_id: &str, name: &str, read_until: i64) -> ReceiptReader {
        ReceiptReader {
            user_id: user_id.into(),
            name: name.into(),
            at: minute(read_until + 1),
            read_until: minute(read_until),
        }
    }

    fn names(people: &[ReadByPerson]) -> Vec<&str> {
        people.iter().map(|person| person.name.as_str()).collect()
    }

    #[test]
    fn group_lists_readers_and_the_members_who_have_not_read() {
        let group = chat(
            "group",
            vec![
                member("me", "Me"),
                member("ada", "Ada"),
                member("bea", "Bea"),
                member("cy", "Cy"),
                member("CY", "Cy"),
                member("dan", ""),
            ],
        );
        let state = ReceiptState::Read {
            readers: vec![reader("dan", "", 1), reader("bea", "Bea", 2)],
            total_others: 4,
        };
        let lists = read_by(&state, &group, "ME", Some(DateTime::<Utc>::MAX_UTC)).unwrap();
        assert_eq!(names(&lists.read), ["Bea", "Unknown"]);
        assert_eq!(names(&lists.unread), ["Ada", "Cy"]);
        assert_eq!(lists.read[0].at, Some(minute(3)));
    }

    #[test]
    fn a_reader_past_a_newer_own_message_shows_no_time() {
        let group = chat(
            "group",
            vec![
                member("me", "Me"),
                member("ada", "Ada"),
                member("bea", "Bea"),
            ],
        );
        let state = ReceiptState::Read {
            readers: vec![reader("ada", "Ada", 4), reader("bea", "Bea", 9)],
            total_others: 2,
        };
        let lists = read_by(&state, &group, "me", Some(minute(5))).unwrap();
        assert_eq!(lists.read[0].at, Some(minute(5)));
        assert_eq!(lists.read[1].at, None);
        let unsure = read_by(&state, &group, "me", None).unwrap();
        assert!(unsure.read.iter().all(|person| person.at.is_none()));
    }

    #[test]
    fn sent_lists_everyone_else_as_not_read() {
        let pair = chat("oneOnOne", vec![member("me", "Me"), member("ada", "")]);
        let lists = read_by(&ReceiptState::Sent, &pair, "me", None).unwrap();
        assert!(lists.read.is_empty());
        assert_eq!(names(&lists.unread), ["Unknown"]);
    }

    #[test]
    fn meeting_chats_unknown_receipts_and_lone_chats_have_no_list() {
        let members = vec![member("me", "Me"), member("ada", "Ada")];
        let meeting = chat("meeting", members.clone());
        assert_eq!(read_by(&ReceiptState::Sent, &meeting, "me", None), None);
        assert!(!has_read_by(
            &ReceiptState::Sent,
            lists_readers(&meeting, "me")
        ));
        let group = chat("group", members);
        assert_eq!(read_by(&ReceiptState::Unknown, &group, "me", None), None);
        assert!(!has_read_by(
            &ReceiptState::Unknown,
            lists_readers(&group, "me")
        ));
        assert!(has_read_by(
            &ReceiptState::Sent,
            lists_readers(&group, "me")
        ));
        assert!(!lists_readers(
            &chat("group", vec![member("me", "Me")]),
            "me"
        ));
    }
}
