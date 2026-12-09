//! Where the user was in this org: the rail tab, the open chat or channel, the thread open in it
//! and the conversation each of the chat and teams lists showed last. An org switch restarts the
//! app (ADR 0017), so the view is saved when the process leaves (switch or quit) and the next start
//! of the org returns to it, unless the user picked "Start fresh" (app-wide, ADR 0034). Drafts are
//! kept per conversation anyway (`store::drafts`).
//!
//! The view lives in the org's own cache, which already belongs to one account and one tenant. It
//! also names the user and the tenant it was saved for, and a view saved for another user or
//! tenant is never applied.
use std::path::Path;

use app_base::app_settings::AppSettings;
use gpui_kit::Context;
use serde::{Deserialize, Serialize};

use crate::app_state::{AppState, Selection, selection_for};

const LAST_VIEW_KEY: &str = "ui.last_view";
/// The setting in demo and `--database` runs, which have no app settings file.
const META_RETURN_TO_LAST_VIEW: &str = "ui.return_to_last_view";
const USER_ID_KEY: &str = "me_user_id";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewTab {
    Activity,
    #[default]
    Chats,
    Channels,
    Calendar,
    Calls,
    Agents,
}

/// What the main window shows, kept current while it runs and saved by
/// [`AppState::save_last_view`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShownView {
    pub tab: ViewTab,
    /// The chat and the channel each list showed last.
    pub chat: Option<String>,
    pub channel: Option<String>,
    /// Conversation and root message of the thread open in the main window.
    pub thread: Option<(String, String)>,
}

