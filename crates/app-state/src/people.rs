use std::collections::{HashMap, HashSet};

use store::Store;

use crate::app_state::AppState;

/// Everyone the sidebar knows by name, the signed-in user first. The first name for an id wins.
fn known_people(state: &AppState) -> impl Iterator<Item = (&str, &str)> {
    state
        .directory
        .me
        .iter()
        .map(|me| (me.user_id.as_str(), me.display_name.as_str()))
        .chain(
            state
                .sidebar
                .chats
                .iter()
                .flat_map(|chat| chat.members.iter())
                .filter_map(|member| {
                    Some((member.user_id.as_deref()?, member.display_name.as_str()))
                }),
        )
}

pub fn local_names(state: &AppState) -> HashMap<String, String> {
    let mut names: HashMap<String, String> = HashMap::new();
    for (user_id, name) in known_people(state) {
        if !names.contains_key(user_id) {
            names.insert(user_id.to_owned(), name.to_owned());
        }
    }
    names
}

/// Names for `user_ids` only: from the sidebar, then from the cache for the rest.
pub fn resolve_names(state: &AppState, user_ids: &[String]) -> HashMap<String, String> {
    let wanted: HashSet<&str> = user_ids.iter().map(String::as_str).collect();
    let mut names: HashMap<String, String> = HashMap::new();
    for (user_id, name) in known_people(state) {
        if wanted.contains(user_id) && !names.contains_key(user_id) {
            names.insert(user_id.to_owned(), name.to_owned());
        }
    }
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
    use std::sync::Arc;

    use gpui_kit::{AppContext, TestAppContext};
    use store::{ChatRecord, MemberRecord, Store};

    use super::{local_names, resolve_names};
    use crate::app_state::{AppState, Mode};

    fn member(user_id: &str, name: &str) -> MemberRecord {
        MemberRecord {
            user_id: Some(user_id.into()),
            display_name: name.into(),
        }
    }

    #[gpui_kit::test]
    fn resolved_names_are_only_the_asked_ones_and_the_first_name_wins(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        let app = cx.update(|cx| cx.new(|_| AppState::new(store, Mode::default())));
        cx.update(|cx| {
            app.update(cx, |state, _| {
                state.sidebar.chats = vec![
                    ChatRecord {
                        id: "first".into(),
                        members: vec![member("ada", "Ada Example"), member("bob", "Bob Example")],
                        ..Default::default()
                    },
                    ChatRecord {
                        id: "second".into(),
                        members: vec![member("ada", "Ada Renamed"), member("cy", "Cy Example")],
                        ..Default::default()
                    },
                ];
            })
        });
        let (local, resolved) = cx.update(|cx| {
            let state = app.read(cx);
            (
                local_names(state),
                resolve_names(state, &["ada".to_owned(), "cy".to_owned()]),
            )
        });
        assert_eq!(local.len(), 3);
        assert_eq!(local.get("ada").map(String::as_str), Some("Ada Example"));
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved.get("ada").map(String::as_str), Some("Ada Example"));
        assert_eq!(resolved.get("cy").map(String::as_str), Some("Cy Example"));
    }
}
