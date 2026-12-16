mod chat_run;
pub mod demo;
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
pub mod kills;
pub mod mcp_bridge;
pub mod message_context;
pub mod problems;
pub mod runs;
pub mod session_options;
pub mod store;

use std::path::PathBuf;
use std::time::Duration;

use agents::{AgentAction, AgentProfile, AgentSettings, Environment};
pub use app_base::agents::{lanes, settings_problems};
use app_base::ui_locale::{tr, tr_with};
pub use app_ui_kit::{settings_controls, spinner};
use gpui_kit::*;

pub use runs::{
    AgentRun, AgentRuns, AgentRunsEvent, AgentRunsHandle, RunState, StartOptions, StartRequest,
    needs_dialog,
};

use crate::app_state::{AppHandle, AppState};

pub fn install(app: Entity<AppState>, cx: &mut App) {
    let runs = cx.new(|cx| AgentRuns::new(app, cx));
    cx.set_global(AgentRunsHandle(runs));
}

/// Looks at this computer for WSL and the agent programs, now and whenever the agents UI opens.
/// Separate from [`install`], so that tests do not depend on the computer they run on.
pub fn watch_machine(cx: &mut App) {
    if let Some(runs) = runs_handle(cx) {
        runs.update(cx, |runs, cx| {
            runs.set_detector(agents::Machine::detect, cx)
        });
    }
}

const MCP_POLL_INTERVAL: Duration = Duration::from_millis(100);
const MCP_WAIT_LIMIT: Duration = Duration::from_secs(5);
const MCP_CONFIG_FOLDER: &str = "agent-mcp";

fn mcp_config_directory() -> Option<PathBuf> {
    ::store::account::process()
        .data_local_dir()
        .map(|folder| folder.join(MCP_CONFIG_FOLDER))
}

pub fn runs_handle(cx: &App) -> Option<Entity<AgentRuns>> {
    cx.try_global::<AgentRunsHandle>()
        .map(|handle| handle.0.clone())
}

/// Chat profile for «Write with», or `None` when Microsoft Copilot is selected.
pub fn local_writer(cx: &App) -> Option<AgentProfile> {
    runs_handle(cx)?
        .read(cx)
        .settings()
        .write_with_profile()
        .cloned()
}

pub fn agents_enabled(cx: &App) -> bool {
    runs_handle(cx).is_some_and(|runs| !runs.read(cx).settings().actions.is_empty())
}

pub fn raise_notice(text: String, cx: &mut App) {
    let Some(handle) = cx.try_global::<AppHandle>() else {
        return;
    };
    handle
        .0
        .clone()
        .update(cx, |state, cx| state.raise_notice(text, None, cx));
}

pub fn start_run(
    action_id: &str,
    conversation_id: &str,
    message_id: &str,
    extra: &str,
    options: StartOptions,
    cx: &mut App,
) {
    let Some(runs) = runs_handle(cx) else {
        return;
    };
    let retry_of = options.retry_of;
    let started = runs.update(cx, |runs, cx| {
        let started =
            runs.start_with(action_id, conversation_id, message_id, extra, options, cx)?;
        if let Some(failed) = retry_of {
            runs.dismiss(failed, cx);
        }
        Ok::<u64, String>(started)
    });
    if let Err(error) = started {
        raise_notice(
            tr_with("agent_run.could_not_start", &[("error", error.as_str())]),
            cx,
        );
    }
}

pub fn start_run_when_mcp_ready(
    action_id: String,
    conversation_id: String,
    message_id: String,
    extra: String,
    options: StartOptions,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let mut waited = Duration::ZERO;
        while waited < MCP_WAIT_LIMIT && !cx.update(|cx| mcp_bridge::endpoint(cx).is_some()) {
            cx.background_executor().timer(MCP_POLL_INTERVAL).await;
            waited += MCP_POLL_INTERVAL;
        }
        cx.update(|cx| {
            if mcp_bridge::endpoint(cx).is_none() {
                raise_notice(
                    "MCP server is not running - the agent cannot reply".to_owned(),
                    cx,
                );
            }
            start_run(
                &action_id,
                &conversation_id,
                &message_id,
                &extra,
                options,
                cx,
            );
        });
    })
    .detach();
}

pub fn retry_run(run_id: u64, cx: &mut App) {
    let Some(runs) = runs_handle(cx) else {
        return;
    };
    runs.update(cx, |runs, cx| runs.retry_when_ready(run_id, cx));
}

