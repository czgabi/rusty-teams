use std::rc::Rc;

use agents::{AgentAction, AgentProfile, Environment};
use chrono::Utc;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::problem_notice::{Place, acts_without_asking, no_questions_line, problem_notice};
use super::runs::{SessionTarget, StartOptions, StartRequest};
use super::session_options::{
    SessionOption, attach_inboxes, default_wsl_distro, keep_reachable, load_sessions,
    merged_options, run_options,
};
use super::start_dialog_pickers::{MenuPart, MenuRow, locked_select, picker_row, select};
use super::{
    mcp_bridge, message_context, raise_notice, runs_handle, start_run, start_run_when_mcp_ready,
};
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::theme::{self, ElevatedSurface as _};
use crate::views::widgets::{icon, symbol};
use crate::window_corners::WindowCorners as _;

const CARD_WIDTH: f32 = 520.;
const CARD_RADIUS: f32 = 10.;
const CARD_PADDING: f32 = 16.;
const CARD_MARGIN: f32 = 32.;
const SECTION_GAP: f32 = 12.;
const BACKDROP_OPACITY: f32 = 0.55;
const CLOSE_SIZE: f32 = 28.;
const BUTTON_HEIGHT: f32 = 32.;
const QUOTE_LINES: usize = 3;
const FIELD_MIN_ROWS: usize = 3;
const FIELD_MAX_ROWS: usize = 6;
const PROMPT_SIZE: f32 = 12.;
const PROMPT_MAX_HEIGHT: f32 = 160.;
const CARD_TAG: &str = "agent-dialog/card";
const TOGGLE_TAG: &str = "agent-dialog/prompt-toggle";
const PROMPT_TAG: &str = "agent-dialog/prompt";
const PROMPT_TEXT_TAG: &str = "agent-dialog/prompt-text";
const CANCEL_TAG: &str = "agent-dialog/cancel";
const START_TAG: &str = "agent-dialog/start";
const DISABLED_OPACITY: f32 = 0.5;

