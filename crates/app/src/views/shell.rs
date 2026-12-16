pub(crate) mod chat_list_resize;
mod team_keys;

use crate::i18n::{tr, tr_with};
use std::sync::Arc;

use gpui_kit::component::{WindowExt as _, elevation, h_flex, v_flex};
use gpui_kit::*;

use super::actions::{
    CONTEXT_MENU_KEYS, NewChat, OpenSwitcher, ReplyToHovered, ShowContextMenu, ToggleCallMute,
};
use super::activity_panel::{ActivityPanel, ActivityPanelEvent};
use super::calendar_event_dialog::{EventPeek, EventPeekEvent};
use super::calendar_view::CalendarView;
use super::call_pop_out::zoom_listener;
use super::calls_page::CallsPage;
use super::chat_pop_out;
use super::cold_start_email::ColdStartEmailPrompt;
use super::connection_banner::render_connection_banner;
use super::conversation::{ConversationView, hosted_conversation};
use super::dialog_overlay::render_task_dialog;
use super::forward_dialog::{ForwardDialog, ForwardDialogEvent};
use super::lightbox::Lightbox;
use super::manage_team_page::ManageTeamPage;
use super::notice_toast::NoticeToasts;
use super::profile_card::{ProfileCard, ProfileCardEvent};
use super::quick_view_pane::{QuickViewEvent, QuickViewPane};
use super::rail::RailView;
use super::shortcuts::{
    ClearChatFilters, DeclineCall, FilterMeetingChats, FilterMutedChats, FilterNonMeetingChats,
    FilterUnreadChats, FindInChat, HangUpCall, JoinMeetingFromToast, JumpToLastReadOrNewest,
    NavigateBack, NavigateForward, NextConversation, OpenActivity, OpenAgents, OpenCalendar,
    OpenCallsTab, OpenChannelsTab, OpenChatFilter, OpenChatsTab, OpenLobbyList, OpenSaved,
    OpenSettings, PopOutSelectedChat, PreviousConversation, PushToTalk, RefreshNow, Scope,
    ShowShortcuts, StartAudioCall, StartVideoCall, ToggleCallCamera, ToggleCallHand,
    ToggleCallShare, ZoomIn, ZoomOut, ZoomReset, ZoomShareIn, ZoomShareOut, ZoomShareReset,
};
use super::shortcuts_dialog::{ShortcutsDialog, ShortcutsDialogEvent};
use super::sidebar::{SidebarEvent, SidebarTab, SidebarView};
use super::splash::{self, Phase, Splash, StartupFacts};
use super::status_menu::{own_status_button, settings_more_button};
use super::status_message_dialog::{StatusMessageDialog, StatusMessageDialogEvent};
use super::switcher::{Switcher, SwitcherEvent, candidates_from};
use super::title_bar::{history_buttons, mode_label, render_title_bar, update_button};
use super::window_zoom::{WindowZoom, change_zoom};
use crate::activity::ActivityCenter;
use crate::agents::{AgentRunsEvent, StartDialog, StartDialogEvent, StartRequest};
use crate::app_state::{
    AppEvent, AppState, QuickView, Selection, selection_for, selection_for_or_store,
};
use crate::call::{CallMedia, CallWindows, ZoomStep};
use crate::chat_filter::ChatFilterPill;
use crate::data::AvatarState;
use crate::nav_history::{Direction, NavHistory, Place};
use crate::notice::NoticeAction;
use crate::notify::NotificationCenter;
use crate::settings::{SettingsDialog, SettingsDialogEvent};
use crate::settings_section::SettingsSection;
use crate::sidebar_model::Step;
use crate::theme;
use crate::updater::{self, IdleInputs, UpdateStatus};
use crate::user_activity::{self, UserInput};
use crate::window_corners::WindowCorners as _;
use app_ui_kit::layout::ISLAND_GAP;
use app_ui_kit::render::hooks::RenderHooks;
use gpui_kit::prelude::FluentBuilder as _;

/// Closing the main window quits the app unless it goes to the tray. During a call
/// that quit asks first: the window stays and the quit question takes over.
fn quit_instead_of_close(cx: &mut App) -> bool {
    if crate::main_window::closes_into_tray(cx) || !crate::quit::would_ask(cx) {
        return false;
    }
    crate::quit::request(crate::quit::QuitFrom::ActiveWindow, cx);
    true
}

pub fn bind_keys(cx: &mut App) {
    super::composer::bind_keys(cx);
    super::text_viewer::bind_keys(cx);
    super::shortcuts::bind_scopes(
        cx,
        &[
            Scope::Global,
            Scope::OutsideComposer,
            Scope::GlobalOverTextFields,
            Scope::OutsideTextFields,
        ],
    );
    cx.bind_keys(
        CONTEXT_MENU_KEYS
            .map(|keys| KeyBinding::new(keys, ShowContextMenu, Some("!Input && !Composer"))),
    );
}

#[derive(Debug, Clone)]
pub enum OpenTarget {
    Chat(usize),
    Channel(usize),
    /// A chat or channel by id; waits until a sync has brought it into the sidebar.
    Conversation(String),
}

#[derive(Default)]
pub struct Startup {
    pub switcher_query: Option<String>,
    pub composer_text: Option<String>,
    pub reply_to_last: bool,
    pub launched_by_autostart: bool,
}

pub struct UserInputHandle(pub Arc<UserInput>);

impl Global for UserInputHandle {}

pub fn install_globals(state: &Entity<AppState>, user_input: Arc<UserInput>, cx: &mut App) {
    cx.set_global(crate::app_state::AppHandle(state.clone()));
    cx.set_global(UserInputHandle(user_input));
    cx.set_global(RenderHooks {
        open_profile_link: super::profile_card::open_profile_link,
        jump_to_quoted,
        open_forward_origin,
        inline_image,
        open_link,
        copy_link,
    });
    app_ui_kit::middle_autoscroll::install(cx);
}

fn copy_link(url: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned()));
    if let Some(handle) = cx.try_global::<crate::app_state::AppHandle>() {
        handle.0.clone().update(cx, |state, cx| {
            state.raise_notice(tr("shell.link_copied"), None, cx)
        });
    }
}

fn open_link(url: &str, cx: &mut App) {
    if let Some(handle) = cx.try_global::<crate::app_state::AppHandle>() {
        let text = opening_link_text(url);
        let browser = crate::external_browser::load(&handle.0.read(cx).store);
        handle
            .0
            .clone()
            .update(cx, |state, cx| state.raise_notice(text, None, cx));
        crate::external_browser::open_url_for_browser(cx, &browser, url);
        return;
    }
    app_base::open_link::open_url(cx, url);
}

fn opening_link_text(url: &str) -> String {
    let host = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if host.is_empty() {
        tr("shell.opening_link")
    } else {
        tr_with("shell.opening_host", &[("host", host)])
    }
}

fn inline_image(url: &str, cx: &App) -> Option<std::path::PathBuf> {
    let handle = cx.try_global::<crate::app_state::AppHandle>()?;
    let entry = handle.0.read(cx).directory.image(url)?;
    Some(entry.path.clone())
}

fn jump_to_quoted(message_id: String, cx: &mut App) {
    let Some(handle) = cx.try_global::<crate::app_state::AppHandle>() else {
        return;
    };
    handle.0.clone().update(cx, |state, cx| {
        if let Some(selection) = state.selection.clone() {
            state.jump_to_message(selection, message_id, cx);
        }
    });
}

fn open_forward_origin(origin: teams_core::ForwardOrigin, cx: &mut App) {
    let Some(handle) = cx.try_global::<crate::app_state::AppHandle>() else {
        return;
    };
    handle
        .0
        .clone()
        .update(cx, |state, cx| match crate::app_state::forward_origin_jump(
            &state.sidebar,
            &state.store,
            &origin,
        ) {
            Some(jump) => state.jump_to(jump, cx),
            None => state.raise_notice(tr("message_row.forward_origin_unavailable"), None, cx),
        });
}

