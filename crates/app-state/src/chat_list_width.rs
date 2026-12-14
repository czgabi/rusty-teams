//! The width of the chat list column, dragged by the user. Our own setting, the same in every
//! org: kept in the app-wide settings file (ADR 0035), or in the org's local database when there
//! is none (demo, `--database`).

use std::path::Path;

use app_base::app_settings::AppSettings;
use app_ui_kit::layout::{ISLAND_GAP, RAIL_WIDTH, SIDEBAR_WIDTH};
use gpui_kit::Context;
use store::Store;

use crate::app_state::AppState;

pub const CHAT_LIST_MIN_WIDTH: f32 = 240.;
pub const CHAT_LIST_MAX_WIDTH: f32 = 520.;
/// The list gives way before the conversation gets narrower than this, down to its own minimum.
const MAIN_MIN_WIDTH: f32 = 360.;
const META_CHAT_LIST_WIDTH: &str = "ui.chat_list_width";
/// Where this fork's earlier list width kept it in the cache, before the app-wide file.
const META_LEGACY_WIDTH: &str = "sidebar_width";

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ChatListWidth {
    /// What the user dragged; `None` is the default.
    chosen: Option<f32>,
}

impl ChatListWidth {
    pub fn load(store: &Store) -> Self {
        Self::load_from(store, app_base::app_settings::path().as_deref())
    }

    /// `app_wide` is the app-wide settings file; the first start that has it takes over the
    /// width this org's cache kept before, so the other orgs get it too.
    fn load_from(store: &Store, app_wide: Option<&Path>) -> Self {
        let cached = || {
            [META_CHAT_LIST_WIDTH, META_LEGACY_WIDTH]
                .into_iter()
                .find_map(|key| parse(store.meta(key).ok().flatten()?.as_str()))
        };
        let Some(path) = app_wide else {
            return ChatListWidth { chosen: cached() };
        };
        if let Some(width) = AppSettings::load(path)
            .sidebar_width
            .filter(|width| width.is_finite())
        {
            return ChatListWidth {
                chosen: Some(width),
            };
        }
        let chosen = cached();
        if let Some(width) = chosen {
            AppSettings::update(path, |settings| {
                settings.sidebar_width = Some(width.round())
            });
        }
        ChatListWidth { chosen }
    }

    fn save(&self, store: &Store, app_wide: Option<&Path>) {
        match app_wide {
            Some(path) => {
                AppSettings::update(path, |settings| settings.sidebar_width = self.chosen)
            }
            None => {
                let value = self
                    .chosen
                    .map(|width| width.to_string())
                    .unwrap_or_default();
                if let Err(error) = store.set_meta(META_CHAT_LIST_WIDTH, &value) {
                    log::warn!("chat list width not saved: {error}");
                }
            }
        }
    }

    /// The width on screen: the chosen one, narrower while the window has no room for it.
    pub fn shown(&self, window_width: f32) -> f32 {
        fit(self.chosen.unwrap_or(SIDEBAR_WIDTH), window_width)
    }

    /// The width after the pointer moved to `width` during a drag that started at `start`.
    /// A push against the limit of a narrow window is not a new choice: the wider width the
    /// drag started with stays for a wider window later.
    pub fn dragged(start: ChatListWidth, width: f32, window_width: f32) -> ChatListWidth {
        let wanted = width
            .round()
            .clamp(CHAT_LIST_MIN_WIDTH, CHAT_LIST_MAX_WIDTH);
        let shown = fit(wanted, window_width);
        let limit = fit(CHAT_LIST_MAX_WIDTH, window_width);
        let started = start.chosen.unwrap_or(SIDEBAR_WIDTH);
        let chosen = if shown == limit && started > shown {
            start.chosen
        } else {
            Some(shown)
        };
        ChatListWidth { chosen }
    }
}

fn parse(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|width| width.is_finite())
}

