//! Where the user was in this org: the rail tab, the open chat or channel, the thread open in it
//! and the conversation each of the chat and teams lists showed last. The view is saved when the app
//! quits; the first time a later run shows the org it returns there, unless the user picked "Start
//! fresh" (app-wide, ADR 0043). Within a run every org keeps its views (ADR 0041). Drafts are kept
//! per conversation anyway (`store::drafts`).
//!
//! The view lives in the org's own cache, which already belongs to one account and one tenant. It
//! also names the user and the guest tenant it was saved for. The user is the one the cache last
//! synced as (`me_user_id`), so a view written before another user signed in to the same cache is
//! dropped from the start after that user's first sync on; the start in between still trusts it,
//! like the rest of that cache.
use std::path::Path;

use app_base::app_settings::AppSettings;
use gpui_kit::Context;
use serde::{Deserialize, Serialize};

use crate::app_state::{AppState, Selection, selection_for};

const LAST_VIEW_KEY: &str = "ui.last_view";
/// The setting in demo and `--database` runs, which have no app settings file.
const META_RETURN_TO_LAST_VIEW: &str = "ui.return_to_last_view";
const USER_ID_KEY: &str = "me_user_id";

/// The app the rail shows in the list column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarTab {
    Activity,
    #[default]
    Chats,
    Channels,
    Calendar,
    Calls,
    Agents,
}

impl SidebarTab {
    /// Whether the tab shows the open conversation. The calendar and calls pages show their own
    /// page, so the conversation still selected behind them is not part of the view.
    pub fn shows_conversation(self) -> bool {
        !matches!(self, SidebarTab::Calendar | SidebarTab::Calls)
    }
}

/// When the effects of a tab a start returned to run (marking activity seen, refreshing call
/// history): once the user can see the window, never while a start hidden in the tray hides it.
/// The window is shown and active for a moment before such a start hides it, so a hidden start
/// waits for the hide ([`TabEntry::hidden`]) and then for a real activation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabEntry {
    #[default]
    Done,
    /// A visible start: the first frame or activation while the window is active.
    OnActive,
    /// A start hidden in the tray, before the window was hidden.
    BeforeHide,
    /// A start hidden in the tray, after the hide: only an activation.
    OnActivation,
}

/// What [`TabEntry::due`] is asked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMoment {
    Render,
    Activation,
}

impl TabEntry {
    pub fn pending(starts_hidden: bool) -> TabEntry {
        if starts_hidden {
            TabEntry::BeforeHide
        } else {
            TabEntry::OnActive
        }
    }

    /// The start hid the window in the tray.
    pub fn hidden(&mut self) {
        if *self == TabEntry::BeforeHide {
            *self = TabEntry::OnActivation;
        }
    }

    /// Whether the effects run now; `true` once.
    pub fn due(&mut self, moment: WindowMoment, active: bool) -> bool {
        let due = active
            && match self {
                TabEntry::OnActive => true,
                TabEntry::OnActivation => moment == WindowMoment::Activation,
                TabEntry::Done | TabEntry::BeforeHide => false,
            };
        if due {
            *self = TabEntry::Done;
        }
        due
    }
}

