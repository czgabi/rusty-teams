use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::*;
use store::{ChatRecord, MessageImportance, Sidebar, Store};

use crate::app_state::{AppState, Selection};
use crate::data;

/// Avatar batches arrive in bursts at startup; their photos are read together after this.
const AVATAR_SETTLE: Duration = Duration::from_millis(50);

#[derive(Default)]
pub struct SidebarLoad {
    running: bool,
    requested_again: bool,
    local_changes: u64,
    changed_avatars: HashSet<String>,
    avatars_running: bool,
}

impl SidebarLoad {
    pub fn local_change(&mut self) {
        self.local_changes += 1;
    }
}

#[derive(Default)]
pub struct Unread {
    pub counts: HashMap<String, u32>,
    pub importance: HashMap<String, MessageImportance>,
}

pub struct LoadedSidebar {
    pub sidebar: Sidebar,
    pub unread: Unread,
}

pub fn unread_of(store: &Store, chats: &[ChatRecord]) -> Unread {
    let (counts, importance) = data::unread_from_store(store, chats);
    Unread { counts, importance }
}

fn load(store: &Store) -> Option<LoadedSidebar> {
    let started = std::time::Instant::now();
    let sidebar = store.sidebar().ok()?;
    let read = started.elapsed();
    let unread = unread_of(store, &sidebar.chats);
    app_base::diagnostics::record_if_slow_with(started.elapsed(), || {
        format!(
            "sidebar load (background) chats={} sidebar {} ms unread {} ms",
            sidebar.chats.len(),
            read.as_millis(),
            (started.elapsed() - read).as_millis()
        )
    });
    Some(LoadedSidebar { sidebar, unread })
}

impl AppState {
    pub fn reload_sidebar_after_sync(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_load.running {
            self.sidebar_load.requested_again = true;
            return;
        }
        self.sidebar_load.running = true;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((store, local_changes)) = this.update(cx, |state, _| {
                    state.sidebar_load.requested_again = false;
                    (state.store.clone(), state.sidebar_load.local_changes)
                }) else {
                    return;
                };
                let loaded = cx.background_spawn(async move { load(&store) }).await;
                let again = this.update(cx, |state, cx| {
                    let stale = state.sidebar_load.local_changes != local_changes;
                    if let Some(loaded) = loaded.filter(|_| !stale) {
                        state.adopt_synced_sidebar(loaded, cx);
                    }
                    let again = state.sidebar_load.requested_again || stale;
                    state.sidebar_load.running = again;
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Photos stored by an avatar fetch batch: read from the store off the UI thread, a burst of
    /// batches together, and shown for the people still waiting for one. Avatars without a
    /// photo stay pending until their request finishes (`request_avatars`).
    pub(crate) fn resolve_changed_avatars(
        &mut self,
        user_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_load.changed_avatars.extend(user_ids);
        if self.sidebar_load.avatars_running {
            return;
        }
        self.sidebar_load.avatars_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AVATAR_SETTLE).await;
                let Ok((store, wanted)) = this.update(cx, |state, _| {
                    let changed = std::mem::take(&mut state.sidebar_load.changed_avatars);
                    let wanted: Vec<String> = changed
                        .into_iter()
                        .filter(|user_id| is_pending(state, user_id))
                        .collect();
                    (state.store.clone(), wanted)
                }) else {
                    return;
                };
                let cached = cx
                    .background_spawn(async move {
                        wanted
                            .into_iter()
                            .filter_map(|user_id| {
                                data::cached_avatar(&store, &user_id)
                                    .map(|avatar| (user_id, avatar))
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let again = this.update(cx, |state, cx| {
                    let mut changed = false;
                    for (user_id, avatar) in cached {
                        if is_pending(state, &user_id) {
                            state.directory.set_avatar(&user_id, avatar);
                            changed = true;
                        }
                    }
                    if changed {
                        cx.emit(crate::app_state::AppEvent::Directory);
                        cx.notify();
                    }
                    let again = !state.sidebar_load.changed_avatars.is_empty();
                    state.sidebar_load.avatars_running = again;
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn adopt_synced_sidebar(&mut self, loaded: LoadedSidebar, cx: &mut Context<Self>) {
        let selected = match &self.selection {
            Some(Selection::Chat(chat_id)) => Some(chat_id.clone()),
            _ => None,
        };
        let is_listed =
            |chats: &[ChatRecord], chat_id: &str| chats.iter().any(|chat| chat.id == chat_id);
        let was_listed = selected
            .as_deref()
            .is_some_and(|chat_id| is_listed(&self.sidebar.chats, chat_id));
        let removed = was_listed
            && selected
                .as_deref()
                .is_some_and(|chat_id| !is_listed(&loaded.sidebar.chats, chat_id));
        let next = selected
            .as_deref()
            .filter(|_| removed)
            .and_then(|chat_id| self.next_chat_after(chat_id));
        self.adopt_loaded_sidebar(loaded, cx);
        self.warm_recent_chats();
        if removed {
            self.leave_removed_selection(next, cx);
        }
    }
}

fn is_pending(state: &AppState, user_id: &str) -> bool {
    matches!(
        state.directory.avatar(user_id),
        Some(data::AvatarState::Pending)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{AppContext, TestAppContext};
    use store::{ChatRecord, Store};
    use teams_core::CoreEvent;

    use crate::app_state::{AppState, Mode, Selection};
    use crate::backend::BackendEvent;

    fn chat(id: &str) -> ChatRecord {
        ChatRecord {
            id: id.into(),
            kind: "group".into(),
            title: id.into(),
            ..Default::default()
        }
    }

    fn listed(app: &gpui_kit::Entity<AppState>, cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            app.read(cx)
                .sidebar
                .chats
                .iter()
                .map(|chat| chat.id.clone())
                .collect()
        })
    }

    fn sidebar_changed(app: &gpui_kit::Entity<AppState>, cx: &mut TestAppContext) {
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.apply(BackendEvent::Core(CoreEvent::SidebarChanged), cx)
            })
        });
    }

    #[gpui_kit::test]
    fn unread_counts_come_from_the_store_before_any_sync(cx: &mut TestAppContext) {
        use chrono::{TimeZone, Utc};
        use store::{MessageImportance, MessageRecord};

        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        store.set_meta("me_user_id", "me").unwrap();
        store
            .upsert_chats(&[ChatRecord {
                unread: true,
                ..chat("unread")
            }])
            .unwrap();
        let message = |id: &str, sender: &str, minute: u32, importance| MessageRecord {
            conversation_id: "unread".into(),
            message_id: id.into(),
            sender_id: Some(sender.into()),
            created_at: Utc.with_ymd_and_hms(2026, 10, 1, 9, minute, 0).unwrap(),
            importance,
            ..MessageRecord::default()
        };
        store
            .upsert_messages(&[
                message("1", "ada", 0, MessageImportance::Normal),
                message("2", "me", 1, MessageImportance::Normal),
                message("3", "ada", 2, MessageImportance::Urgent),
            ])
            .unwrap();
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), Mode::default())));
        cx.update(|cx| {
            let directory = &app.read(cx).directory;
            assert_eq!(directory.unread_counts.get("unread"), Some(&2));
            assert_eq!(
                directory.unread_importance.get("unread"),
                Some(&MessageImportance::Urgent)
            );
        });
    }