/// The scrollbar stays visible while the content overflows: the prompt must not look cut off.
fn scroll_area(id: &'static str, scroll: &ScrollHandle, content: Div) -> Div {
    v_flex()
        .relative()
        .w_full()
        .min_h(px(0.))
        .child(
            div()
                .id(id)
                .w_full()
                .min_h(px(0.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
}

pub enum StartDialogEvent {
    Close,
}

pub struct StartDialog {
    app: Entity<AppState>,
    request: StartRequest,
    action: AgentAction,
    subtitle: String,
    sender: String,
    quote: String,
    needs_allow: bool,
    input: Entity<TextareaState>,
    show_prompt: bool,
    body_scroll: ScrollHandle,
    prompt_scroll: ScrollHandle,
    profile: Option<AgentProfile>,
    environment: Environment,
    default_working_dir: String,
    working_dir: String,
    recent_working_dirs: Vec<String>,
    offers_sessions: bool,
    asks_for_directory: bool,
    scans_external: bool,
    run_sessions: Vec<SessionOption>,
    external_sessions: Vec<SessionOption>,
    selected_session: Option<SessionOption>,
}

impl EventEmitter<StartDialogEvent> for StartDialog {}

impl StartDialog {
    pub fn new(
        app: Entity<AppState>,
        request: StartRequest,
        action: AgentAction,
        agent_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let context =
            message_context::build(app.read(cx), &request.conversation_id, &request.message_id);
        let (sender, quote) = context
            .map(|context| (context.sender, context.message))
            .unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(FIELD_MIN_ROWS, FIELD_MAX_ROWS)
                .placeholder(tr("agents.start.extra_placeholder"))
        });
        input.update(cx, |input, cx| {
            if !request.extra.is_empty() {
                input.set_value(request.extra.clone(), window, cx);
            }
            input.focus(window, cx)
        });
        cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        if let Some(runs) = runs_handle(cx) {
            // An agent installed since the last look must not be reported as missing.
            runs.update(cx, |runs, cx| runs.detect(cx));
            cx.observe_in(&runs, window, |this, _, window, cx| {
                this.follow_profile(window, cx);
                cx.notify();
            })
            .detach();
        }
        let runs = runs_handle(cx).map(|runs| runs.read(cx));
        let recent_working_dirs = runs
            .map(|runs| {
                runs.settings()
                    .recent_working_dirs_of(&action.agent_id)
                    .to_vec()
            })
            .unwrap_or_default();
        let working_dir = request
            .working_dir
            .clone()
            .unwrap_or_else(|| action.working_dir.clone());
        let mut dialog = StartDialog {
            app,
            subtitle: agent_name.to_owned(),
            needs_allow: !mcp_bridge::chat_allowed(&request.conversation_id, cx),
            request,
            sender,
            quote,
            input,
            show_prompt: false,
            body_scroll: ScrollHandle::new(),
            prompt_scroll: ScrollHandle::new(),
            profile: None,
            environment: Environment::default(),
            default_working_dir: action.working_dir.clone(),
            working_dir,
            recent_working_dirs,
            offers_sessions: false,
            asks_for_directory: true,
            scans_external: false,
            run_sessions: Vec::new(),
            external_sessions: Vec::new(),
            selected_session: None,
            action,
        };
        dialog.follow_profile(window, cx);
        dialog
    }

    /// Escape and Ctrl+Enter work only while the focus is in the dialog.
    pub fn take_focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Takes over the agent of the action, also when it moves from WSL to Windows while the
    /// dialog is open: its sessions are in another place then.
    fn follow_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runs) = runs_handle(cx) else {
            return;
        };
        let runs = runs.read(cx);
        let Some(profile) = runs
            .settings()
            .agents
            .iter()
            .find(|profile| profile.id == self.action.agent_id)
            .filter(|profile| self.profile.as_ref() != Some(profile))
            .cloned()
        else {
            return;
        };
        self.subtitle = profile.name.clone();
        self.asks_for_directory = profile.is_command();
        let offers_sessions = agents::supports_resume(&profile);
        let same_place = self.profile.as_ref().is_some_and(|old| {
            old.environment == profile.environment
                && old.output == profile.output
                && self.offers_sessions == offers_sessions
        });
        if same_place {
            self.profile = Some(profile);
            return;
        }
        if self.profile.is_some() {
            let chose_folder = self.working_dir != self.default_working_dir;
            let settings = runs.settings();
            if let Some(action) = settings
                .actions
                .iter()
                .find(|action| action.id == self.action.id)
            {
                self.default_working_dir = action.working_dir.clone();
            }
            self.recent_working_dirs = settings.recent_working_dirs_of(&profile.id).to_vec();
            self.working_dir = Some(&self.working_dir)
                .filter(|_| chose_folder)
                .and_then(|folder| match profile.environment {
                    Environment::Host => agents::windows_path(folder),
                    Environment::Wsl { .. } => None,
                })
                .unwrap_or_else(|| self.default_working_dir.clone());
        }
        self.offers_sessions = offers_sessions;
        self.run_sessions = if self.offers_sessions {
            let sessions: Vec<_> = runs
                .for_agent(&profile.id)
                .into_iter()
                .filter(|run| run.lives_with(&profile))
                .collect();
            run_options(&sessions, self.app.read(cx), Utc::now())
        } else {
            Vec::new()
        };
        self.scans_external =
            profile.output == agents::OutputFormat::ClaudeStreamJson && self.offers_sessions;
        self.environment = profile.environment.clone();
        self.external_sessions.clear();
        self.profile = Some(profile);
        if self.selected_session.is_some() {
            self.choose_session(None, window, cx);
        }
        self.load_external(cx);
    }

    /// True when the run would certainly fail, see [`problem_notice`].
    fn cannot_run(&self, cx: &App) -> bool {
        runs_handle(cx).is_some_and(|runs| runs.read(cx).problem(&self.action.agent_id).is_some())
    }

    fn runs_on_windows(&self) -> bool {
        cfg!(windows)
            && self
                .profile
                .as_ref()
                .is_some_and(|profile| profile.is_command())
            && self.environment == Environment::Host
    }

    fn load_external(&mut self, cx: &mut Context<Self>) {
        if !self.scans_external {
            return;
        }
        let environment = self.environment.clone();
        let known_session_ids = runs_handle(cx)
            .map(|runs| runs.read(cx).session_ids())
            .unwrap_or_default();
        let demo = crate::agent_api::is_demo(cx);
        let can_deliver = agents::can_deliver(&environment);
        cx.spawn(async move |this, cx| {
            let wanted = environment.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move { load_sessions(&environment, demo) })
                .await;
            this.update(cx, |this, cx| {
                if this.environment != wanted {
                    return;
                }
                this.external_sessions = merged_options(
                    &loaded.desktop,
                    &loaded.running,
                    &loaded.sessions_dir,
                    &known_session_ids,
                    Utc::now(),
                    can_deliver,
                );
                attach_inboxes(&mut this.run_sessions, &loaded);
                keep_reachable(&mut this.run_sessions, can_deliver);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose_session(
        &mut self,
        session: Option<SessionOption>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = if session.is_some() {
            tr("agents.start.message_placeholder")
        } else {
            tr("agents.start.extra_placeholder")
        };
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
        self.selected_session = session;
        cx.notify();
    }

    fn choose_working_dir(&mut self, working_dir: String, cx: &mut Context<Self>) {
        self.working_dir = working_dir;
        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            // Read now: the agent may have moved to Windows while the folder was chosen.
            let Ok(environment) = this.read_with(cx, |this, _| this.environment.clone()) else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            let working_dir = match &environment {
                Environment::Host => text,
                Environment::Wsl { distro } => {
                    let chosen = agents::wsl_unc_distro(&text).map(str::to_owned);
                    let wanted = match (&chosen, distro) {
                        (_, Some(distro)) => Some(distro.clone()),
                        (Some(_), None) => {
                            let demo = cx.update(|cx| crate::agent_api::is_demo(cx));
                            cx.background_executor()
                                .spawn(async move { default_wsl_distro(demo) })
                                .await
                        }
                        (None, None) => None,
                    };
                    if chosen.is_some() && wanted.is_some() && chosen != wanted {
                        cx.update(|cx| raise_notice(tr("agents.start.other_distro"), cx));
                        return;
                    }
                    agents::linux_path(&text)
                }
            };
            this.update(cx, |this, cx| this.choose_working_dir(working_dir, cx))
                .ok();
        })
        .detach();
    }

    fn start_options(&self) -> StartOptions {
        match &self.selected_session {
            Some(session) => StartOptions {
                working_dir: None,
                remember_working_dir: false,
                session: Some(SessionTarget {
                    session_id: session.session_id.clone(),
                    working_dir: session.working_dir.clone(),
                    inbox: session.inbox.clone(),
                }),
            },
            None => StartOptions {
                working_dir: (self.working_dir != self.default_working_dir)
                    .then(|| self.working_dir.clone()),
                remember_working_dir: true,
                session: None,
            },
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let extra = self.input.read(cx).value().trim().to_owned();
        if self.cannot_run(cx) || (self.selected_session.is_some() && extra.is_empty()) {
            return;
        }
        let options = self.start_options();
        if self.needs_allow {
            mcp_bridge::allow_chat(&self.request.conversation_id, cx);
        }
        if self.needs_allow && mcp_bridge::endpoint(cx).is_none() {
            start_run_when_mcp_ready(
                self.request.action_id.clone(),
                self.request.conversation_id.clone(),
                self.request.message_id.clone(),
                extra,
                options,
                cx,
            );
        } else {
            start_run(
                &self.request.action_id,
                &self.request.conversation_id,
                &self.request.message_id,
                &extra,
                options,
                cx,
            );
        }
        if let (Some(run_id), Some(runs)) = (self.request.retry_of, runs_handle(cx)) {
            runs.update(cx, |runs, cx| runs.dismiss(run_id, cx));
        }
        cx.emit(StartDialogEvent::Close);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(StartDialogEvent::Close),
            "enter" if event.keystroke.modifiers.control => self.start(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .w_full()
            .flex_none()
            .px(px(CARD_PADDING))
            .items_start()
            .gap(px(SECTION_GAP))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .child(self.action.label.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .child(self.subtitle.clone()),
                    ),
            )
            .child(
                div()
                    .id("agent-dialog-close")
                    .size(px(CLOSE_SIZE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|button| button.bg(theme::popup_hover()))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StartDialogEvent::Close)))
                    .child(symbol("close", 16., theme::text_muted())),
            )
    }

    fn quote(&self) -> impl IntoElement {
        let text = format!("{} - {}", self.sender, self.quote);
        let sender_style = HighlightStyle {
            color: Some(theme::text()),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let sender_range = 0..self.sender.len();
        div()
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .rounded(theme::radius(8.))
            .bg(theme::reply_surface())
            .text_size(px(12.))
            .line_height(relative(1.4))
            .text_color(theme::text_soft())
            .line_clamp(QUOTE_LINES)
            .text_ellipsis()
            .child(StyledText::new(text).with_highlights([(sender_range, sender_style)]))
    }

    fn session_parts(&self, dialog: &Entity<Self>) -> Vec<MenuPart> {
        let row = |session: &SessionOption| {
            let dialog = dialog.clone();
            let chosen = session.clone();
            MenuPart::Row(MenuRow {
                label: session.label.clone(),
                meta: Some(session.meta.clone()),
                running: session.running,
                selected: self
                    .selected_session
                    .as_ref()
                    .is_some_and(|selected| selected.session_id == session.session_id),
                choose: Rc::new(move |window, cx| {
                    let chosen = chosen.clone();
                    dialog.update(cx, |dialog, cx| {
                        dialog.choose_session(Some(chosen), window, cx)
                    });
                }),
            })
        };
        let new_dialog = dialog.clone();
        let mut parts = vec![MenuPart::Row(MenuRow {
            label: tr("agents.start.new_session"),
            meta: None,
            running: false,
            selected: self.selected_session.is_none(),
            choose: Rc::new(move |window, cx| {
                new_dialog.update(cx, |dialog, cx| dialog.choose_session(None, window, cx));
            }),
        })];
        if !self.run_sessions.is_empty() {
            parts.push(MenuPart::Separator);
            parts.push(MenuPart::Header(tr("agents.start.recent_sessions")));
            parts.extend(self.run_sessions.iter().map(row));
        }
        if !self.external_sessions.is_empty() {
            parts.push(MenuPart::Separator);
            parts.push(MenuPart::Header(tr("agents.start.other_sessions")));
            parts.extend(self.external_sessions.iter().map(row));
        }
        parts
    }

    fn working_dir_parts(&self, dialog: &Entity<Self>) -> Vec<MenuPart> {
        let row = |working_dir: &str, meta: Option<&str>| {
            let dialog = dialog.clone();
            let chosen = working_dir.to_owned();
            MenuPart::Row(MenuRow {
                label: working_dir.to_owned(),
                meta: meta.map(str::to_owned),
                running: false,
                selected: self.working_dir == working_dir,
                choose: Rc::new(move |_, cx| {
                    let chosen = chosen.clone();
                    dialog.update(cx, |dialog, cx| dialog.choose_working_dir(chosen, cx));
                }),
            })
        };
        let browse_dialog = dialog.clone();
        let mut parts = vec![
            MenuPart::Header(tr("agents.start.recent")),
            row(
                &self.default_working_dir,
                Some(&tr("agents.start.action_default")),
            ),
        ];
        parts.extend(
            self.recent_working_dirs
                .iter()
                .filter(|working_dir| **working_dir != self.default_working_dir)
                .map(|working_dir| row(working_dir, None)),
        );
        parts.push(MenuPart::Separator);
        parts.push(MenuPart::Row(MenuRow {
            label: tr("agents.start.browse"),
            meta: None,
            running: false,
            selected: false,
            choose: Rc::new(move |_, cx| {
                browse_dialog.update(cx, |dialog, cx| dialog.browse(cx));
            }),
        }));
        parts
    }

    fn pickers(&self, cx: &mut Context<Self>) -> Div {
        let dialog = cx.entity();
        let session_row = self.offers_sessions.then(|| {
            let (value, meta, running) = match &self.selected_session {
                Some(session) => (
                    session.label.clone(),
                    Some(session.meta.clone()),
                    session.running,
                ),
                None => (tr("agents.start.new_session"), None, false),
            };
            picker_row(
                tr("agents.start.session"),
                select(
                    "agent-dialog-session",
                    value,
                    meta,
                    running,
                    self.session_parts(&dialog),
                ),
            )
        });
        let working_dir_control = match &self.selected_session {
            Some(session) => {
                locked_select(session.working_dir.clone(), tr("agents.start.from_session"))
                    .into_any_element()
            }
            None => select(
                "agent-dialog-working-dir",
                self.working_dir.clone(),
                None,
                false,
                self.working_dir_parts(&dialog),
            )
            .into_any_element(),
        };
        v_flex()
            .w_full()
            .gap(px(8.))
            .children(session_row)
            .when(self.asks_for_directory, |rows| {
                rows.child(picker_row(
                    tr("agents.start.working_dir"),
                    working_dir_control,
                ))
            })
    }

    fn field(&self, window: &Window, cx: &App) -> Div {
        let focused = self.input.focus_handle(cx).contains_focused(window, cx);
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_faint())
                    .child(if self.selected_session.is_some() {
                        tr("agents.start.message_to_session")
                    } else {
                        tr("agents.start.extra_instructions")
                    }),
            )
            .child(
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(theme::radius(8.))
                    .bg(theme::surface_raised())
                    .border_1()
                    .border_color(if focused {
                        theme::accent()
                    } else {
                        theme::surface_raised()
                    })
                    .child(Textarea::new(&self.input).appearance(false).bordered(false)),
            )
    }

    fn toggle_prompt(&mut self, cx: &mut Context<Self>) {
        self.show_prompt = !self.show_prompt;
        if self.show_prompt {
            self.prompt_scroll.set_offset(Point::default());
            // In a small window the prompt opens below the visible part of the body.
            self.body_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn prompt_section(&self, cx: &mut Context<Self>) -> Div {
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(self.prompt_toggle(cx))
            .when(self.show_prompt, |section| {
                section.child(self.prompt_box(cx))
            })
    }

    fn prompt_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (chevron, label) = if self.show_prompt {
            (IconName::ChevronDown, tr("agents.start.hide_prompt"))
        } else {
            (IconName::ChevronRight, tr("agents.start.show_prompt"))
        };
        Button::new("agent-dialog-prompt-toggle")
            .text()
            .xsmall()
            .self_start()
            .debug_selector(|| TOGGLE_TAG.into())
            .text_color(theme::text_muted())
            .accessibility_label(label.clone())
            .child(icon(chevron, 12., theme::text_muted()))
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_prompt(cx)))
    }

    fn prompt_box(&self, cx: &mut Context<Self>) -> Div {
        let extra = self.input.read(cx).value().trim().to_owned();
        let prompt = if self.selected_session.is_some() {
            extra
        } else {
            message_context::preview_prompt(
                self.app.read(cx),
                &self.action,
                &self.request.conversation_id,
                &self.request.message_id,
                &extra,
            )
            .unwrap_or_default()
        };
        let scroll = self.prompt_scroll.clone();
        let text = div().w_full().px(px(12.)).py(px(8.)).child(
            div()
                .debug_selector(|| PROMPT_TEXT_TAG.into())
                .child(prompt),
        );
        scroll_area("agent-dialog-prompt", &self.prompt_scroll, text)
            .debug_selector(|| PROMPT_TAG.into())
            .max_h(px(PROMPT_MAX_HEIGHT))
            .rounded(theme::radius(8.))
            .bg(theme::reply_surface())
            .overflow_hidden()
            // Keeps the dialog body behind a long prompt from scrolling along.
            .on_scroll_wheel(move |_, _, cx| {
                if scroll.max_offset().y > px(0.) {
                    cx.stop_propagation();
                }
            })
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(PROMPT_SIZE))
            .line_height(relative(1.5))
            .text_color(theme::text_muted())
    }

    /// Everything between the header and the buttons. It scrolls when the window is too small, so
    /// the buttons stay reachable.
    fn body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let content = v_flex()
            .w_full()
            .px(px(CARD_PADDING))
            // Room for the focus line around the toggle.
            .pb(px(4.))
            .gap(px(SECTION_GAP))
            .child(self.quote())
            .when(self.needs_allow, |body| {
                body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_soft())
                        .child(tr("agents.start.chat_invisible")),
                )
            })
            .children(problem_notice(&self.action.agent_id, Place::Dialog, cx))
            .when(self.runs_on_windows() && !self.cannot_run(cx), |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_soft())
                        .child(tr("agents.start.runs_on_windows")),
                )
                .children(acts_without_asking(&self.action.agent_id, cx).then(no_questions_line))
            })
            .child(self.pickers(cx))
            .child(self.field(window, cx))
            .child(self.prompt_section(cx));
        scroll_area("agent-dialog-body", &self.body_scroll, content)
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Div {
        let blocked = self.cannot_run(cx)
            || (self.selected_session.is_some() && self.input.read(cx).value().trim().is_empty());
        let start_label = if self.selected_session.is_some() {
            tr("agents.start.send")
        } else if self.needs_allow {
            tr("agents.start.allow_and_start")
        } else {
            tr("agents.start.start")
        };
        h_flex()
            .w_full()
            .flex_none()
            .px(px(CARD_PADDING))
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                h_flex()
                    .id("agent-dialog-cancel")
                    .debug_selector(|| CANCEL_TAG.into())
                    .h(px(BUTTON_HEIGHT))
                    .px(px(12.))
                    .items_center()
                    .rounded(theme::radius(8.))
                    .cursor_pointer()
                    .bg(theme::surface_raised())
                    .hover(|button| button.bg(theme::popup_hover()))
                    .text_size(px(13.))
                    .child(tr("common.cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StartDialogEvent::Close))),
            )
            .child(
                h_flex()
                    .id("agent-dialog-start")
                    .debug_selector(|| START_TAG.into())
                    .h(px(BUTTON_HEIGHT))
                    .px(px(12.))
                    .items_center()
                    .rounded(theme::radius(8.))
                    .bg(theme::accent())
                    .text_color(theme::on_accent())
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(start_label)
                    .when(blocked, |button| button.opacity(DISABLED_OPACITY))
                    .when(!blocked, |button| {
                        button
                            .cursor_pointer()
                            .hover(|button| button.bg(theme::accent_text()))
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                    }),
            )
    }
}

