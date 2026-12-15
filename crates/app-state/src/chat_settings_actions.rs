use std::path::Path;

use app_base::app_settings::AppSettings;
use gpui_kit::Context;
use store::Store;
use teams_core::{
    ChatAccountSettings, ChatNotificationMode, ChatSettingChange, ChatSettingsDocument,
    DesktopNotifications,
};

use crate::app_state::{AppEvent, AppState};
use crate::rows::Receipt;
use crate::runtime;

const META_MARKDOWN_MODE: &str = "compose.markdown_mode";
const META_ACTIONS_ON_RIGHT_CLICK: &str = "chat.message_actions_on_right_click";
const META_HIDE_QUIET_MEETING_CHATS: &str = "chat.hide_quiet_meeting_chats";
const META_CHANNEL_POST_ORDER: &str = "chat.channel_post_order";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChannelPostOrder {
    #[default]
    NewestFirst,
    OldestFirst,
}

impl ChannelPostOrder {
    fn as_meta(self) -> &'static str {
        match self {
            Self::NewestFirst => "newest_first",
            Self::OldestFirst => "oldest_first",
        }
    }

    fn from_meta(value: Option<&str>) -> Self {
        match value {
            Some("oldest_first") => Self::OldestFirst,
            _ => Self::NewestFirst,
        }
    }
}

pub fn stored_markdown_mode(store: &Store) -> bool {
    store.meta(META_MARKDOWN_MODE).ok().flatten().as_deref() == Some("true")
}

pub fn stored_actions_on_right_click(store: &Store) -> bool {
    store
        .meta(META_ACTIONS_ON_RIGHT_CLICK)
        .ok()
        .flatten()
        .as_deref()
        == Some("true")
}

/// App-wide (ADR 0043), so an org switch keeps it. `app_wide` is the app settings file; the first
/// start that has it takes over the value this org's cache kept before. Without the file (demo,
/// `--database`) the cache keeps it.
pub fn stored_hide_quiet_meeting_chats(store: &Store, app_wide: Option<&Path>) -> bool {
    let cached = || {
        store
            .meta(META_HIDE_QUIET_MEETING_CHATS)
            .ok()
            .flatten()
            .map(|text| text == "true")
    };
    let Some(path) = app_wide else {
        return cached().unwrap_or(false);
    };
    if let Some(hide) = AppSettings::load(path).hide_quiet_meeting_chats {
        return hide;
    }
    let Some(hide) = cached() else {
        return false;
    };
    AppSettings::update(path, |settings| {
        settings.hide_quiet_meeting_chats = Some(hide)
    });
    hide
}

fn save_hide_quiet_meeting_chats(store: &Store, app_wide: Option<&Path>, hide: bool) {
    match app_wide {
        Some(path) => AppSettings::update(path, |settings| {
            settings.hide_quiet_meeting_chats = Some(hide)
        }),
        None => {
            let value = if hide { "true" } else { "false" };
            if let Err(error) = store.set_meta(META_HIDE_QUIET_MEETING_CHATS, value) {
                crate::diagnostics::record(format!("meeting chat setting not saved: {error}"));
            }
        }
    }
}

pub fn stored_channel_post_order(store: &Store) -> ChannelPostOrder {
    let stored = store.meta(META_CHANNEL_POST_ORDER).ok().flatten();
    ChannelPostOrder::from_meta(stored.as_deref())
}

/// Teams shows no read state at all while the own read receipts setting is off.
pub fn shown_receipt(settings: &ChatAccountSettings, receipt: Receipt) -> Receipt {
    if settings.read_receipts {
        receipt
    } else {
        Receipt::Hidden
    }
}

impl AppState {
    pub fn account_chat_settings(&self) -> ChatAccountSettings {
        self.chat_settings.settings()
    }

    pub fn refresh_chat_settings(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let read = runtime::spawn(async move { engine.refresh_chat_settings().await });
        cx.spawn(async move |this, cx| {
            let document = match read.await {
                Ok(Ok(document)) => document,
                Ok(Err(error)) => {
                    log::warn!("chat settings not read: {error}");
                    return;
                }
                Err(_) => return,
            };
            this.update(cx, |state, cx| state.apply_chat_settings(document, cx))
                .ok();
        })
        .detach();
    }

    pub fn save_chat_setting(&mut self, change: ChatSettingChange, cx: &mut Context<Self>) {
        let Some(engine_or_demo) = self.chat_action_engine(cx) else {
            return;
        };
        let previous = self.chat_settings.clone();
        let mut updated = previous.clone();
        updated.apply(change);
        self.apply_chat_settings(updated, cx);
        let Some(engine) = engine_or_demo else {
            return;
        };
        self.run_chat_action(
            app_base::ui_locale::tr("state.label.setting"),
            async move { engine.save_chat_setting(change).await.map(|_| ()) },
            move |state, cx| state.apply_chat_settings(previous, cx),
            |_, _| {},
            cx,
        );
    }

    fn apply_chat_settings(&mut self, document: ChatSettingsDocument, cx: &mut Context<Self>) {
        if self.chat_settings == document {
            return;
        }
        let _ = teams_core::store_chat_settings(&self.store, &document);
        self.chat_settings = document;
        cx.emit(AppEvent::ChatSettings);
        cx.notify();
    }

