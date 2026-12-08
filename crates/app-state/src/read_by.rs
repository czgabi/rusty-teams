use chrono::{DateTime, Utc};
use store::{ChatRecord, MemberRecord};
use teams_core::ReceiptState;

use crate::reaction_model::UNKNOWN_REACTOR;

const MEETING_KIND: &str = "meeting";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadByPerson {
    pub user_id: Option<String>,
    pub name: String,
    pub at: Option<DateTime<Utc>>,
}

/// Who read an own message, oldest read first, and the other members who have not, by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadBy {
    pub read: Vec<ReadByPerson>,
    pub unread: Vec<ReadByPerson>,
}

fn bare(user_id: &str) -> &str {
    user_id.rsplit(':').next().unwrap_or(user_id)
}

fn same_user(left: &str, right: &str) -> bool {
    bare(left).eq_ignore_ascii_case(bare(right))
}

fn shown_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        UNKNOWN_REACTOR.to_owned()
    } else {
        name.to_owned()
    }
}

/// 1:1 and group chats only: meeting chats only say "Sent", channels and unknown receipts have no list.
/// Members who left are no longer in `chat.members`, so they show in neither list.
pub fn read_by(state: &ReceiptState, chat: &ChatRecord, my_user_id: &str) -> Option<ReadBy> {
    if chat.kind.eq_ignore_ascii_case(MEETING_KIND) {
        return None;
    }
    let readers = match state {
        ReceiptState::Unknown => return None,
        ReceiptState::Sent => &[][..],
        ReceiptState::Read { readers, .. } => readers.as_slice(),
    };
    let read: Vec<ReadByPerson> = readers
        .iter()
        .map(|reader| ReadByPerson {
            user_id: Some(reader.user_id.clone()).filter(|id| !id.is_empty()),
            name: shown_name(&reader.name),
            at: Some(reader.at),
        })
        .collect();
    let mut seen: Vec<&str> = Vec::new();
    let mut unread: Vec<ReadByPerson> = chat
        .members
        .iter()
        .filter(|member| {
            let Some(user_id) = member.user_id.as_deref() else {
                return true;
            };
            let other = !same_user(user_id, my_user_id)
                && !readers
                    .iter()
                    .any(|reader| same_user(&reader.user_id, user_id))
                && !seen.iter().any(|known| same_user(known, user_id));
            seen.push(user_id);
            other
        })
        .map(|member: &MemberRecord| ReadByPerson {
            user_id: member.user_id.clone(),
            name: shown_name(&member.display_name),
            at: None,
        })
        .collect();
    unread.sort_by(|left, right| left.name.cmp(&right.name));
    Some(ReadBy { read, unread })
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn reader(user_id: &str, name: &str, minute: i64) -> ReceiptReader {
        ReceiptReader {
            user_id: user_id.into(),
            name: name.into(),
            at: DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute),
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
                member("cy", "Cy"),
            ],
        );
        let state = ReceiptState::Read {
            readers: vec![reader("bea", "Bea", 1), reader("ghost", "", 2)],
            total_others: 3,
        };
        let lists = read_by(&state, &group, "ME").unwrap();
        assert_eq!(names(&lists.read), ["Bea", "Unknown"]);
        assert_eq!(names(&lists.unread), ["Ada", "Cy"]);
        assert!(lists.read[0].at.is_some());
    }

    #[test]
    fn sent_lists_everyone_else_as_not_read() {
        let pair = chat("oneOnOne", vec![member("me", "Me"), member("ada", "")]);
        let lists = read_by(&ReceiptState::Sent, &pair, "me").unwrap();
        assert!(lists.read.is_empty());
        assert_eq!(names(&lists.unread), ["Unknown"]);
    }

    #[test]
    fn one_other_member_who_read_leaves_nobody_unread() {
        let pair = chat("oneOnOne", vec![member("me", "Me"), member("ada", "Ada")]);
        let state = ReceiptState::Read {
            readers: vec![reader("ada", "Ada", 1)],
            total_others: 1,
        };
        let lists = read_by(&state, &pair, "me").unwrap();
        assert_eq!(names(&lists.read), ["Ada"]);
        assert!(lists.unread.is_empty());
    }

    #[test]
    fn meeting_chats_and_unknown_receipts_have_no_list() {
        let members = vec![member("me", "Me"), member("ada", "Ada")];
        assert_eq!(
            read_by(&ReceiptState::Sent, &chat("meeting", members.clone()), "me"),
            None
        );
        assert_eq!(
            read_by(&ReceiptState::Unknown, &chat("group", members), "me"),
            None
        );
    }
}