impl Render for StartDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("agent-dialog-layer")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(CARD_MARGIN))
            .child(
                div()
                    .id("agent-dialog-backdrop")
                    .window_corners(window, cx)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(black().opacity(BACKDROP_OPACITY))
                    .occlude()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StartDialogEvent::Close))),
            )
            .child(
                v_flex()
                    .id("agent-dialog-card")
                    .debug_selector(|| CARD_TAG.into())
                    .w(px(CARD_WIDTH))
                    .max_w(relative(1.))
                    .max_h(relative(1.))
                    .py(px(CARD_PADDING))
                    .gap(px(SECTION_GAP))
                    .rounded(theme::radius(CARD_RADIUS))
                    .dialog_surface()
                    .text_color(theme::text())
                    .occlude()
                    .capture_key_down(cx.listener(Self::on_key_down))
                    .child(self.header(cx))
                    .child(self.body(window, cx))
                    .child(self.buttons(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use app_base::ui_locale::apply_locale;
    use gpui_kit::{
        AppContext as _, Bounds, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke,
        ParentElement as _, Pixels, Render, ScrollDelta, ScrollWheelEvent, Styled as _,
        TestAppContext, VisualTestContext, Window, div, point, px, size,
    };
    use store::Store;

    use super::{
        CANCEL_TAG, CARD_MARGIN, CARD_TAG, PROMPT_TAG, PROMPT_TEXT_TAG, START_TAG, StartDialog,
        TOGGLE_TAG,
    };
    use crate::agents::StartRequest;
    use crate::app_state::{AppState, Mode, Selection};

    const PROMPT_LINES: usize = 60;

    struct Host(Entity<StartDialog>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(self.0.clone())
        }
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        width: f32,
        height: f32,
    ) -> (Entity<StartDialog>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(cx);
        });
        let store = Arc::new(Store::open_in_memory().expect("in-memory store"));
        crate::demo::seed(&store);
        let (Selection::Chat(conversation_id) | Selection::Channel(conversation_id)) =
            crate::demo::first_selection();
        let message_id = store
            .messages(&conversation_id, None, 1)
            .expect("demo messages")[0]
            .message_id
            .clone();
        let mode = Mode {
            demo: true,
            ..Default::default()
        };
        let app = cx.new(|_| AppState::new(store, mode));
        let mut action = agents::AgentAction::answer_this("claude");
        action.prompt_template = vec!["A line of the prompt"; PROMPT_LINES].join("\n");
        let request = StartRequest {
            action_id: action.id.clone(),
            conversation_id,
            message_id,
            ..Default::default()
        };
        let mut opened = None;
        // Tab moves the focus only inside the window root.
        let (_, cx) = cx.add_window_view(|window, cx| {
            let dialog = cx.new(|cx| StartDialog::new(app, request, action, "Claude", window, cx));
            opened = Some(dialog.clone());
            let host = cx.new(|_| Host(dialog));
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.simulate_resize(size(px(width), px(height)));
        draw(cx);
        (opened.expect("dialog opened"), cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        // A scroll request is applied in one frame and measured in the next.
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    fn bounds(cx: &mut VisualTestContext, tag: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(tag)
            .unwrap_or_else(|| panic!("{tag} not rendered"))
    }

    fn wheel_over_prompt(cx: &mut VisualTestContext, delta: f32) {
        let position = bounds(cx, PROMPT_TAG).center();
        cx.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            ..Default::default()
        });
        draw(cx);
    }

    /// A focused button clicks on the key up, which `simulate_keystrokes` does not send.
    fn press(cx: &mut VisualTestContext, key: &str) {
        let keystroke = Keystroke::parse(key).expect("key");
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke });
        draw(cx);
    }

    fn assert_prompt_scrolls(cx: &mut TestAppContext, width: f32, height: f32, body_scrolls: bool) {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let (dialog, cx) = open(cx, width, height);
        assert!(cx.debug_bounds(PROMPT_TAG).is_none(), "starts collapsed");
        let toggle = bounds(cx, TOGGLE_TAG);
        cx.simulate_click(toggle.center(), Default::default());
        draw(cx);

        let toggle = bounds(cx, TOGGLE_TAG);
        let prompt = bounds(cx, PROMPT_TAG);
        assert!(toggle.bottom() <= prompt.top(), "the toggle heads the box");
        let text = bounds(cx, PROMPT_TEXT_TAG);
        assert!(text.bottom() > prompt.bottom(), "the prompt overflows");

        wheel_over_prompt(cx, -100_000.);
        let text = bounds(cx, PROMPT_TEXT_TAG);
        assert!(
            text.bottom() <= prompt.bottom(),
            "the last line is reachable at {width}x{height}: {text:?} in {prompt:?}"
        );

        // The body is scrolled to its end too, so a wheel up over the prompt could move both.
        let body_overflow = dialog.read_with(cx, |dialog, _| dialog.body_scroll.max_offset().y);
        assert_eq!(body_overflow > px(0.), body_scrolls, "{body_overflow:?}");
        wheel_over_prompt(cx, 40.);
        assert!(bounds(cx, PROMPT_TEXT_TAG).top() > text.top());
        assert_eq!(bounds(cx, PROMPT_TAG), prompt, "the dialog body stays put");

        let card = bounds(cx, CARD_TAG);
        let start = bounds(cx, START_TAG);
        let cancel = bounds(cx, CANCEL_TAG);
        assert!(card.top() >= px(CARD_MARGIN) && card.bottom() <= px(height - CARD_MARGIN));
        assert!(start.bottom() <= card.bottom() && cancel.bottom() <= card.bottom());
        assert!(prompt.bottom() <= start.top(), "nothing covers the buttons");
    }

    #[gpui_kit::test]
    fn the_whole_prompt_scrolls_below_its_toggle(cx: &mut TestAppContext) {
        assert_prompt_scrolls(cx, 1240., 820., false);
    }

    #[gpui_kit::test]
    fn the_prompt_scrolls_and_the_buttons_stay_in_the_smallest_window(cx: &mut TestAppContext) {
        assert_prompt_scrolls(cx, 640., 480., true);
    }

    #[gpui_kit::test]
    fn the_prompt_toggle_works_by_keyboard(cx: &mut TestAppContext) {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let (dialog, cx) = open(cx, 1240., 820.);
        // The instructions field has the focus; the toggle is the next stop.
        cx.simulate_keystrokes("tab");
        draw(cx);
        press(cx, "space");
        assert!(dialog.read_with(cx, |dialog, _| dialog.show_prompt));
        press(cx, "enter");
        assert!(!dialog.read_with(cx, |dialog, _| dialog.show_prompt));
    }
}
