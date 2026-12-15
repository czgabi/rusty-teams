use agents::AgentFix;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::runs::AgentRuns;
use super::{open_settings, problems, runs_handle};
use crate::i18n::{tr, tr_with};
use crate::theme;
use crate::views::widgets::icon;

/// Where a notice is shown. It is part of the element ids, as two places can be open at once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Dialog,
    Panel,
    Settings,
}

impl Place {
    fn id(self, button: &str, agent_id: &str) -> ElementId {
        let place = match self {
            Place::Dialog => "dialog",
            Place::Panel => "panel",
            Place::Settings => "settings",
        };
        ElementId::Name(format!("agent-{button}-{place}-{agent_id}").into())
    }
}

fn with_runs(cx: &mut App, change: impl FnOnce(&mut AgentRuns, &mut Context<AgentRuns>)) {
    if let Some(runs) = runs_handle(cx) {
        runs.update(cx, change);
    }
}

pub(super) fn acts_without_asking(agent_id: &str, cx: &App) -> bool {
    runs_handle(cx).is_some_and(|runs| runs.read(cx).settings().acts_without_asking(agent_id))
}

/// For an agent that skips its permission questions: on Windows no Linux system limits it.
pub(super) fn no_questions_line() -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::amber())
        .child(tr("agents.problem.no_questions"))
}

fn card(
    place: Place,
    reason: Option<String>,
    advice: String,
    warns: bool,
    buttons: Vec<Button>,
) -> Div {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(theme::reply_surface())
        .text_size(px(12.))
        .line_height(relative(1.4))
        .child(div().mt(px(2.)).flex_none().child(icon(
            IconName::TriangleAlert,
            14.,
            theme::amber(),
        )))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(4.))
                .children(reason.map(|reason| div().text_color(theme::text()).child(reason)))
                .child(div().text_color(theme::text_soft()).child(advice))
                .children(warns.then(no_questions_line))
                .child(
                    h_flex()
                        .pt(px(4.))
                        .gap(px(8.))
                        .when(place == Place::Panel, |row| row.flex_wrap())
                        .children(buttons),
                ),
        )
}

fn use_windows_button(agent_id: &str, name: &str, place: Place) -> Button {
    let agent_id = agent_id.to_owned();
    Button::new(place.id("use-windows", &agent_id))
        .small()
        .primary()
        .label(tr_with("agents.problem.use_windows", &[("program", name)]))
        .on_click(move |_, _, cx| with_runs(cx, |runs, cx| runs.use_windows(&agent_id, cx)))
}

/// Says why the agent cannot run on this computer and offers the fix. `None` when it can.
pub(super) fn problem_notice(agent_id: &str, place: Place, cx: &App) -> Option<Div> {
    let runs = runs_handle(cx)?.read(cx);
    let (problem, fix) = runs.problem(agent_id)?;
    let agent_name = runs
        .settings()
        .agents
        .iter()
        .find(|agent| agent.id == agent_id)
        .map(|agent| agent.name.clone())
        .unwrap_or_default();
    let check_again = || {
        Button::new(place.id("check-again", agent_id))
            .small()
            .outline()
            .label(tr("agents.problem.check_again"))
            .on_click(|_, _, cx| with_runs(cx, |runs, cx| runs.detect(cx)))
    };
    let buttons = match &fix {
        AgentFix::UseWindows { name } => vec![use_windows_button(agent_id, name, place)],
        AgentFix::Install { url, .. } => {
            let url = *url;
            vec![
                Button::new(place.id("install", agent_id))
                    .small()
                    .primary()
                    .label(tr("agents.problem.install_page"))
                    .on_click(move |_, _, cx| app_base::open_link::open_url(cx, url)),
                check_again(),
            ]
        }
        AgentFix::EditSettings if place == Place::Settings => vec![check_again()],
        AgentFix::EditSettings => vec![
            Button::new(place.id("settings", agent_id))
                .small()
                .primary()
                .label(tr("agents.problem.open_settings"))
                .on_click(|_, _, cx| open_settings(cx)),
            check_again(),
        ],
    };
    Some(card(
        place,
        Some(problems::describe(&problem, &agent_name)),
        problems::advice(&problem, &fix),
        matches!(fix, AgentFix::UseWindows { .. }) && acts_without_asking(agent_id, cx),
        buttons,
    ))
}

/// For an agent in WSL that did not answer the test: the same agent on Windows, if there is one.
pub(super) fn windows_offer(agent_id: &str, cx: &App) -> Option<Div> {
    let runs = runs_handle(cx)?.read(cx);
    let agent = runs
        .settings()
        .agents
        .iter()
        .find(|agent| agent.id == agent_id)?;
    if !runs.can_use_windows(agent_id) {
        return None;
    }
    let program = agent.command_program();
    let name = agents::product_name(program);
    Some(card(
        Place::Settings,
        None,
        tr_with("agents.problem.advice_windows", &[("program", &name)]),
        acts_without_asking(agent_id, cx),
        vec![use_windows_button(agent_id, &name, Place::Settings)],
    ))
}