    #[gpui_kit::test]
    fn mark_read_shows_at_once_and_writes_in_the_background(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        store
            .upsert_chats(&[ChatRecord {
                unread: true,
                ..chat("unread")
            }])
            .unwrap();
        let mode = Mode {
            demo: true,
            ..Mode::default()
        };
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), mode)));
        let unread_in_memory = |cx: &mut TestAppContext| {
            cx.update(|cx| app.read(cx).sidebar.chats.iter().any(|chat| chat.unread))
        };
        cx.update(|cx| app.update(cx, |state, cx| state.reload_sidebar(cx)));
        assert!(unread_in_memory(cx));
        cx.update(|cx| app.update(cx, |state, cx| state.mark_chat_read("unread", cx)));
        assert!(!unread_in_memory(cx));
        cx.run_until_parked();
        assert!(!unread_in_memory(cx));
        assert!(!store.chat("unread").unwrap().unwrap().unread);
    }

    #[gpui_kit::test]
    fn changed_avatars_resolve_only_the_waiting_people(cx: &mut TestAppContext) {
        use crate::data::AvatarState;

        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        for user_id in ["ada", "bob"] {
            store
                .upsert_avatar(&store::AvatarRecord {
                    user_id: user_id.into(),
                    bytes: None,
                    content_type: String::new(),
                    fetched_at: chrono::Utc::now(),
                })
                .unwrap();
        }
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), Mode::default())));
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state
                    .directory
                    .mark_avatars_pending(&["ada".into(), "bob".into()]);
                state.apply(
                    BackendEvent::Core(CoreEvent::AvatarsChanged {
                        user_ids: vec!["ada".into()],
                    }),
                    cx,
                );
            })
        });
        cx.executor().advance_clock(super::AVATAR_SETTLE);
        cx.run_until_parked();
        cx.update(|cx| {
            let directory = &app.read(cx).directory;
            assert!(matches!(
                directory.avatar("ada"),
                Some(AvatarState::Missing)
            ));
            assert!(matches!(
                directory.avatar("bob"),
                Some(AvatarState::Pending)
            ));
        });
    }

    #[gpui_kit::test]
    fn a_synced_sidebar_loads_in_the_background_and_bursts_load_once_more(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), Mode::default())));
        store.upsert_chats(&[chat("first")]).unwrap();
        sidebar_changed(&app, cx);
        assert!(listed(&app, cx).is_empty());
        store.upsert_chats(&[chat("second")]).unwrap();
        sidebar_changed(&app, cx);
        cx.run_until_parked();
        let mut chats = listed(&app, cx);
        chats.sort();
        assert_eq!(chats, vec!["first".to_owned(), "second".to_owned()]);
    }

    #[gpui_kit::test]
    fn a_selected_chat_gone_after_sync_moves_the_selection_on(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        store.upsert_chats(&[chat("kept"), chat("gone")]).unwrap();
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), Mode::default())));
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.reload_sidebar(cx);
                state.selection = Some(Selection::Chat("gone".into()));
            })
        });
        store.remove_chats(&["gone".to_owned()]).unwrap();
        sidebar_changed(&app, cx);
        cx.run_until_parked();
        let selection = cx.update(|cx| app.read(cx).selection.clone());
        assert_eq!(selection, Some(Selection::Chat("kept".into())));
    }
}