#[cfg(windows)]
fn watch_releases(running_tag: &'static str, cx: &mut App) {
    use app_base::release_feed;
    if !app_base::release_signature::required() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(release_feed::FIRST_CHECK_DELAY)
            .await;
        loop {
            let allowed = cx.update(|cx| crate::linux_update::enabled(cx));
            if !allowed {
                cx.background_executor()
                    .timer(release_feed::CHECK_INTERVAL)
                    .await;
                continue;
            }
            let Some(paths) = updater::current_paths() else {
                return;
            };
            let fetch = cx.update(|cx| release_feed::fetch_update(running_tag, paths, cx));
            match fetch.await {
                Ok(Some(tag)) => {
                    log::info!("release {tag} downloaded, installs once the app is idle")
                }
                Ok(None) => {}
                Err(error) => log::warn!("release check failed: {error}"),
            }
            cx.background_executor()
                .timer(release_feed::CHECK_INTERVAL)
                .await;
        }
    })
    .detach();
}

const DEMO_UPDATE_VARIABLE: &str = "TEAMS_DEMO_UPDATE";

/// Entities created with the first main window that a reopened one takes over.
#[derive(Clone)]
struct KeptParts {
    /// One activity feed per loaded org.
    activities: Vec<(Entity<AppState>, Entity<ActivityCenter>)>,
    notifications: Entity<NotificationCenter>,
    call_windows: Entity<CallWindows>,
}

impl Global for KeptParts {}

/// Drops what the views of a stopped guest org left behind.
pub fn forget_org_parts(state: &Entity<AppState>, cx: &mut App) {
    if cx.has_global::<KeptParts>() {
        cx.global_mut::<KeptParts>()
            .activities
            .retain(|(owner, _)| owner != state);
    }
}

/// The activity feed of `state`, once its views exist.
pub fn activity_for(state: &Entity<AppState>, cx: &App) -> Option<Entity<ActivityCenter>> {
    cx.try_global::<KeptParts>()?
        .activities
        .iter()
        .find(|(owner, _)| owner == state)
        .map(|(_, activity)| activity.clone())
}

/// The call windows, once the first main window made them.
pub fn call_windows(cx: &App) -> Option<Entity<CallWindows>> {
    cx.try_global::<KeptParts>()
        .map(|kept| kept.call_windows.clone())
}

/// The notification center, once the first main window made it.
pub fn notification_center(cx: &App) -> Option<Entity<NotificationCenter>> {
    cx.try_global::<KeptParts>()
        .map(|kept| kept.notifications.clone())
}

pub struct AppShell {
    state: Entity<AppState>,
    rail: Entity<RailView>,
    sidebar: Entity<SidebarView>,
    calendar: Entity<CalendarView>,
    quick_pane: Entity<QuickViewPane>,
    manage_team_page: Entity<ManageTeamPage>,
    calls_page: Entity<CallsPage>,
    calendar_shown: bool,
    calls_shown: bool,
    shown_quick_view: Option<QuickView>,
    conversation: Entity<ConversationView>,
    switcher: Option<Entity<Switcher>>,
    notifications: Entity<NotificationCenter>,
    _call_windows: Entity<CallWindows>,
    forward_dialog: Option<Entity<ForwardDialog>>,
    lightbox: Option<Lightbox>,
    status_dialog: Option<Entity<StatusMessageDialog>>,
    calendar_event_peek: Option<Entity<EventPeek>>,
    shortcuts_dialog: Option<Entity<ShortcutsDialog>>,
    agent_dialog: Option<Entity<StartDialog>>,
    settings_dialog: Option<Entity<SettingsDialog>>,
    profile_card: Option<Entity<ProfileCard>>,
    focus_handle: FocusHandle,
    /// Back/forward through the places this window showed (this process only).
    history: NavHistory,
    history_record_queued: bool,
    /// The side button's press closed a menu, so its release does not step.
    history_press_closes_menu: bool,
    _history_observations: [Subscription; 2],
    /// A start returned to a tab whose effects wait for the window to be active (`resume_saved_view`).
    tab_entry: crate::last_view::TabEntry,
    open_target: Option<OpenTarget>,
    /// The list width while the user drags its edge: written to the app state on release, so
    /// the views that watch the app state do not render on every mouse move.
    list_drag: Option<chat_list_resize::ListDrag>,
    update: UpdateStatus,
    splash: Splash,
    /// Cold-start email prompt (ADR 0031); `Some` only while [`Mode::needs_email_prompt`] holds.
    email_prompt: Option<Entity<ColdStartEmailPrompt>>,
    toasts: NoticeToasts,
    user_input: Arc<UserInput>,
    _subscription: Subscription,
    _panel_subscriptions: [Subscription; 2],
    _sidebar_subscription: Subscription,
    _agents_subscription: Option<Subscription>,
    _agent_subscription: Option<Subscription>,
    _escape_observation: Subscription,
    _activation_observation: Subscription,
    _appearance_observation: Subscription,
}

fn shell_event(event: &AppEvent) -> bool {
    matches!(
        event,
        AppEvent::Status
            | AppEvent::Sidebar
            | AppEvent::Selection
            | AppEvent::Directory
            | AppEvent::TaskDialog
            | AppEvent::Forward
            | AppEvent::MediaViewer { .. }
            | AppEvent::StatusMessage
            | AppEvent::CalendarEventPeek
            | AppEvent::Settings(_)
            | AppEvent::Profile
            | AppEvent::Ring
            | AppEvent::MissedCall(_)
            | AppEvent::MeetingReminder
            | AppEvent::LiveMeeting
            | AppEvent::OrgMessage(_)
            | AppEvent::CallHistory
            | AppEvent::Refresh
    )
}

impl AppShell {
    #[cfg(test)]
    pub(crate) fn set_update_status(&mut self, update: UpdateStatus, cx: &mut Context<Self>) {
        self.update = update;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn set_dial_people(
        &mut self,
        people: Vec<super::new_chat::Pick>,
        cx: &mut Context<Self>,
    ) {
        self.calls_page
            .update(cx, |page, cx| page.set_dial_people(people, cx));
    }

    fn focus_opened_quick_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let quick_view = self.state.read(cx).quick_view;
        if std::mem::replace(&mut self.shown_quick_view, quick_view) != quick_view
            && quick_view.is_some()
        {
            self.restore_focus(window, cx);
        }
    }

    fn leave_calendar_on_selection(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.read(cx).tab() == SidebarTab::Calendar {
            self.show_selected_tab(cx);
        }
    }

    fn show_selected_tab(&mut self, cx: &mut Context<Self>) {
        let selection = self.state.read(cx).selection.clone();
        let sidebar = self.sidebar.clone();
        cx.defer(move |cx| {
            sidebar.update(cx, |sidebar, cx| match selection {
                Some(Selection::Channel(_)) => sidebar.show_channels(cx),
                Some(Selection::Chat(_)) => sidebar.show_chats(cx),
                None => {}
            })
        });
    }