pub fn delegate(request: StartRequest, cx: &mut App) {
    let Some(runs) = runs_handle(cx) else {
        return;
    };
    let action = runs
        .read(cx)
        .settings()
        .actions
        .iter()
        .find(|action| action.id == request.action_id)
        .cloned();
    let Some(action) = action else {
        return;
    };
    let allowed = mcp_bridge::chat_allowed(&request.conversation_id, cx);
    // The dialog says why the agent cannot run and how to fix it.
    let cannot_run = runs.read(cx).problem(&action.agent_id).is_some();
    let first_on_windows = runs.read(cx).first_run_on_windows(&action.agent_id);
    if cannot_run || first_on_windows || needs_dialog(&action, allowed) {
        runs.update(cx, |_, cx| cx.emit(AgentRunsEvent::StartRequested(request)));
    } else {
        start_run(
            &request.action_id,
            &request.conversation_id,
            &request.message_id,
            "",
            StartOptions::default(),
            cx,
        );
    }
}

pub fn open_settings(cx: &mut App) {
    if let Some(runs) = runs_handle(cx) {
        runs.update(cx, |_, cx| cx.emit(AgentRunsEvent::OpenSettings));
    }
}

/// True when "Open session" can do something: the run is known and its agent still
/// exists with an open session command. Codex, Cursor and Antigravity have none.
pub fn can_open_session(session_id: &str, cx: &App) -> bool {
    !session_id.is_empty()
        && runs_handle(cx).is_some_and(|runs| {
            let runs = runs.read(cx);
            runs.by_session(session_id)
                .is_some_and(|run| runs.can_open(run))
        })
}

pub fn open_session(session_id: &str, cx: &mut App) {
    let found = runs_handle(cx).and_then(|runs| {
        let runs = runs.read(cx);
        runs.by_session(session_id)
            .map(|run| (run.clone(), runs.settings().clone()))
    });
    match found {
        Some((run, settings)) => open_run_session(&run, &settings, cx),
        None => raise_notice(tr("agent_run.not_from_app"), cx),
    }
}

/// `settings` are the ones `AgentRuns` holds, as `can_open_session` reads them, so the button
/// and the click agree. They are passed in: `AgentRuns` may be updating when this runs.
fn open_run_session(run: &AgentRun, settings: &AgentSettings, cx: &mut App) {
    let Some(profile) = settings
        .agents
        .iter()
        .find(|profile| profile.id == run.agent_id)
    else {
        raise_notice(tr("agent_run.agent_gone"), cx);
        return;
    };
    if !run.lives_with(profile) {
        raise_notice(tr("agents.problem.session_elsewhere"), cx);
        return;
    }
    let action = AgentAction {
        working_dir: run.working_dir.clone(),
        ..AgentAction::default()
    };
    let invocation = match agents::open_session_invocation(profile, &action, &run.session_id) {
        Ok(invocation) => invocation,
        Err(error) => {
            raise_open_error(&crate::notice::errors::describe_invocation(&error), cx);
            return;
        }
    };
    // Finding the programs reads the `PATH`, which can be slow.
    let spawned = cx.background_executor().spawn(async move {
        let launch = agents::terminal_launch(invocation, agents::resolve_program);
        let mut command = std::process::Command::new(&launch.invocation.program);
        command.args(&launch.invocation.args);
        if let Some(folder) = &launch.invocation.cwd {
            command.current_dir(folder);
        }
        #[cfg(target_os = "linux")]
        app_base::linux_gpu::keep_from(&mut command);
        #[cfg(windows)]
        if launch.new_console {
            const CREATE_NEW_CONSOLE: u32 = 0x10;
            std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NEW_CONSOLE);
        }
        command.spawn().map(drop).map_err(|error| error.to_string())
    });
    cx.spawn(async move |cx| {
        if let Err(error) = spawned.await {
            cx.update(|cx| raise_open_error(&error, cx));
        }
    })
    .detach();
}

fn raise_open_error(error: &str, cx: &mut App) {
    raise_notice(tr_with("agent_run.could_not_open", &[("error", error)]), cx);
}

/// The two actions every new install starts with are stored under their English labels; while the
/// user has not renamed them they are shown in the UI language.
pub fn display_action_label(label: &str) -> String {
    match label {
        "Answer this" => tr("agent_run.action_answer"),
        "Build this" => tr("agent_run.action_build"),
        other => other.to_owned(),
    }
}

pub fn environment_label(environment: &Environment) -> String {
    match environment {
        Environment::Host => {
            if cfg!(windows) {
                "Windows".to_owned()
            } else {
                tr("agents.settings.host")
            }
        }
        Environment::Wsl { distro: None } => "WSL".to_owned(),
        Environment::Wsl {
            distro: Some(distro),
        } => tr_with("agent_run.wsl_distro", &[("distro", distro.as_str())]),
    }
}
