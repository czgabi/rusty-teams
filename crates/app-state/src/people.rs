use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use store::{ChatRecord, Store};

use crate::app_state::AppState;
use crate::data::Person;

/// Me first, then every chat member, in chat-list order.
fn known_people<'a>(
    me: Option<&'a Person>,
    chats: &'a [ChatRecord],
) -> impl Iterator<Item = (&'a str, &'a str)> {
    me.map(|me| (me.user_id.as_str(), me.display_name.as_str()))
        .into_iter()
        .chain(
            chats
                .iter()
                .flat_map(|chat| chat.members.iter())
                .filter_map(|member| {
                    Some((member.user_id.as_deref()?, member.display_name.as_str()))
                }),
        )
}

pub fn local_names(state: &AppState) -> HashMap<String, String> {
    let mut names: HashMap<String, String> = HashMap::new();
    for (user_id, name) in known_people(state.directory.me.as_ref(), &state.sidebar.chats) {
        names
            .entry(user_id.to_owned())
            .or_insert_with(|| name.to_owned());
    }
    names
}

/// Changes whenever `local_names` can change: hashes the same people without building the map.
pub fn local_names_fingerprint(me: Option<&Person>, chats: &[ChatRecord]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for person in known_people(me, chats) {
        person.hash(&mut hasher);
    }
    hasher.finish()
}

/// Names by user id: the shared map of every locally known person plus the few found for one
/// build, so a build does not copy the shared map.
#[derive(Clone, Default)]
pub struct Names {
    known: Arc<HashMap<String, String>>,
    found: HashMap<String, String>,
}

impl Names {
    pub fn new(known: Arc<HashMap<String, String>>) -> Self {
        Self {
            known,
            found: HashMap::new(),
        }
    }

    pub fn get(&self, user_id: &str) -> Option<&String> {
        self.found.get(user_id).or_else(|| self.known.get(user_id))
    }

    pub fn contains_key(&self, user_id: &str) -> bool {
        self.get(user_id).is_some()
    }

    /// Adds a name unless one is already known.
    pub fn insert_missing(&mut self, user_id: String, name: String) {
        if !self.known.contains_key(&user_id) {
            self.found.entry(user_id).or_insert(name);
        }
    }

    /// Sets a name, replacing a known one.
    pub fn insert(&mut self, user_id: String, name: String) {
        self.found.insert(user_id, name);
    }
}

impl From<HashMap<String, String>> for Names {
    fn from(known: HashMap<String, String>) -> Self {
        Self::new(Arc::new(known))
    }
}

pub fn resolve_names(state: &AppState, user_ids: &[String]) -> HashMap<String, String> {
    let mut names = local_names(state);
    names.retain(|user_id, _| user_ids.contains(user_id));
    let missing: Vec<String> = user_ids
        .iter()
        .filter(|user_id| !names.contains_key(*user_id))
        .cloned()
        .collect();
    names.extend(stored_names(&state.store, &missing));
    names
}

/// Names the cache knows from chat members and sent messages, for people outside the sidebar.
pub fn stored_names(store: &Store, user_ids: &[String]) -> HashMap<String, String> {
    if user_ids.is_empty() {
        return HashMap::new();
    }
    store.display_names(user_ids).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use store::MemberRecord;

    use super::*;

    fn chat(id: &str, members: &[(&str, &str)]) -> ChatRecord {
        ChatRecord {
            id: id.to_owned(),
            members: members
                .iter()
                .map(|(user_id, name)| MemberRecord {
                    user_id: Some((*user_id).to_owned()),
                    display_name: (*name).to_owned(),
                })
                .collect(),
            ..ChatRecord::default()
        }
    }

    #[test]
    fn the_fingerprint_follows_names_only() {
        let me = Person {
            user_id: "me".to_owned(),
            display_name: "Me".to_owned(),
        };
        let chats = vec![chat("c1", &[("a", "Ada")]), chat("c2", &[("b", "Bo")])];
        let base = local_names_fingerprint(Some(&me), &chats);

        let mut unread = chats.clone();
        unread[0].unread = true;
        unread[1].title = "Renamed".to_owned();
        assert_eq!(local_names_fingerprint(Some(&me), &unread), base);

        let mut renamed = chats.clone();
        renamed[1].members[0].display_name = "Bob".to_owned();
        assert_ne!(local_names_fingerprint(Some(&me), &renamed), base);

        let mut joined = chats.clone();
        joined[0].members.push(MemberRecord {
            user_id: Some("c".to_owned()),
            display_name: "Cy".to_owned(),
        });
        assert_ne!(local_names_fingerprint(Some(&me), &joined), base);
        assert_ne!(local_names_fingerprint(None, &chats), base);
    }

    #[test]
    fn found_names_never_replace_known_ones() {
        let mut names = Names::from(HashMap::from([("a".to_owned(), "Ada".to_owned())]));
        names.insert_missing("a".to_owned(), "Stored Ada".to_owned());
        names.insert_missing("b".to_owned(), "Bo".to_owned());
        names.insert_missing("b".to_owned(), "Later Bo".to_owned());
        assert_eq!(names.get("a").map(String::as_str), Some("Ada"));
        assert_eq!(names.get("b").map(String::as_str), Some("Bo"));
        assert!(!names.contains_key("c"));
    }
}