/// What the main window shows, kept current while it runs and saved by
/// [`AppState::save_last_view`]. Also the conversation each list showed last, which a tab switch
/// opens again in the same run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShownView {
    pub tab: SidebarTab,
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

    /// Root message of the thread open in `selection`: only a channel's own thread counts.
    pub fn thread_in(&self, selection: Option<&Selection>) -> Option<String> {
        match (selection, &self.thread) {
            (Some(Selection::Channel(channel)), Some((thread_channel, root)))
                if channel == thread_channel =>
            {
                Some(root.clone())
            }
            _ => None,
        }
    }

    /// The conversation a switch to `tab` opens: the one that list showed last, else its first.
    /// `None` when `current` already belongs to that list or the tab shows no conversation list.
    pub fn conversation_for(
        &self,
        tab: SidebarTab,
        current: Option<&Selection>,
        first_chat_id: Option<&str>,
        first_channel_id: Option<&str>,
    ) -> Option<Selection> {
        match (tab, current) {
            (SidebarTab::Chats, Some(Selection::Chat(_))) => None,
            (SidebarTab::Channels, Some(Selection::Channel(_))) => None,
            (SidebarTab::Chats, _) => self
                .chat
                .clone()
                .or_else(|| first_chat_id.map(str::to_owned))
                .map(Selection::Chat),
            (SidebarTab::Channels, _) => self
                .channel
                .clone()
                .or_else(|| first_channel_id.map(str::to_owned))
                .map(Selection::Channel),
            _ => None,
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
    tab: SidebarTab,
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
    pub tab: SidebarTab,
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
    let thread = shown.thread_in(selection);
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
/// thread's root message is cached. The calendar and calls pages show no conversation
/// ([`SidebarTab::shows_conversation`]), so they open none: the chat and teams lists still get
/// theirs back when the user goes there.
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
    let selection = saved
        .tab
        .shows_conversation()
        .then(|| saved.open.as_deref().and_then(&find))
        .flatten();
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

/// "Return to where I left off" (the default) or "Start fresh". App-wide (ADR 0043); without the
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
    /// Saves where the main window is for the next start of this org. Demo runs keep nothing, and
    /// an org the window did not show in this run keeps the view it was left on before.
    pub fn save_last_view(&self) {
        let never_shown = self.selection.is_none() && self.shown_view == ShownView::default();
        if self.mode.demo || never_shown {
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

    /// The view the last run of this org left, checked against the cached lists. Every start
    /// returns to it, an org switch and a plain start alike, as Teams reopens the last chat after
    /// a restart. `None` in demo runs, with "Start fresh", for `--channels-tab`, or when no view of
    /// this user and org is saved.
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

    /// Returns to `view` at start: the lists' memory, the conversation and its thread (opened by
    /// the main conversation view once that conversation is open).
    pub fn resume_view(&mut self, view: RestoredView, cx: &mut Context<Self>) {
        self.shown_view.chat = view.chat;
        self.shown_view.channel = view.channel;
        if let Some(selection) = view.selection {
            self.pending_thread = view
                .thread
                .map(|root| (selection.conversation_id().to_owned(), root));
            self.select(selection, cx);
        }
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

    fn shown(tab: SidebarTab) -> ShownView {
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
            &shown(SidebarTab::Chats),
            Some(&selection),
            ME.to_owned(),
            None,
        );
        let restored = restore(round_trip(saved), ME, None, find, cached).unwrap();
        assert_eq!(
            restored,
            RestoredView {
                tab: SidebarTab::Chats,
                selection: Some(selection),
                chat: Some("19:chat".to_owned()),
                channel: Some("19:other-channel".to_owned()),
                thread: None,
            }
        );
    }

    #[test]
    fn an_org_not_shown_in_this_run_keeps_its_saved_view() {
        let store = std::sync::Arc::new(store::Store::open_in_memory().unwrap());
        store.set_meta(USER_ID_KEY, ME).unwrap();
        store.set_meta(LAST_VIEW_KEY, "before").unwrap();
        let mut state = AppState::new(store.clone(), crate::app_state::Mode::default());
        state.save_last_view();
        assert_eq!(
            store.meta(LAST_VIEW_KEY).unwrap().as_deref(),
            Some("before")
        );
        state.shown_view.tab = SidebarTab::Channels;
        state.save_last_view();
        assert_ne!(
            store.meta(LAST_VIEW_KEY).unwrap().as_deref(),
            Some("before")
        );
    }

    #[test]
    fn an_open_thread_comes_back_only_in_its_own_channel() {
        let channel = Selection::Channel("19:channel".to_owned());
        let mut view = shown(SidebarTab::Channels);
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
        let mut view = shown(SidebarTab::Channels);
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
            tab: SidebarTab::Chats,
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
                tab: SidebarTab::Chats,
                ..RestoredView::default()
            }
        );
    }

    #[test]
    fn a_view_of_another_user_or_org_is_never_applied() {
        let selection = Selection::Chat("19:chat".to_owned());
        let home = saved_view(
            &shown(SidebarTab::Chats),
            Some(&selection),
            ME.to_owned(),
            None,
        );
        assert!(restore(home.clone(), "8:orgid:someone-else", None, find, cached).is_none());
        assert!(restore(home.clone(), ME, Some(GUEST), find, cached).is_none());
        let guest = saved_view(
            &shown(SidebarTab::Chats),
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
    fn the_calendar_and_calls_open_no_conversation_but_keep_the_lists() {
        let selection = Selection::Chat("19:chat".to_owned());
        for tab in [SidebarTab::Calendar, SidebarTab::Calls] {
            let saved = saved_view(&shown(tab), Some(&selection), ME.to_owned(), None);
            let restored = restore(saved, ME, None, find, cached).unwrap();
            assert_eq!(restored.tab, tab);
            assert_eq!(restored.selection, None);
            assert_eq!(restored.chat.as_deref(), Some("19:chat"));
        }
    }

    #[test]
    fn a_broken_or_unknown_view_reads_as_none() {
        assert!(serde_json::from_str::<SavedView>("not json").is_err());
        assert!(serde_json::from_str::<SavedView>(r#"{"user_id":"x","tab":"someday"}"#).is_err());
        let minimal: SavedView = serde_json::from_str(r#"{"user_id":"x"}"#).unwrap();
        assert_eq!(minimal.tab, SidebarTab::Chats);
    }

    #[test]
    fn each_list_gets_back_its_own_conversation() {
        let mut last = ShownView::default();
        let chat = Selection::Chat("19:chat".to_owned());
        let channel = Selection::Channel("19:channel".to_owned());
        last.remember(&chat);
        last.remember(&channel);
        assert_eq!(
            last.conversation_for(SidebarTab::Chats, Some(&channel), Some("19:first"), None),
            Some(chat.clone())
        );
        assert_eq!(
            last.conversation_for(SidebarTab::Channels, Some(&chat), None, Some("19:general")),
            Some(channel.clone())
        );
        assert_eq!(
            last.conversation_for(SidebarTab::Chats, Some(&chat), None, None),
            None
        );
        assert_eq!(
            last.conversation_for(SidebarTab::Calendar, Some(&channel), None, None),
            None
        );
    }

    #[test]
    fn each_list_falls_back_to_its_first_conversation() {
        let last = ShownView::default();
        let channel = Selection::Channel("19:channel".to_owned());
        assert_eq!(
            last.conversation_for(SidebarTab::Chats, Some(&channel), Some("19:first"), None),
            Some(Selection::Chat("19:first".to_owned()))
        );
        let chat = Selection::Chat("19:chat".to_owned());
        assert_eq!(
            last.conversation_for(SidebarTab::Channels, Some(&chat), None, Some("19:general")),
            Some(Selection::Channel("19:general".to_owned()))
        );
        assert_eq!(
            last.conversation_for(SidebarTab::Channels, Some(&chat), None, None),
            None
        );
    }

    fn state_with(saved: &str, me: Option<&str>) -> AppState {
        let store = std::sync::Arc::new(store::Store::open_in_memory().unwrap());
        store
            .upsert_chats(&[store::ChatRecord {
                id: "19:chat".to_owned(),
                kind: "group".to_owned(),
                title: "Chat".to_owned(),
                ..Default::default()
            }])
            .unwrap();
        if let Some(me) = me {
            store.set_meta(USER_ID_KEY, me).unwrap();
        }
        store.set_meta(LAST_VIEW_KEY, saved).unwrap();
        AppState::new(store, crate::app_state::Mode::default())
    }

    #[test]
    fn restorable_view_drops_what_the_cache_no_longer_has() {
        let saved = format!(
            r#"{{"user_id":"{ME}","tab":"chats","open":"19:gone","chat":"19:chat","channel":"19:gone-channel"}}"#
        );
        let state = state_with(&saved, Some(ME));
        assert_eq!(
            state.restorable_view(),
            Some(RestoredView {
                tab: SidebarTab::Chats,
                chat: Some("19:chat".to_owned()),
                ..RestoredView::default()
            })
        );
        let open = format!(r#"{{"user_id":"{ME}","tab":"chats","open":"19:chat"}}"#);
        assert_eq!(
            state_with(&open, Some(ME))
                .restorable_view()
                .unwrap()
                .selection,
            Some(Selection::Chat("19:chat".to_owned()))
        );
    }

    #[test]
    fn restorable_view_needs_this_user_and_a_readable_view() {
        let saved = format!(r#"{{"user_id":"{ME}","tab":"chats","open":"19:chat"}}"#);
        assert_eq!(state_with(&saved, None).restorable_view(), None);
        assert_eq!(
            state_with(&saved, Some("8:orgid:other")).restorable_view(),
            None
        );
        assert_eq!(state_with("not json", Some(ME)).restorable_view(), None);
        let mut fresh = state_with(&saved, Some(ME));
        fresh.return_to_last_view = false;
        assert_eq!(fresh.restorable_view(), None);
        let mut channels_tab = state_with(&saved, Some(ME));
        channels_tab.start_on_channels = true;
        assert_eq!(channels_tab.restorable_view(), None);
    }

    #[test]
    fn a_visible_start_runs_the_tab_effects_on_the_first_active_frame_once() {
        let mut entry = TabEntry::pending(false);
        assert!(!entry.due(WindowMoment::Render, false));
        assert!(entry.due(WindowMoment::Render, true));
        assert!(!entry.due(WindowMoment::Render, true));
        assert!(!entry.due(WindowMoment::Activation, true));
        let mut entry = TabEntry::pending(false);
        assert!(entry.due(WindowMoment::Activation, true));
        assert_eq!(entry, TabEntry::Done);
    }

    #[test]
    fn a_hidden_start_runs_them_only_on_an_activation_after_the_hide() {
        let mut entry = TabEntry::pending(true);
        // Shown and active for a moment before the hide.
        assert!(!entry.due(WindowMoment::Render, true));
        assert!(!entry.due(WindowMoment::Activation, true));
        entry.hidden();
        assert!(!entry.due(WindowMoment::Render, true));
        assert!(!entry.due(WindowMoment::Activation, false));
        assert!(entry.due(WindowMoment::Activation, true));
        assert!(!entry.due(WindowMoment::Activation, true));
        let mut done = TabEntry::Done;
        done.hidden();
        assert!(!done.due(WindowMoment::Activation, true));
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