    pub fn set_markdown_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.markdown_mode = enabled;
        let _ = self
            .store
            .set_meta(META_MARKDOWN_MODE, if enabled { "true" } else { "false" });
        cx.emit(AppEvent::ChatSettings);
        cx.notify();
    }

    pub fn set_hide_quiet_meeting_chats(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.hide_quiet_meeting_chats = enabled;
        save_hide_quiet_meeting_chats(
            &self.store,
            app_base::app_settings::path().as_deref(),
            enabled,
        );
        cx.emit(AppEvent::Sidebar);
        cx.notify();
    }

    pub fn set_actions_on_right_click(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.actions_on_right_click = enabled;
        let _ = self.store.set_meta(
            META_ACTIONS_ON_RIGHT_CLICK,
            if enabled { "true" } else { "false" },
        );
        cx.emit(AppEvent::ChatSettings);
        cx.notify();
    }

    pub fn set_channel_post_order(&mut self, order: ChannelPostOrder, cx: &mut Context<Self>) {
        if self.channel_post_order == order {
            return;
        }
        self.channel_post_order = order;
        let _ = self
            .store
            .set_meta(META_CHANNEL_POST_ORDER, order.as_meta());
        cx.emit(AppEvent::ChatSettings);
        cx.notify();
    }

    pub fn chat_desktop_notifications(&self, chat_id: &str) -> DesktopNotifications {
        match &self.engine {
            Some(engine) => engine.chat_desktop_notifications(chat_id),
            None => self
                .demo_chat_desktop
                .get(chat_id)
                .copied()
                .unwrap_or_default(),
        }
    }

    pub fn set_chat_notifications(
        &mut self,
        chat_id: &str,
        mode: ChatNotificationMode,
        desktop: DesktopNotifications,
        cx: &mut Context<Self>,
    ) {
        let Some(previous_muted) = self.chat_record(chat_id).map(|chat| chat.muted) else {
            return;
        };
        let Some(engine_or_demo) = self.chat_action_engine(cx) else {
            return;
        };
        let muted = mode == ChatNotificationMode::Mute;
        let _ = self.store.set_chat_muted(chat_id, muted);
        self.reload_sidebar(cx);
        let Some(engine) = engine_or_demo else {
            self.demo_chat_desktop.insert(chat_id.to_owned(), desktop);
            return;
        };
        let owned_id = chat_id.to_owned();
        let revert_id = owned_id.clone();
        self.run_chat_action(
            app_base::ui_locale::tr("state.label.chat_notifications"),
            async move {
                engine
                    .set_chat_notifications(&owned_id, mode, desktop)
                    .await
            },
            move |state, cx| {
                let _ = state.store.set_chat_muted(&revert_id, previous_muted);
                state.reload_sidebar(cx);
            },
            |_, _| {},
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipts_disappear_while_the_own_setting_is_off() {
        let mut settings = ChatAccountSettings::default();
        assert_eq!(shown_receipt(&settings, Receipt::Read), Receipt::Read);
        assert_eq!(shown_receipt(&settings, Receipt::Sent), Receipt::Sent);
        settings.read_receipts = false;
        assert_eq!(shown_receipt(&settings, Receipt::Read), Receipt::Hidden);
        assert_eq!(shown_receipt(&settings, Receipt::Sent), Receipt::Hidden);
    }

    #[test]
    fn right_click_actions_are_a_local_setting_that_starts_off() {
        let store = Store::open_in_memory().unwrap();
        assert!(!stored_actions_on_right_click(&store));
        store.set_meta(META_ACTIONS_ON_RIGHT_CLICK, "true").unwrap();
        assert!(stored_actions_on_right_click(&store));
    }

    #[test]
    fn markdown_mode_is_a_local_setting_that_starts_off() {
        let store = Store::open_in_memory().unwrap();
        assert!(!stored_markdown_mode(&store));
        store.set_meta(META_MARKDOWN_MODE, "true").unwrap();
        assert!(stored_markdown_mode(&store));
    }

    #[test]
    fn hiding_quiet_meeting_chats_is_app_wide_and_takes_over_the_org_value_once() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        let first_org = Store::open_in_memory().unwrap();
        let other_org = Store::open_in_memory().unwrap();
        assert!(!stored_hide_quiet_meeting_chats(&first_org, Some(&file)));
        assert!(!file.exists());
        first_org
            .set_meta(META_HIDE_QUIET_MEETING_CHATS, "true")
            .unwrap();
        assert!(stored_hide_quiet_meeting_chats(&first_org, Some(&file)));
        assert!(stored_hide_quiet_meeting_chats(&other_org, Some(&file)));
        save_hide_quiet_meeting_chats(&other_org, Some(&file), false);
        assert!(!stored_hide_quiet_meeting_chats(&first_org, Some(&file)));
        assert_eq!(
            first_org
                .meta(META_HIDE_QUIET_MEETING_CHATS)
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[test]
    fn without_the_app_wide_file_the_cache_keeps_the_meeting_chat_setting() {
        let store = Store::open_in_memory().unwrap();
        assert!(!stored_hide_quiet_meeting_chats(&store, None));
        save_hide_quiet_meeting_chats(&store, None, true);
        assert!(stored_hide_quiet_meeting_chats(&store, None));
    }

    #[test]
    fn channel_post_order_is_a_local_setting_that_defaults_to_newest_first() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(
            stored_channel_post_order(&store),
            ChannelPostOrder::NewestFirst
        );
        store
            .set_meta(META_CHANNEL_POST_ORDER, "oldest_first")
            .unwrap();
        assert_eq!(
            stored_channel_post_order(&store),
            ChannelPostOrder::OldestFirst
        );
        store.set_meta(META_CHANNEL_POST_ORDER, "unknown").unwrap();
        assert_eq!(
            stored_channel_post_order(&store),
            ChannelPostOrder::NewestFirst
        );
    }
}