    pub fn new(
        state: Entity<AppState>,
        open_target: Option<OpenTarget>,
        startup: Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kept = cx.try_global::<KeptParts>().cloned();
        let reopened = kept.is_some();
        let kept_activity = kept.as_ref().and_then(|kept| {
            kept.activities
                .iter()
                .find(|(owner, _)| *owner == state)
                .map(|(_, activity)| activity.clone())
        });
        // A guest org shown for the first time in this run.
        let new_org = reopened && kept_activity.is_none();
        let activity = match kept_activity {
            Some(activity) => {
                activity.update(cx, |activity, _| activity.attach_main_window(window));
                activity
            }
            None => {
                if state.read(cx).call_media.is_none() {
                    let call_media = cx.new(|_| CallMedia);
                    state.update(cx, |state, _| state.call_media = Some(call_media));
                }
                let activity = cx.new(|cx| ActivityCenter::new(state.clone(), window, cx));
                if let Some(kept) = &kept {
                    cx.global_mut::<KeptParts>()
                        .activities
                        .push((state.clone(), activity.clone()));
                    if state.read(cx).shown {
                        kept.notifications.update(cx, |notifications, cx| {
                            notifications.use_activity(activity.clone(), cx)
                        });
                    }
                }
                activity
            }
        };
        let activity_panel = cx.new(|cx| ActivityPanel::new(state.clone(), activity.clone(), cx));
        let quick_pane = cx.new(|cx| QuickViewPane::new(state.clone(), activity.clone(), cx));
        let manage_team_page = cx.new(|cx| ManageTeamPage::new(state.clone(), window, cx));
        let calls_page = cx.new(|cx| CallsPage::new(state.clone(), window, cx));
        let agents_panel = crate::agents::runs_handle(cx)
            .map(|runs| cx.new(|cx| crate::agents::AgentsPanel::new(runs, cx)));
        let agents_subscription = agents_panel.as_ref().map(|panel| {
            cx.subscribe(
                panel,
                |this, _, event: &crate::agents::AgentsPanelEvent, cx| {
                    let crate::agents::AgentsPanelEvent::Open {
                        conversation_id,
                        message_id,
                    } = event;
                    this.open_message(conversation_id, message_id, cx);
                },
            )
        });
        let panel_subscriptions = [
            cx.subscribe(
                &activity_panel,
                |this, _, event: &ActivityPanelEvent, cx| match event {
                    ActivityPanelEvent::OpenSettings => this.state.update(cx, |state, cx| {
                        state.open_settings(SettingsSection::Notifications, cx)
                    }),
                    ActivityPanelEvent::Open {
                        conversation_id,
                        message_id,
                        link,
                    } => {
                        if !this.open_message(conversation_id, message_id, cx)
                            && let Some(link) = link
                        {
                            app_base::open_link::open_url(cx, link);
                        }
                    }
                },
            ),
            cx.subscribe(&quick_pane, |this, _, event: &QuickViewEvent, cx| {
                let QuickViewEvent::Open {
                    conversation_id,
                    message_id,
                } = event;
                this.state
                    .update(cx, |state, cx| state.close_quick_view(cx));
                this.open_message(
                    conversation_id,
                    message_id.as_deref().unwrap_or_default(),
                    cx,
                );
            }),
        ];
        let agent_subscription = crate::agents::runs_handle(cx).map(|runs| {
            cx.subscribe_in(
                &runs,
                window,
                |this, _, event: &AgentRunsEvent, window, cx| match event {
                    _ if !this.state.read(cx).shown => {}
                    AgentRunsEvent::StartRequested(request) => {
                        // A retry can come from a notification card, with the settings open.
                        this.settings_dialog = None;
                        let notifications = this.notifications.clone();
                        cx.defer(move |cx| {
                            notifications.update(cx, |center, cx| center.raise_main_window(cx));
                        });
                        this.open_agent_dialog(request.clone(), window, cx)
                    }
                    AgentRunsEvent::OpenSettings => {
                        this.open_settings(SettingsSection::Agents, window, cx)
                    }
                    AgentRunsEvent::Finished(_) => {}
                },
            )
        });
        let sidebar =
            cx.new(|cx| SidebarView::new(state.clone(), activity_panel, agents_panel, cx));
        let sidebar_subscription = cx.subscribe_in(
            &sidebar,
            window,
            |this, _, event: &SidebarEvent, window, cx| match event {
                SidebarEvent::RestoreFocus => this.restore_focus(window, cx),
                SidebarEvent::TabChanged => {
                    if this.sidebar.read(cx).tab() == SidebarTab::Calendar {
                        this.restore_focus(window, cx);
                    }
                    cx.notify();
                }
                SidebarEvent::CallsToTop => this
                    .calls_page
                    .update(cx, |page, cx| page.scroll_to_top(cx)),
                SidebarEvent::NewChannelPost => this.conversation.update(cx, |conversation, cx| {
                    conversation.start_channel_post(window, cx)
                }),
            },
        );
        let calendar = cx.new(|cx| CalendarView::new(state.clone(), cx));
        let rail = cx.new(|cx| RailView::new(state.clone(), activity.clone(), sidebar.clone(), cx));
        let conversation = cx.new(|cx| ConversationView::new(state.clone(), window, cx));
        let subscription =
            cx.subscribe_in(&state, window, |this, _, event: &AppEvent, window, cx| {
                if matches!(event, AppEvent::Sidebar | AppEvent::Status) {
                    this.apply_open_target(cx);
                }
                if matches!(event, AppEvent::Sidebar) {
                    this.focus_opened_quick_view(window, cx);
                }
                if matches!(event, AppEvent::Selection) {
                    this.leave_calendar_on_selection(cx);
                }
                if matches!(event, AppEvent::ShowConversation)
                    && !this.sidebar.read(cx).tab().shows_conversation()
                {
                    this.show_selected_tab(cx);
                }
                if matches!(event, AppEvent::Forward) {
                    this.open_forward_dialog(window, cx);
                }
                if let AppEvent::MediaViewer {
                    window: target,
                    video,
                } = event
                {
                    this.open_lightbox(*target, *video, window, cx);
                }
                if matches!(event, AppEvent::StatusMessage) {
                    this.open_status_dialog(window, cx);
                }
                if matches!(event, AppEvent::CalendarEventPeek) {
                    this.open_calendar_event_peek(window, cx);
                }
                if let AppEvent::Settings(section) = event {
                    this.open_settings(*section, window, cx);
                }
                if matches!(event, AppEvent::Profile) {
                    this.open_profile_card(window, cx);
                }
                if shell_event(event) {
                    cx.notify();
                }
            });
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        // The tray, notifications and calls outlive a main window closed into the tray.
        let (notifications, call_windows) = match kept {
            Some(kept) => {
                kept.notifications.update(cx, |notifications, _| {
                    notifications.attach_main_window(window)
                });
                kept.call_windows.update(cx, |call_windows, _| {
                    call_windows.attach_main_window(window)
                });
                (kept.notifications, kept.call_windows)
            }
            None => {
                let notifications = cx
                    .new(|cx| NotificationCenter::new(state.clone(), activity.clone(), window, cx));
                let call_windows = cx.new(|cx| CallWindows::new(state.clone(), window, cx));
                cx.set_global(KeptParts {
                    activities: vec![(state.clone(), activity.clone())],
                    notifications: notifications.clone(),
                    call_windows: call_windows.clone(),
                });
                (notifications, call_windows)
            }
        };
        let user_input = cx.global::<UserInputHandle>().0.clone();
        let escape_observation = cx.observe_keystrokes(|this, event, _, cx| {
            this.user_input.touch();
            if event.keystroke.key == "escape" && event.action.is_none() {
                this.state
                    .update(cx, |state, cx| state.escape_call_fullscreen(cx));
            }
        });
        let appearance_observation = cx.observe_window_appearance(window, |_, window, cx| {
            crate::active_appearance::system_appearance_changed(window.appearance(), cx);
        });
        let activation_observation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.state.read(cx).shown {
                this.enter_resumed_tab(crate::last_view::WindowMoment::Activation, true, cx);
                this.state
                    .update(cx, |state, cx| state.refresh_calendar(cx));
            } else {
                this.state
                    .update(cx, |state, cx| state.release_push_to_talk(cx));
            }
        });
        let shell_for_close = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell_for_close
                .update(cx, |shell, cx| shell.may_close(window, cx))
                .unwrap_or(true)
        });
        // Cold start (ADR 0031): no account context and no existing Work browser profile yet,
        // so ask for an email before any browser/backend starts.
        let email_prompt = state
            .read(cx)
            .mode
            .needs_email_prompt
            .then(|| cx.new(|cx| ColdStartEmailPrompt::new(state.clone(), window, cx)));
        // A place change notifies the state (selection, thread) or the sidebar (tab).
        let history_observations = [
            cx.observe(&state, |this, _, cx| this.queue_history_record(cx)),
            cx.observe(&sidebar, |this, _, cx| this.queue_history_record(cx)),
        ];
        let mut shell = AppShell {
            state,
            rail,
            sidebar,
            calendar,
            quick_pane,
            manage_team_page,
            calls_page,
            calendar_shown: false,
            calls_shown: false,
            shown_quick_view: None,
            conversation,
            switcher: None,
            notifications,
            _call_windows: call_windows,
            forward_dialog: None,
            lightbox: None,
            status_dialog: None,
            calendar_event_peek: None,
            shortcuts_dialog: None,
            agent_dialog: None,
            settings_dialog: None,
            profile_card: None,
            focus_handle,
            history: NavHistory::default(),
            history_record_queued: false,
            history_press_closes_menu: false,
            _history_observations: history_observations,
            tab_entry: Default::default(),
            open_target,
            list_drag: None,
            update: UpdateStatus::UpToDate,
            splash: Splash::default(),
            email_prompt,
            toasts: NoticeToasts::default(),
            user_input,
            _subscription: subscription,
            _panel_subscriptions: panel_subscriptions,
            _sidebar_subscription: sidebar_subscription,
            _agents_subscription: agents_subscription,
            _agent_subscription: agent_subscription,
            _escape_observation: escape_observation,
            _activation_observation: activation_observation,
            _appearance_observation: appearance_observation,
        };
        // Any start target wins over the last view: `--open-conversation` (a toast of another
        // org), `--open`, `--open-channel`, and `--type`/`--reply-last`, which act on the chat
        // `--open` names. A window reopened from the tray keeps what this run shows; an org shown
        // for the first time in this run starts like the app does.
        let starts_hidden = !reopened
            && shell
                .notifications
                .read(cx)
                .startup()
                .starts_hidden(startup.launched_by_autostart);
        if (!reopened || new_org)
            && shell.open_target.is_none()
            && shell.state.read(cx).selection.is_none()
            && startup.composer_text.is_none()
            && !startup.reply_to_last
        {
            shell.resume_saved_view(starts_hidden, cx);
        }
        shell.apply_open_target(cx);
        shell
            .state
            .update(cx, |state, cx| state.refresh_connection_banner(cx));
        if shell.state.read(cx).mode.demo && std::env::var_os(DEMO_UPDATE_VARIABLE).is_some() {
            shell.update = UpdateStatus::Ready;
        }
        let Startup {
            switcher_query,
            composer_text,
            reply_to_last,
            launched_by_autostart: _,
        } = startup;
        if starts_hidden {
            cx.defer_in(window, |this, window, cx| {
                this.notifications.update(cx, |notifications, cx| {
                    notifications.start_in_background(window, cx)
                });
                this.tab_entry.hidden();
            });
        }
        if let Some(query) = switcher_query {
            shell.toggle_switcher(&query, window, cx);
        }
        if composer_text.is_some() || reply_to_last {
            cx.defer_in(window, move |this, window, cx| {
                this.conversation.update(cx, |conversation, cx| {
                    if reply_to_last {
                        conversation.reply_to_latest_from_others(window, cx);
                    }
                    if let Some(text) = composer_text {
                        conversation.set_composer_text(&text, window, cx);
                    }
                });
            });
        }
        #[cfg(any(windows, target_os = "linux"))]
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(updater::POLL_INTERVAL).await;
                if this
                    .update_in(cx, |this, window, cx| this.poll_update(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // Linux asks before downloading (`linux_update`); Windows downloads quietly.
        #[cfg(windows)]
        if let Some(running_tag) = app_base::version::release_tag()
            && !updater::updates_disabled()
            && !new_org
        {
            watch_releases(running_tag, cx);
        }
        shell
    }

    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    fn poll_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.read(cx).shown {
            return;
        }
        if matches!(
            self.update,
            UpdateStatus::Failed(_) | UpdateStatus::Installing
        ) {
            return;
        }
        let Some(paths) = updater::current_paths() else {
            return;
        };
        if self.update == UpdateStatus::UpToDate {
            if !updater::check(&paths) {
                return;
            }
            self.update = UpdateStatus::Ready;
            let update_exe = paths.update_exe.clone();
            cx.background_spawn(async move { updater::prescan(&update_exe) })
                .detach();
            cx.notify();
            return;
        }
        if self.update != UpdateStatus::Ready {
            return;
        }
        let conversation = self.conversation.read(cx);
        let idle = updater::is_idle(IdleInputs {
            window_active: window.is_window_active(),
            composer_empty: conversation.composer_is_empty(cx),
            send_in_flight: conversation.send_in_flight(),
            in_call: crate::loaded_orgs::call_holder(cx).is_some(),
        });
        // On Linux only the user restarts: the update dialog or the title bar button.
        if idle && cfg!(not(target_os = "linux")) {
            self.restart_into_update(cx);
        }
    }

    fn sync_shown(&mut self, calendar_open: bool, calls_open: bool, cx: &mut Context<Self>) {
        if self.calendar_shown != calendar_open {
            self.calendar_shown = calendar_open;
            self.calendar
                .update(cx, |calendar, cx| calendar.set_shown(calendar_open, cx));
        }
        if self.calls_shown != calls_open {
            self.calls_shown = calls_open;
            self.calls_page
                .update(cx, |page, cx| page.set_shown(calls_open, cx));
        }
    }

    fn restart_into_update(&mut self, cx: &mut Context<Self>) {
        if self.update == UpdateStatus::Installing {
            return;
        }
        let Some(paths) = updater::current_paths() else {
            return;
        };
        self.update = UpdateStatus::Installing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { updater::install_and_relaunch(&paths) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => cx.quit(),
                    Err(message) => this.update = UpdateStatus::Failed(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Returns to where the last run of this org left off, before the first frame, so a warm start already shows that conversation. The tab's
    /// effects that change read state (marking activity seen) wait until the user can see the
    /// window ([`crate::last_view::TabEntry`]), so a start hidden in the tray does not count
    /// unseen activity as seen.
    fn resume_saved_view(&mut self, starts_hidden: bool, cx: &mut Context<Self>) {
        let Some(view) = self.state.read(cx).restorable_view() else {
            return;
        };
        let tab = view.tab;
        self.state
            .update(cx, |state, cx| state.resume_view(view, cx));
        if self
            .sidebar
            .update(cx, |sidebar, cx| sidebar.resume_tab(tab, cx))
        {
            self.tab_entry = crate::last_view::TabEntry::pending(starts_hidden);
        }
    }

    fn enter_resumed_tab(
        &mut self,
        moment: crate::last_view::WindowMoment,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if self.tab_entry.due(moment, active) {
            let sidebar = self.sidebar.clone();
            cx.defer(move |cx| sidebar.update(cx, |sidebar, cx| sidebar.enter_tab(cx)));
        }
    }

    /// Opens `target` once this org's chat list knows it.
    pub(crate) fn open_later(&mut self, target: OpenTarget, cx: &mut Context<Self>) {
        self.open_target = Some(target);
        self.apply_open_target(cx);
    }

    pub(crate) fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus(window, cx);
    }

    fn apply_open_target(&mut self, cx: &mut Context<Self>) {
        let Some(target) = &self.open_target else {
            return;
        };
        let sidebar = &self.state.read(cx).sidebar;
        let selection = match target {
            OpenTarget::Chat(index) => sidebar
                .chats
                .get(*index)
                .map(|chat| Selection::Chat(chat.id.clone())),
            OpenTarget::Channel(index) => sidebar
                .teams
                .iter()
                .flat_map(|team| team.channels.iter())
                .nth(*index)
                .map(|channel| Selection::Channel(channel.id.clone())),
            OpenTarget::Conversation(id) => crate::app_state::selection_for(sidebar, id),
        };
        if let Some(selection) = selection {
            self.open_target = None;
            self.state
                .update(cx, |state, cx| state.select(selection, cx));
        }
    }

    fn toggle_switcher(
        &mut self,
        initial_query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.switcher.take().is_some() {
            self.restore_focus(window, cx);
            cx.notify();
            return;
        }
        self.close_lightbox(window, cx);
        let candidates = candidates_from(self.state.read(cx));
        let app = self.state.clone();
        let switcher = cx.new(|cx| Switcher::new(app, candidates, initial_query, window, cx));
        cx.subscribe_in(
            &switcher,
            window,
            |this, _, event: &SwitcherEvent, window, cx| {
                match event {
                    SwitcherEvent::Pick(selection) => {
                        let selection = selection.clone();
                        this.state
                            .update(cx, |state, cx| state.select(selection, cx));
                    }
                    SwitcherEvent::PickMessage(jump) => {
                        this.state
                            .update(cx, |state, cx| state.jump_to(jump.clone(), cx));
                    }
                    SwitcherEvent::PickPerson { user_id } => {
                        let user_id = user_id.clone();
                        this.state
                            .update(cx, |state, cx| state.open_chat_with(&user_id, cx));
                    }
                    SwitcherEvent::Close => {}
                }
                this.switcher = None;
                this.restore_focus(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.switcher = Some(switcher);
        cx.notify();
    }

    fn open_message(
        &mut self,
        conversation_id: &str,
        message_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        let selection = selection_for_or_store(&state.sidebar, &state.store, conversation_id);
        drop(state);
        let Some(selection) = selection else {
            return false;
        };
        let message_id = message_id.to_owned();
        self.state.update(cx, |state, cx| {
            state.open_from_notification(selection, message_id, cx);
        });
        true
    }

    fn open_status_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .state
            .update(cx, |state, _| state.take_status_message_request())
        {
            return;
        }
        self.close_lightbox(window, cx);
        self.switcher = None;
        let app = self.state.clone();
        let dialog = cx.new(|cx| StatusMessageDialog::new(app, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &StatusMessageDialogEvent, window, cx| {
                this.status_dialog = None;
                this.restore_focus(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.status_dialog = Some(dialog);
        cx.notify();
    }

    fn open_calendar_event_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self
            .state
            .update(cx, |state, _| state.take_calendar_event_peek_request())
        else {
            return;
        };
        self.switcher = None;
        let app = self.state.clone();
        let peek = cx.new(|cx| EventPeek::new(app, event, window, cx));
        cx.subscribe_in(&peek, window, |this, _, _: &EventPeekEvent, window, cx| {
            this.calendar_event_peek = None;
            this.restore_focus(window, cx);
            cx.notify();
        })
        .detach();
        self.calendar_event_peek = Some(peek);
        cx.notify();
    }

    fn open_agent_dialog(
        &mut self,
        request: StartRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runs) = crate::agents::runs_handle(cx) else {
            return;
        };
        let settings = runs.read(cx).settings();
        let Some(action) = settings
            .actions
            .iter()
            .find(|action| action.id == request.action_id)
            .cloned()
        else {
            return;
        };
        let agent_name = settings
            .agents
            .iter()
            .find(|agent| agent.id == action.agent_id)
            .map(|agent| agent.name.clone())
            .unwrap_or_default();
        self.switcher = None;
        let app = self.state.clone();
        let dialog = cx.new(|cx| StartDialog::new(app, request, action, &agent_name, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &StartDialogEvent, window, cx| {
                this.agent_dialog = None;
                window.focus(&this.focus_handle, cx);
                cx.notify();
            },
        )
        .detach();
        self.agent_dialog = Some(dialog);
        cx.notify();
    }

    fn open_settings(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = &self.settings_dialog {
            dialog.update(cx, |dialog, cx| dialog.show(section, window, cx));
            return;
        }
        self.close_lightbox(window, cx);
        self.switcher = None;
        let (app, center) = (self.state.clone(), self.notifications.clone());
        let dialog = cx.new(|cx| SettingsDialog::new(app, center, section, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &SettingsDialogEvent, window, cx| {
                this.settings_dialog = None;
                this.restore_focus(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.settings_dialog = Some(dialog);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_dialog.take().is_some() {
            cx.notify();
        }
    }

    fn close_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.shortcuts_dialog.take() else {
            return;
        };
        if let Some(previous) = dialog.read(cx).previous_focus() {
            window.focus(&previous, cx);
        } else {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcuts_dialog.is_some() {
            self.close_shortcuts_dialog(window, cx);
            return;
        }
        self.close_lightbox(window, cx);
        self.switcher = None;
        let dialog = cx.new(|cx| ShortcutsDialog::new(window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &ShortcutsDialogEvent, window, cx| {
                this.close_shortcuts_dialog(window, cx);
            },
        )
        .detach();
        self.shortcuts_dialog = Some(dialog);
        cx.notify();
    }

    fn open_profile_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self
            .state
            .update(cx, |state, _| state.take_profile_request())
        else {
            return;
        };
        self.close_lightbox(window, cx);
        if let Some(card) = &self.profile_card {
            // The card follows; it sits next to a menu only when this request came from one. Picked in that menu,
            // the card takes the keys back.
            let over_menu = request.over_menu.is_some();
            let focus = card.update(cx, |card, cx| {
                card.move_to(request.user_id, request.anchor, cx);
                card.set_over_menu(request.over_menu, cx);
                card.focus_handle()
            });
            if over_menu {
                window.focus(&focus, cx);
            }
            return;
        }
        let app = self.state.clone();
        let card = cx.new(|cx| {
            let mut card = ProfileCard::new(app, request.user_id, request.anchor, window, cx);
            card.set_over_menu(request.over_menu, cx);
            card
        });
        cx.subscribe_in(
            &card,
            window,
            |this, card, _: &ProfileCardEvent, window, cx| {
                // Every way the card closes hands selection back to the
                // chat, which drops what was selected on the card.
                let scope = card.read(cx).selection_scope();
                window.close_selection_overlay(scope, cx);
                if this.profile_card.as_ref() != Some(card) {
                    // A card that is no longer the shown one: leave the current card alone.
                    return;
                }
                this.profile_card = None;
                // Escape on a card next to an open menu goes back to that menu; the next Escape closes it.
                match card.read(cx).focus_after_close() {
                    Some(menu) => window.focus(&menu, cx),
                    None => this.restore_focus(window, cx),
                }
                cx.notify();
            },
        )
        .detach();
        self.profile_card = Some(card);
        cx.notify();
    }

    fn open_lightbox(
        &mut self,
        target: WindowId,
        video: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = window.window_handle().window_id();
        if target != here {
            if video && self.lightbox.as_ref().is_some_and(Lightbox::is_video) {
                self.close_lightbox(window, cx);
            }
            return;
        }
        let Some(request) = self
            .state
            .update(cx, |state, _| state.take_media_viewer_request(here))
        else {
            return;
        };
        self.switcher = None;
        if let Some(previous) = &self.lightbox {
            previous.disarm_fullscreen(cx);
        }
        self.lightbox = Some(Lightbox::open(
            self.state.clone(),
            request,
            true,
            window,
            cx,
            Self::close_lightbox,
        ));
        cx.notify();
    }

    fn start_call_in_open_chat(&mut self, with_video: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            if let Some(Selection::Chat(chat_id)) = state.selection.clone() {
                if with_video {
                    state.start_chat_video_call(&chat_id, cx);
                } else {
                    state.start_chat_call(&chat_id, cx);
                }
            }
        });
    }

    /// Notes the shown place once the current changes settle: a tab switch and the conversation it
    /// reopens, or a selection and the thread its view opens, come in one go.
    fn queue_history_record(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.history_record_queued, true) {
            return;
        }
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| this.record_place(cx)).ok();
        });
    }

    fn record_place(&mut self, cx: &mut Context<Self>) {
        self.history_record_queued = false;
        let state = self.state.read(cx);
        let place = Place::shown(&state.shown_view, state.selection.as_ref());
        // A list tab with nothing open yet (before the start opens a chat) is no place to return to.
        if place.tab.shows_conversation() && place.open.is_none() {
            self.history.record_nothing();
            return;
        }
        let before = self.history_state();
        self.history.record(place);
        if self.history_state() != before {
            cx.notify();
        }
    }

    fn history_state(&self) -> (bool, bool) {
        (
            self.history.can_go(Direction::Back),
            self.history.can_go(Direction::Forward),
        )
    }

    /// Back/forward (mouse side buttons, Alt+Left/Right, the title bar arrows). Instant: the place
    /// is selected from the cache like a click in the lists. Back first closes what covers the
    /// conversation (image viewer, Saved and the other quick views, manage team, a new-chat draft);
    /// behind a dialog or an open menu nothing moves.
    fn navigate(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox.is_some() {
            if direction == Direction::Back {
                self.close_lightbox(window, cx);
            }
            return;
        }
        if self.navigation_blocked(cx) || menu_open(window) {
            return;
        }
        if direction == Direction::Back && self.close_covering_view(cx) {
            return;
        }
        let state = self.state.read(cx);
        // Also a chat past the loaded page of the list (opened from Activity or search).
        let exists = |place: &Place| match &place.open {
            None => true,
            Some(Selection::Chat(id)) => {
                state.sidebar.chats.iter().any(|chat| &chat.id == id)
                    || state.store.chat(id).is_ok_and(|chat| chat.is_some())
            }
            Some(open @ Selection::Channel(id)) => {
                selection_for(&state.sidebar, id).as_ref() == Some(open)
                    || state
                        .store
                        .channel(id)
                        .is_ok_and(|channel| channel.is_some())
            }
        };
        let place = self.history.step(direction, exists);
        if let Some(place) = place {
            self.go_to_place(place, window, cx);
            // Also when nothing changes, so the step's arrival is noted.
            self.queue_history_record(cx);
        }
        cx.notify();
    }

    fn navigation_blocked(&self, cx: &App) -> bool {
        self.switcher.is_some()
            || self.forward_dialog.is_some()
            || self.status_dialog.is_some()
            || self.calendar_event_peek.is_some()
            || self.shortcuts_dialog.is_some()
            || self.agent_dialog.is_some()
            || self.settings_dialog.is_some()
            || self.profile_card.is_some()
            || self.email_prompt.is_some()
            || self.state.read(cx).task_dialog.is_some()
    }

    /// Shift+F10 and the Menu key open nothing behind a dialog, the image viewer or an open menu:
    /// their keys bubble up to the shell, but the chat list and messages are covered.
    fn context_menu_blocked(&self, window: &mut Window, cx: &mut App) -> bool {
        self.lightbox.is_some()
            || self.navigation_blocked(cx)
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
            || menu_open(window)
    }

    /// Closes the quick view, manage team page or new-chat draft shown over the conversation.
    fn close_covering_view(&mut self, cx: &mut Context<Self>) -> bool {
        let tab = self.sidebar.read(cx).tab();
        let state = self.state.read(cx);
        let quick_view = tab == SidebarTab::Chats && state.quick_view.is_some();
        let manage_team = tab.shows_conversation() && state.manage_team.is_some();
        let draft = state.new_chat;
        if !(quick_view || manage_team || draft) {
            return false;
        }
        self.state.update(cx, |state, cx| {
            if quick_view {
                state.close_quick_view(cx);
            }
            if manage_team {
                state.close_manage_team(cx);
            }
            if draft {
                state.close_new_chat(cx);
            }
        });
        true
    }

    fn go_to_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let Place { tab, open, thread } = place;
        let shown = self.sidebar.update(cx, |sidebar, cx| {
            let changed = sidebar.tab() != tab;
            let effects_wait = sidebar.resume_tab(tab, cx);
            // Marking activity seen or refreshing call history comes with entering the tab, not
            // with every step between places of the same tab.
            if changed && effects_wait {
                sidebar.enter_tab(cx);
            }
            sidebar.tab() == tab
        });
        if !shown {
            return;
        }
        if tab != SidebarTab::Calendar {
            self.state.update(cx, |state, _| state.close_calendar());
        }
        let Some(open) = open else {
            return;
        };
        let conversation_id = open.conversation_id().to_owned();
        let shown_here = self.conversation.update(cx, |conversation, cx| {
            conversation.show_thread_in(&conversation_id, thread.clone(), window, cx)
        });
        self.state.update(cx, |state, cx| {
            let opens = state.new_chat || state.selection.as_ref() != Some(&open);
            if opens && !shown_here {
                state.pending_thread = thread.map(|root| (conversation_id, root));
            }
            state.select(open, cx);
        });
    }

    pub(crate) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let hidden = self
            .notifications
            .update(cx, |notifications, cx| notifications.intercept_close(cx));
        if hidden {
            if self.lightbox.as_ref().is_some_and(Lightbox::is_video) {
                self.close_lightbox(window, cx);
            }
            return false;
        }
        !quit_instead_of_close(cx)
    }

    fn close_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn open_dialogs(&self, cx: &App) -> usize {
        [
            self.state.read(cx).task_dialog.is_some(),
            self.forward_dialog.is_some(),
            self.status_dialog.is_some(),
            self.shortcuts_dialog.is_some(),
            self.agent_dialog.is_some(),
            self.settings_dialog.is_some(),
        ]
        .into_iter()
        .filter(|open| *open)
        .count()
    }

    fn press_tab_key(&mut self, tab: SidebarTab, window: &mut Window, cx: &mut Context<Self>) {
        // Behind the image viewer, a dialog or a menu the list must not move unseen.
        let list_covered = self.context_menu_blocked(window, cx);
        self.close_lightbox(window, cx);
        self.sidebar.update(cx, |sidebar, cx| {
            if list_covered {
                sidebar.open_tab(tab, cx);
            } else {
                sidebar.press_tab(tab, cx);
            }
        });
    }

    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(lightbox) = &self.lightbox {
            let handle = lightbox.focus_handle(cx);
            window.focus(&handle, cx)
        } else if let Some(dialog) = &self.agent_dialog
            && self.settings_dialog.is_none()
        {
            // Its own button can open the settings on top of it.
            dialog.update(cx, |dialog, cx| dialog.take_focus(window, cx));
        } else {
            window.focus(&self.focus_handle, cx)
        }
    }

    fn open_forward_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self
            .state
            .update(cx, |state, _| state.take_forward_request())
        else {
            return;
        };
        self.switcher = None;
        let candidates = candidates_from(self.state.read(cx));
        let app = self.state.clone();
        let dialog = cx.new(|cx| ForwardDialog::new(app, source, candidates, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &ForwardDialogEvent, window, cx| {
                this.forward_dialog = None;
                this.restore_focus(window, cx);
                if let ForwardDialogEvent::Sent { target, title } = event {
                    let target = target.clone();
                    let open = NoticeAction::new("Open", move |state, cx| {
                        state.select(target.clone(), cx)
                    });
                    this.state.update(cx, |state, cx| {
                        state.cancel_forward_selection(cx);
                        state.raise_notice(format!("Forwarded to {title}"), Some(open), cx)
                    });
                }
                cx.notify();
            },
        )
        .detach();
        self.forward_dialog = Some(dialog);
        cx.notify();
    }
}

impl AppShell {
    fn render_splash(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.state.read(cx).mode.needs_email_prompt {
            // The cold-start email prompt (ADR 0031) owns the screen instead; there is no
            // backend/browser running yet for the splash's connection/browser-sign-in facts.
            return None;
        }
        let phase = if self.splash.is_up() {
            let opening = self.conversation.read(cx).opening_title();
            let state = self.state.read(cx);
            let facts = StartupFacts {
                elapsed: self.splash.elapsed(),
                connection: &state.connection,
                browser_sign_in: &state.browser_sign_in,
                has_chats: !state.sidebar.chats.is_empty() || !state.sidebar.teams.is_empty(),
                synced: state.last_sync.is_some(),
                demo: state.mode.demo,
                opening,
                sign_in_host: state.sign_in_host.as_deref(),
            };
            if self.splash.warm.is_none() {
                let target_cached = start_target_cached(self.open_target.as_ref(), state);
                self.splash.warm = Some(splash::is_warm_start(&facts, target_cached));
            }
            if self.splash.warm == Some(true) {
                return self.reveal_warm_start(window, cx);
            }
            let phase = splash::phase(&facts);
            // Poll only when the progress bar is not already driving repaints
            // (idle/stopped bar or reduced motion); otherwise the sweep animation
            // wakes the splash often enough for BrowserSignIn status updates.
            let needs_poll = match &phase {
                Phase::Loading { running, .. } => !*running || cx.reduce_motion(),
                Phase::Ready => false,
            };
            if needs_poll && !self.splash.recheck_scheduled {
                self.splash.recheck_scheduled = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(splash::STILL_RECHECK).await;
                    this.update(cx, |this, cx| {
                        this.splash.recheck_scheduled = false;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            if phase == Phase::Ready {
                note_splash_ready();
                self.splash.hide();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(splash::CONTENT_RISE).await;
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
                .detach();
            }
            phase
        } else {
            Phase::Ready
        };
        // A stalled sign-in (window closed, MFA not possible) must not trap a guest org behind the splash.
        let stalled = matches!(phase, Phase::Loading { running: false, .. });
        let way_home = stalled
            .then(|| self.state.read(cx).splash_way_home())
            .flatten()
            .map(|label| {
                super::connection_banner::banner_button("splash-way-home", label)
                    .debug_selector(|| "shell/splash-way-home".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.leave_guest_org(cx))
                    }))
                    .into_any_element()
            });
        let corners = gpui_kit::component::window_corner_radii(window, cx);
        self.splash.render(&phase, way_home, corners, cx)
    }

    /// A warm start never shows the splash. Its content appears once the photos of the visible
    /// chats are decoded, or after [`splash::WARM_REVEAL_WAIT`]; until then the area stays the
    /// window background, so neither a logo nor initials flash first.
    fn reveal_warm_start(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let photos_ready = self.visible_photos_ready(cx);
        if self.splash.elapsed() >= splash::WARM_REVEAL_WAIT || photos_ready == Some(true) {
            note_splash_ready();
            self.splash.skip();
            return None;
        }
        if photos_ready.is_none() {
            // The chat list renders after the shell; its rows are known in the next frame.
            window.request_animation_frame();
        } else if !self.splash.recheck_scheduled {
            self.splash.recheck_scheduled = true;
            let wait = splash::WARM_REVEAL_WAIT.saturating_sub(self.splash.elapsed());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.splash.recheck_scheduled = false;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        Some(self.splash.cover())
    }

    /// Whether every avatar of the chat rows on screen is settled: a decoded photo, no photo, one
    /// still on its way from the network (not worth the wait), or one not in the store. `None`
    /// before the chat list rendered. The list asks for its photos (`request_avatars`) right
    /// after the frame that showed the rows, so by the time the shell reads the rows here, a
    /// photo still unknown is not cached; without an engine nothing would fetch it in time. A
    /// decoded texture repaints all windows, which brings the shell back here.
    fn visible_photos_ready(&self, cx: &App) -> Option<bool> {
        let faces = self.sidebar.read(cx).shown_faces()?;
        let directory = &self.state.read(cx).directory;
        Some(faces.iter().all(|user_id| match directory.avatar(user_id) {
            Some(AvatarState::Ready(photo)) => photo.is_decoded(),
            Some(_) | None => true,
        }))
    }

    fn islands(
        &self,
        show_sidebar: bool,
        calendar_open: bool,
        quick_view_open: bool,
        calls_open: bool,
        manage_team_open: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let window_width = f32::from(window.viewport_size().width);
        let list_width = self
            .list_drag
            .map_or(self.state.read(cx).chat_list_width, |drag| drag.width)
            .shown(window_width);
        let islands = h_flex()
            .debug_selector(|| "shell/islands".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .pr(px(ISLAND_GAP))
            .pb(px(ISLAND_GAP))
            .child(h_flex().h_full().flex_none().child(self.rail.clone()).when(
                show_sidebar,
                |group| {
                    group.child(
                        self.sidebar.clone().cached(
                            StyleRefinement::default()
                                .w(px(list_width))
                                .h_full()
                                .flex_none(),
                        ),
                    )
                },
            ))
            .when(show_sidebar, |islands| {
                islands.child(div().w(px(ISLAND_GAP)).h_full().flex_none())
            })
            .child(match () {
                _ if calls_open => self
                    .calls_page
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_w_0().h_full())
                    .into_any_element(),
                _ if manage_team_open => self
                    .manage_team_page
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_w_0().h_full())
                    .into_any_element(),
                _ if quick_view_open => self
                    .quick_pane
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_w_0().h_full())
                    .into_any_element(),
                _ if calendar_open => self
                    .calendar
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_w_0().h_full())
                    .into_any_element(),
                _ => hosted_conversation(self.conversation.clone(), cx).into_any_element(),
            });
        if show_sidebar {
            self.resizable_list(islands, list_width, cx)
        } else {
            // The list went away during a drag, so no release will reach the handle.
            if self.list_drag.is_some() {
                cx.defer_in(window, |this, _, cx| this.end_list_drag(cx));
            }
            islands
        }
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.enter_resumed_tab(
            crate::last_view::WindowMoment::Render,
            window.is_window_active(),
            cx,
        );
        let open_dialogs = self.open_dialogs(cx);
        elevation::set_app_modal_layers(window, open_dialogs, cx);
        if open_dialogs > 0 {
            crate::inline_video::stop(cx);
        }
        if let Some(dialog) = self
            .state
            .read(cx)
            .task_dialog
            .as_ref()
            .map(|dialog| (dialog.scope.clone(), dialog.card.clone()))
        {
            self.state.update(cx, |state, cx| {
                state.ensure_card_inputs(&dialog.0, &dialog.1, window, cx)
            });
        }
        if let Some(me) = self.state.read(cx).directory.me.clone() {
            let app = self.state.clone();
            cx.defer(move |cx| {
                app.update(cx, |state, cx| {
                    state.request_avatars(vec![me.user_id.clone()], cx);
                    state.request_presence(vec![me.user_id], cx);
                });
            });
        }
        let notice = self.state.read(cx).notice.clone();
        self.toasts.sync(&self.state, notice.as_ref(), window, cx);
        let update_failure = match &self.update {
            UpdateStatus::Failed(message) => Some(message.clone()),
            _ => None,
        };
        self.toasts
            .update_failed(update_failure.as_deref(), window, cx);
        let calendar_tab = self.sidebar.read(cx).tab() == SidebarTab::Calendar;
        let chats_tab = self.sidebar.read(cx).tab() == SidebarTab::Chats;
        let calls_tab = self.sidebar.read(cx).tab() == SidebarTab::Calls;
        let splash = self.render_splash(window, cx);
        let calendar_open = calendar_tab;
        let calls_open = calls_tab;
        let show_sidebar = !calendar_open && !calls_open;
        self.sync_shown(calendar_open, calls_open, cx);
        let state = self.state.read(cx);
        let quick_view_open = chats_tab && state.quick_view.is_some();
        let manage_team_open = !calendar_tab && !calls_tab && state.manage_team.is_some();
        let banner = state
            .connection_banner_text()
            .filter(|_| !self.splash.is_up())
            .map(|banner| {
                render_connection_banner(
                    banner,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            #[cfg(any(target_os = "linux", target_os = "macos"))]
                            {
                                let signing_in = matches!(
                                    state.connection,
                                    crate::backend::ConnectionState::LoginRequired
                                        | crate::backend::ConnectionState::UnsupportedAccount
                                ) || matches!(
                                    state.browser_sign_in,
                                    crate::browser_sign_in::BrowserSignInState::AwaitingSignIn
                                );
                                if signing_in {
                                    if let Some(browser) = &state.browser {
                                        browser.open_login_window(true);
                                    }
                                    return;
                                }
                            }
                            #[cfg(windows)]
                            if crate::windows_guest_sign_in::raise() {
                                return;
                            }
                            // The home session needs a sign-in again: Teams web asks for it in
                            // its own window.
                            #[cfg(windows)]
                            if state.connection == crate::backend::ConnectionState::LoginRequired
                                && crate::windows_guest_sign_in::show_home_sign_in()
                            {
                                return;
                            }
                            state.retry_live(cx);
                        })
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.leave_guest_org(cx))
                    }),
                )
            });
        let title_bar = render_title_bar(
            crate::active_appearance::current(cx).app_icon,
            state
                .account
                .name()
                .map(|name| SharedString::from(name.to_owned())),
            mode_label(state.mode),
            Some(history_buttons(
                self.history.can_go(Direction::Back),
                self.history.can_go(Direction::Forward),
                cx.listener(|this, _, window, cx| this.navigate(Direction::Back, window, cx)),
                cx.listener(|this, _, window, cx| this.navigate(Direction::Forward, window, cx)),
            )),
            [
                update_button(
                    &self.update,
                    cx.listener(|this, _, _, cx| this.restart_into_update(cx)),
                ),
                Some(settings_more_button(&self.state)),
                own_status_button(&self.state, state),
            ]
            .into_iter()
            .flatten(),
            cx.listener(|this, _, window, cx| this.toggle_switcher("", window, cx)),
            cx.listener(|this, _, window, cx| {
                if this.may_close(window, cx) {
                    window.remove_window();
                }
            }),
        );
        let shell = div()
            .id("app-shell")
            .key_context("AppShell")
            .track_focus(&self.focus_handle);
        // Close (cmd-w) in the macOS Window menu takes the path of the close button:
        // into the tray when the setting says so, otherwise the app quits.
        #[cfg(target_os = "macos")]
        let shell = shell.on_action(cx.listener(
            |this, _: &crate::app_menu::CloseWindow, window, cx| {
                if this.may_close(window, cx) {
                    window.remove_window();
                }
            },
        ));
        self.team_keys(shell, cx)
            .on_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
                if this.context_menu_blocked(window, cx) {
                    return;
                }
                if this.conversation.read(cx).messages_focused(window, cx) {
                    this.conversation.update(cx, |conversation, cx| {
                        conversation.open_context_menu_from_keyboard(cx)
                    });
                } else {
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.open_selected_menu(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSwitcher, window, cx| {
                this.toggle_switcher("", window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewChat, window, cx| {
                this.close_lightbox(window, cx);
                this.state.update(cx, |state, cx| state.start_new_chat(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleCallMute, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_call_mute(cx));
            }))
            .on_action(cx.listener(|this, _: &PushToTalk, _, cx| {
                this.state
                    .update(cx, |state, cx| state.press_push_to_talk(cx));
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" {
                    this.state
                        .update(cx, |state, cx| state.release_push_to_talk(cx));
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                if !event.modifiers.control {
                    this.state
                        .update(cx, |state, cx| state.release_push_to_talk(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings(SettingsSection::General, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RefreshNow, _, cx| {
                this.state.update(cx, |state, cx| state.refresh_now(cx));
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                this.toggle_shortcuts_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenActivity, window, cx| {
                this.press_tab_key(SidebarTab::Activity, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSaved, window, cx| {
                this.close_lightbox(window, cx);
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.open_quick_view(QuickView::Saved, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &OpenCalendar, window, cx| {
                this.press_tab_key(SidebarTab::Calendar, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenAgents, window, cx| {
                this.press_tab_key(SidebarTab::Agents, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenChatsTab, window, cx| {
                this.press_tab_key(SidebarTab::Chats, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindInChat, window, cx| {
                this.close_lightbox(window, cx);
                this.state
                    .update(cx, |state, cx| state.close_quick_view(cx));
                this.conversation
                    .update(cx, |conversation, cx| conversation.open_find(window, cx));
            }))
            .on_action(cx.listener(|this, _: &PopOutSelectedChat, _, cx| {
                let selected = this.state.read(cx).selection.clone();
                if let Some(Selection::Chat(chat_id)) = selected {
                    chat_pop_out::pop_out_chat(&this.state, &chat_id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenChatFilter, window, cx| {
                this.close_lightbox(window, cx);
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.toggle_filter_box(window, cx));
            }))
            .on_action(cx.listener(|this, _: &FilterUnreadChats, _, cx| {
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.toggle_pill(ChatFilterPill::Unread, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &FilterNonMeetingChats, _, cx| {
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.toggle_pill(ChatFilterPill::Chats, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &FilterMeetingChats, _, cx| {
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.toggle_pill(ChatFilterPill::Meetings, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &FilterMutedChats, _, cx| {
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.toggle_pill(ChatFilterPill::Muted, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &ClearChatFilters, window, cx| {
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.clear_filters(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenChannelsTab, window, cx| {
                this.press_tab_key(SidebarTab::Channels, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCallsTab, window, cx| {
                this.press_tab_key(SidebarTab::Calls, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousConversation, window, cx| {
                this.close_lightbox(window, cx);
                this.sidebar.update(cx, |sidebar, cx| {
                    sidebar.select_adjacent(Step::Previous, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.navigate(Direction::Back, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
                this.navigate(Direction::Forward, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextConversation, window, cx| {
                this.close_lightbox(window, cx);
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.select_adjacent(Step::Next, cx));
            }))
            .on_action(cx.listener(|this, _: &DeclineCall, _, cx| {
                this.state
                    .update(cx, |state, cx| state.decline_ringing_call(cx));
            }))
            .on_action(cx.listener(|this, _: &JoinMeetingFromToast, _, cx| {
                this.state
                    .update(cx, |state, cx| state.join_latest_meeting_toast(cx));
            }))
            .on_action(cx.listener(|this, _: &HangUpCall, _, cx| {
                this.state.update(cx, |state, cx| state.leave_call(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleCallCamera, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_call_camera(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleCallShare, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_call_share(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleCallHand, _, cx| {
                this.state
                    .update(cx, |state, cx| state.toggle_call_hand(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenLobbyList, _, cx| {
                this.state
                    .update(cx, |state, cx| state.open_call_lobby_list(cx));
            }))
            .on_action(cx.listener(|this, _: &StartAudioCall, _, cx| {
                this.start_call_in_open_chat(false, cx);
            }))
            .on_action(cx.listener(|this, _: &StartVideoCall, _, cx| {
                this.start_call_in_open_chat(true, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ZoomIn, _, cx| change_zoom(&this.state, WindowZoom::In, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ZoomOut, _, cx| {
                    change_zoom(&this.state, WindowZoom::Out, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| {
                change_zoom(&this.state, WindowZoom::Reset, cx)
            }))
            .on_action(zoom_listener::<ZoomShareIn>(&self.state, ZoomStep::In))
            .on_action(zoom_listener::<ZoomShareOut>(&self.state, ZoomStep::Out))
            .on_action(zoom_listener::<ZoomShareReset>(
                &self.state,
                ZoomStep::Reset,
            ))
            .on_action(cx.listener(|this, _: &JumpToLastReadOrNewest, _, cx| {
                if this.lightbox.is_some() {
                    cx.propagate();
                    return;
                }
                this.conversation.update(cx, |conversation, cx| {
                    conversation.jump_to_last_read_or_newest(cx)
                });
            }))
            .on_action(cx.listener(|this, _: &ReplyToHovered, window, cx| {
                this.close_lightbox(window, cx);
                this.conversation.update(cx, |conversation, cx| {
                    conversation.reply_to_hovered(window, cx)
                });
            }))
            .relative()
            .size_full()
            .bg(theme::background())
            .window_corners(window, cx)
            .text_color(theme::text())
            .text_size(px(14.))
            .child(crate::frame_log::probe("first"))
            .child(mouse_navigation(cx.entity().downgrade()))
            .child(user_activity::input_probe(self.user_input.clone()))
            .child(app_ui_kit::long_press::long_press_right_click())
            .child(
                v_flex()
                    .debug_selector(|| "shell".into())
                    .size_full()
                    .child(title_bar)
                    .children(banner)
                    .child(rising_in(
                        self.islands(
                            show_sidebar,
                            calendar_open,
                            quick_view_open,
                            calls_open,
                            manage_team_open,
                            window,
                            cx,
                        ),
                        &self.splash,
                        cx,
                    )),
            )
            .children(splash)
            .children(self.email_prompt.clone())
            .children(self.lightbox.clone())
            .children(self.switcher.clone())
            .children(render_task_dialog(self.state.read(cx), window, cx))
            .children(self.forward_dialog.clone())
            .children(self.status_dialog.clone())
            .children(self.calendar_event_peek.clone())
            .children(self.shortcuts_dialog.clone())
            .children(self.agent_dialog.clone())
            .children(self.settings_dialog.clone())
            .children(self.profile_card.clone())
            .child(crate::frame_log::probe("last"))
    }
}

/// A popup or context menu has the focus.
fn menu_open(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains("PopupMenu"))
}

/// The mouse side buttons step back and forward on release, like a browser, wherever the pointer
/// is. Painted first, so its bubble listener runs last: the image viewer handles the button
/// itself, and a release that ended a middle-click autoscroll never arrives. A press that closes
/// an open menu (it closes on any press outside) only closes it.
fn mouse_navigation(shell: WeakEntity<AppShell>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let pressed = shell.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && matches!(event.button, MouseButton::Navigate(_))
                {
                    let closes_menu = menu_open(window);
                    pressed
                        .update(cx, |shell, _| shell.history_press_closes_menu = closes_menu)
                        .ok();
                }
            });
            let shell = shell.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                let MouseButton::Navigate(direction) = event.button else {
                    return;
                };
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let closed_menu = shell
                    .update(cx, |shell, _| {
                        std::mem::take(&mut shell.history_press_closes_menu)
                    })
                    .unwrap_or(true);
                if closed_menu {
                    return;
                }
                let direction = match direction {
                    NavigationDirection::Back => Direction::Back,
                    NavigationDirection::Forward => Direction::Forward,
                };
                shell
                    .update(cx, |shell, cx| shell.navigate(direction, window, cx))
                    .ok();
            });
        },
    )
    .absolute()
    .size_0()
}

/// A chat to open at start (`--open`, the restart of an org switch) keeps the splash until its
/// messages show, unless they are cached. False while the target is not in the cached list yet
/// (it opens after a sync) or the selected conversation has no cached message.
fn start_target_cached(open_target: Option<&OpenTarget>, state: &AppState) -> bool {
    if open_target.is_some() {
        return false;
    }
    let Some(selection) = &state.selection else {
        return true;
    };
    state
        .store
        .messages(selection.conversation_id(), None, 1)
        .is_ok_and(|messages| !messages.is_empty())
}

fn note_splash_ready() {
    static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    app_base::diagnostics::milestone_once(&READY, format_args!("splash ready"));
}

fn rising_in(islands: Div, splash: &Splash, cx: &App) -> AnyElement {
    if splash.content_rising().is_none() || cx.reduce_motion() {
        return islands.into_any_element();
    }
    islands
        .relative()
        .with_animation(
            "startup-content-rise",
            Animation::new(splash::CONTENT_RISE).with_easing(ease_out_quint()),
            |islands, delta| {
                islands
                    .top(px(splash::CONTENT_RISE_OFFSET * (1. - delta)))
                    .opacity(delta)
            },
        )
        .into_any_element()
}

#[cfg(test)]
mod opening_link_tests {
    use super::opening_link_text;

    #[test]
    fn the_notice_names_the_host() {
        assert_eq!(
            opening_link_text("https://example.com/a?b#c"),
            "Opening example.com..."
        );
        assert_eq!(opening_link_text("mailto:"), "Opening mailto:...");
        assert_eq!(opening_link_text(""), "Opening link...");
    }
}