impl ShownView {
    pub fn remember(&mut self, selection: &Selection) {
        match selection {
            Selection::Chat(id) => self.chat = Some(id.clone()),
            Selection::Channel(id) => self.channel = Some(id.clone()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SavedView {
    user_id: String,
    /// The guest tenant; `None` is the home org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tenant: Option<String>,
    #[serde(default)]
    tab: ViewTab,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
}

/// A saved view checked against this start's cached lists: what is gone is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoredView {
    pub tab: ViewTab,
    pub selection: Option<Selection>,
    pub chat: Option<String>,
    pub channel: Option<String>,
    /// Root message of the thread to open in the restored channel.
    pub thread: Option<String>,
}

fn saved_view(
    shown: &ShownView,
    selection: Option<&Selection>,
    user_id: String,
    tenant: Option<String>,
) -> SavedView {
    let mut remembered = shown.clone();
    if let Some(selection) = selection {
        remembered.remember(selection);
    }
    let thread = match (selection, &shown.thread) {
        (Some(Selection::Channel(channel)), Some((thread_channel, root)))
            if channel == thread_channel =>
        {
            Some(root.clone())
        }
        _ => None,
    };
    SavedView {
        user_id,
        tenant,
        tab: shown.tab,
        open: selection.map(|selection| selection.conversation_id().to_owned()),
        chat: remembered.chat,
        channel: remembered.channel,
        thread,
    }
}

/// `find` names the chat or channel of an id in the cached lists, `thread_cached` whether a
/// thread's root message is cached. The calendar shows no conversation, so it opens none: the
/// chat and teams lists still get theirs back when the user goes there.
fn restore(
    saved: SavedView,
    user_id: &str,
    tenant: Option<&str>,
    find: impl Fn(&str) -> Option<Selection>,
    thread_cached: impl Fn(&str, &str) -> bool,
) -> Option<RestoredView> {
    if saved.user_id.is_empty() || saved.user_id != user_id || saved.tenant.as_deref() != tenant {
        return None;
    }
    let selection = match saved.tab {
        ViewTab::Calendar => None,
        _ => saved.open.as_deref().and_then(&find),
    };
    let chat = saved
        .chat
        .filter(|id| matches!(find(id), Some(Selection::Chat(_))));
    let channel = saved
        .channel
        .filter(|id| matches!(find(id), Some(Selection::Channel(_))));
    let thread = match &selection {
        Some(Selection::Channel(channel)) => {
            saved.thread.filter(|root| thread_cached(channel, root))
        }
        _ => None,
    };
    Some(RestoredView {
        tab: saved.tab,
        selection,
        chat,
        channel,
        thread,
    })
}

/// "Return to where I left off" (the default) or "Start fresh". App-wide (ADR 0034); without the
/// file (demo, `--database`) the cache keeps it.
pub fn stored_return_to_last_view(store: &store::Store, app_wide: Option<&Path>) -> bool {
    match app_wide {
        Some(path) => AppSettings::load(path).return_to_last_view.unwrap_or(true),
        None => store
            .meta(META_RETURN_TO_LAST_VIEW)
            .ok()
            .flatten()
            .is_none_or(|text| text != "false"),
    }
}

impl AppState {
    /// Saves where the main window is for the next start of this org. Demo runs keep nothing.
    pub fn save_last_view(&self) {
        if self.mode.demo {
            return;
        }
        let Some(user_id) = self
            .store
            .meta(USER_ID_KEY)
            .ok()
            .flatten()
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let tenant = self.orgs.active_guest().map(|org| org.id.clone());
        let saved = saved_view(&self.shown_view, self.selection.as_ref(), user_id, tenant);
        let saved = serde_json::to_string(&saved).map_err(|error| error.to_string());
        if let Err(error) = saved.and_then(|text| {
            self.store
                .set_meta(LAST_VIEW_KEY, &text)
                .map_err(|error| error.to_string())
        }) {
            crate::diagnostics::record(format!("last view not saved: {error}"));
        }
    }

    /// The view the last run of this org left, checked against the cached lists. `None` in demo
    /// runs, with "Start fresh", for `--channels-tab`, or when no view of this user and org is
    /// saved.
    pub fn restorable_view(&self) -> Option<RestoredView> {
        if self.mode.demo || self.start_on_channels || !self.return_to_last_view {
            return None;
        }
        let saved = self.store.meta(LAST_VIEW_KEY).ok().flatten()?;
        let saved: SavedView = serde_json::from_str(&saved).ok()?;
        let user_id = self.store.meta(USER_ID_KEY).ok().flatten()?;
        let tenant = self.orgs.active_guest().map(|org| org.id.as_str());
        restore(
            saved,
            &user_id,
            tenant,
            |id| selection_for(&self.sidebar, id),
            |channel, root| {
                self.store
                    .messages_by_id(channel, &[root.to_owned()])
                    .is_ok_and(|found| found.contains_key(root))
            },
        )
    }

    pub fn set_return_to_last_view(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.return_to_last_view = enabled;
        match app_base::app_settings::path() {
            Some(path) => AppSettings::update(&path, |settings| {
                settings.return_to_last_view = Some(enabled)
            }),
            None => {
                let value = if enabled { "true" } else { "false" };
                if let Err(error) = self.store.set_meta(META_RETURN_TO_LAST_VIEW, value) {
                    crate::diagnostics::record(format!("last view setting not saved: {error}"));
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "8:orgid:me";
    const GUEST: &str = "11111111-2222-3333-4444-555555555555";

    fn find(id: &str) -> Option<Selection> {
        match id {
            "19:chat" | "19:other-chat" => Some(Selection::Chat(id.to_owned())),
            "19:channel" | "19:other-channel" => Some(Selection::Channel(id.to_owned())),
            _ => None,
        }
    }

    fn cached(_: &str, root: &str) -> bool {
        root == "1700000000000"
    }

    fn shown(tab: ViewTab) -> ShownView {
        ShownView {
            tab,
            chat: Some("19:other-chat".to_owned()),
            channel: Some("19:other-channel".to_owned()),
            thread: None,
        }
    }

    fn round_trip(saved: SavedView) -> SavedView {
        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap()
    }

    #[test]
    fn a_chat_comes_back_with_the_tab_and_the_other_list() {
        let selection = Selection::Chat("19:chat".to_owned());
        let saved = saved_view(
            &shown(ViewTab::Chats),
            Some(&selection),
            ME.to_owned(),
            None,
        );
        let restored = restore(round_trip(saved), ME, None, find, cached).unwrap();
        assert_eq!(
            restored,
            RestoredView {
                tab: ViewTab::Chats,
                selection: Some(selection),
                chat: Some("19:chat".to_owned()),
                channel: Some("19:other-channel".to_owned()),
                thread: None,
            }
        );
    }

    #[test]
    fn an_open_thread_comes_back_only_in_its_own_channel() {
        let channel = Selection::Channel("19:channel".to_owned());
        let mut view = shown(ViewTab::Channels);
        view.thread = Some(("19:channel".to_owned(), "1700000000000".to_owned()));
        let saved = saved_view(&view, Some(&channel), ME.to_owned(), None);
        let restored = restore(round_trip(saved), ME, None, find, cached).unwrap();
        assert_eq!(restored.selection, Some(channel));
        assert_eq!(restored.thread.as_deref(), Some("1700000000000"));

        view.thread = Some(("19:other-channel".to_owned(), "1700000000000".to_owned()));
        let elsewhere = Selection::Channel("19:channel".to_owned());
        let saved = saved_view(&view, Some(&elsewhere), ME.to_owned(), None);
        assert_eq!(saved.thread, None);
    }

    #[test]
    fn a_thread_whose_root_is_not_cached_opens_the_channel_only() {
        let channel = Selection::Channel("19:channel".to_owned());
        let mut view = shown(ViewTab::Channels);
        view.thread = Some(("19:channel".to_owned(), "1".to_owned()));
        let saved = saved_view(&view, Some(&channel), ME.to_owned(), None);
        let restored = restore(saved, ME, None, find, cached).unwrap();
        assert_eq!(restored.selection, Some(channel));
        assert_eq!(restored.thread, None);
    }

    #[test]
    fn conversations_that_are_gone_fall_back_to_the_default_view() {
        let saved = SavedView {
            user_id: ME.to_owned(),
            tab: ViewTab::Chats,
            open: Some("19:left".to_owned()),
            chat: Some("19:left".to_owned()),
            channel: Some("19:deleted".to_owned()),
            thread: Some("1700000000000".to_owned()),
            ..SavedView::default()
        };
        let restored = restore(saved, ME, None, find, cached).unwrap();
        assert_eq!(
            restored,
            RestoredView {
                tab: ViewTab::Chats,
                ..RestoredView::default()
            }
        );
    }

    #[test]
    fn a_view_of_another_user_or_org_is_never_applied() {
        let selection = Selection::Chat("19:chat".to_owned());
        let home = saved_view(
            &shown(ViewTab::Chats),
            Some(&selection),
            ME.to_owned(),
            None,
        );
        assert!(restore(home.clone(), "8:orgid:someone-else", None, find, cached).is_none());
        assert!(restore(home.clone(), ME, Some(GUEST), find, cached).is_none());
        let guest = saved_view(
            &shown(ViewTab::Chats),
            Some(&selection),
            ME.to_owned(),
            Some(GUEST.to_owned()),
        );
        assert!(restore(guest.clone(), ME, None, find, cached).is_none());
        assert!(restore(guest, ME, Some(GUEST), find, cached).is_some());
        let unknown_user = SavedView {
            user_id: String::new(),
            ..home
        };
        assert!(restore(unknown_user, "", None, find, cached).is_none());
    }

    #[test]
    fn the_calendar_opens_no_conversation_but_keeps_the_lists() {
        let selection = Selection::Chat("19:chat".to_owned());
        let saved = saved_view(
            &shown(ViewTab::Calendar),
            Some(&selection),
            ME.to_owned(),
            None,
        );
        let restored = restore(saved, ME, None, find, cached).unwrap();
        assert_eq!(restored.tab, ViewTab::Calendar);
        assert_eq!(restored.selection, None);
        assert_eq!(restored.chat.as_deref(), Some("19:chat"));
    }

    #[test]
    fn a_broken_or_unknown_view_reads_as_none() {
        assert!(serde_json::from_str::<SavedView>("not json").is_err());
        assert!(serde_json::from_str::<SavedView>(r#"{"user_id":"x","tab":"someday"}"#).is_err());
        let minimal: SavedView = serde_json::from_str(r#"{"user_id":"x"}"#).unwrap();
        assert_eq!(minimal.tab, ViewTab::Chats);
    }

    #[test]
    fn the_setting_defaults_to_returning() {
        let store = store::Store::open_in_memory().unwrap();
        assert!(stored_return_to_last_view(&store, None));
        store.set_meta(META_RETURN_TO_LAST_VIEW, "false").unwrap();
        assert!(!stored_return_to_last_view(&store, None));
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        assert!(stored_return_to_last_view(&store, Some(&path)));
        AppSettings::update(&path, |settings| settings.return_to_last_view = Some(false));
        assert!(!stored_return_to_last_view(&store, Some(&path)));
    }
}