fn fit(width: f32, window_width: f32) -> f32 {
    let room = window_width - RAIL_WIDTH - 2. * ISLAND_GAP - MAIN_MIN_WIDTH;
    width
        .min(room)
        .clamp(CHAT_LIST_MIN_WIDTH, CHAT_LIST_MAX_WIDTH)
}

impl AppState {
    /// Keeps a width at the end of a drag, or the default after a double click.
    pub fn set_chat_list_width(&mut self, width: ChatListWidth, cx: &mut Context<Self>) {
        if width == self.chat_list_width {
            return;
        }
        self.chat_list_width = width;
        width.save(&self.store, app_base::app_settings::path().as_deref());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::*;
    use crate::app_state::Mode;

    #[test]
    fn the_list_keeps_its_limits_and_leaves_room_for_the_conversation() {
        assert_eq!(fit(SIDEBAR_WIDTH, 1280.), SIDEBAR_WIDTH);
        assert_eq!(fit(100., 1280.), CHAT_LIST_MIN_WIDTH);
        assert_eq!(fit(900., 1920.), CHAT_LIST_MAX_WIDTH);
        assert_eq!(fit(500., 900.), 900. - RAIL_WIDTH - 2. * ISLAND_GAP - 360.);
        assert_eq!(fit(500., 640.), CHAT_LIST_MIN_WIDTH);
    }

    #[test]
    fn a_narrow_window_holds_the_list_back_without_changing_the_choice() {
        let start = ChatListWidth { chosen: Some(450.) };
        assert_eq!(start.shown(1920.), 450.);
        assert_eq!(start.shown(700.), 268.);
        // Narrower and back to the limit within one drag keeps the wider width.
        let narrower = ChatListWidth::dragged(start, 250., 700.);
        assert_eq!(narrower.chosen, Some(250.));
        assert_eq!(ChatListWidth::dragged(start, 600., 700.), start);
        assert_eq!(ChatListWidth::dragged(start, 268., 700.), start);
        // From the default in a narrow window, pushing wider keeps the default.
        let default = ChatListWidth::default();
        assert_eq!(ChatListWidth::dragged(default, 600., 700.), default);
        // In a wide window the drag is the new choice.
        assert_eq!(
            ChatListWidth::dragged(start, 300.4, 1920.).chosen,
            Some(300.)
        );
    }

    #[gpui_kit::test]
    fn a_drag_and_a_reset_are_still_there_after_a_restart(cx: &mut TestAppContext) {
        let store = Arc::new(store::Store::open_in_memory().unwrap());
        let app = cx.update(|cx| cx.new(|_| AppState::new(store.clone(), Mode::default())));
        let restarted = || ChatListWidth::load(&store).shown(1920.);
        assert_eq!(restarted(), SIDEBAR_WIDTH);
        app.update(cx, |state, cx| {
            state.set_chat_list_width(ChatListWidth { chosen: Some(450.) }, cx);
            assert_eq!(restarted(), 450.);
            state.set_chat_list_width(ChatListWidth::default(), cx);
            assert_eq!(restarted(), SIDEBAR_WIDTH);
        });
    }

    #[test]
    fn the_app_wide_width_takes_over_the_cached_one_once_and_is_shared() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory
            .path()
            .join(app_base::app_settings::APP_SETTINGS_FILE);
        let first_org = store::Store::open_in_memory().unwrap();
        let other_org = store::Store::open_in_memory().unwrap();
        first_org.set_meta(META_LEGACY_WIDTH, "400").unwrap();
        let load = |store| ChatListWidth::load_from(store, Some(&file)).chosen;
        assert_eq!(load(&first_org), Some(400.));
        assert_eq!(load(&other_org), Some(400.));
        ChatListWidth { chosen: Some(350.) }.save(&other_org, Some(&file));
        assert_eq!(load(&first_org), Some(350.));
        ChatListWidth::default().save(&first_org, Some(&file));
        assert_eq!(AppSettings::load(&file).sidebar_width, None);
    }
}
