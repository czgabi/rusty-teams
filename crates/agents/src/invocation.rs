use std::path::{Path, PathBuf};

use crate::action::{AgentAction, BUILD_ID, claude_code_at, launched_through_wsl};
use crate::profile::{AgentProfile, Environment};
use crate::template::{UnknownPlaceholder, Values, placeholders_in, render, split_command};

const WSL_PROGRAM: &str = "wsl.exe";
const APP_STOP_SCRIPT: &str = r#"for p in $(pgrep -f -- "$1"); do c=$(tr '\0' ' ' </proc/$p/cmdline 2>/dev/null) || continue; case "$c" in *app-stop-marker*) continue;; esac; case "$c" in *" -p "*|*" --print "*) ;; *) continue;; esac; case "$c" in *--output-format*) ;; *) continue;; esac; case "$c" in *"--session-id $1 "*) kill -9 "$p";; *"--resume $1 "*) case "$c" in *--fork-session*) ;; *) kill -9 "$p";; esac;; esac; done"#;
const SESSION_FLAG: &str = "--session-id {session_id}";
const RESUME_FLAG: &str = "--resume {session_id}";
const WSL_SCRIPT: &str = r#"case "$1" in "~"*) dir="$HOME${1#\~}";; *) dir="$1";; esac; case "$dir" in */.rusty-teams/answer|*/.rusty-teams/build) mkdir -p "$dir";; esac; cd "$dir" && shift && exec "$@""#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpEndpoint {
    pub url: String,
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub run: Invocation,
    pub stop: Option<Invocation>,
    pub cleanup: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvocationError {
    #[error("the command is empty")]
    EmptyCommand,
    #[error(transparent)]
    UnknownPlaceholder(#[from] UnknownPlaceholder),
    #[error("cannot write the MCP config: {0}")]
    McpConfig(String),
    #[error("the agent command has no \"{SESSION_FLAG}\" to resume with")]
    CannotResume,
    #[error("the session id is not valid")]
    InvalidSessionId,
}

fn expand_home(path: &str) -> String {
    let remainder = match path.strip_prefix('~') {
        Some(remainder) if remainder.is_empty() || remainder.starts_with(['/', '\\']) => remainder,
        _ => return path.to_string(),
    };
    match std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        Ok(home) if cfg!(windows) => format!("{home}{}", remainder.replace('/', "\\")),
        Ok(home) => format!("{home}{remainder}"),
        Err(_) => path.to_string(),
    }
}

/// True for the home folder on this computer and the folders above it.
pub(crate) fn contains_home(folder: &str) -> bool {
    let folder = windows_path(folder).unwrap_or_else(|| folder.to_owned());
    let folder = plain_path(&expand_home(&folder));
    // Git Bash and some companies set a `HOME` that is not the Windows profile.
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .any(|home| plain_path(&home).starts_with(&folder))
}

/// The parts of a path in lower case, without `.`, `..` and empty ones.
fn plain_path(path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part.to_lowercase()),
        }
    }
    parts
}

fn mcp_config_json(endpoint: &McpEndpoint) -> String {
    serde_json::json!({
        "mcpServers": {
            "teams": {
                "type": "http",
                "url": endpoint.url,
                "headers": {"Authorization": format!("Bearer {}", endpoint.token)},
            }
        }
    })
    .to_string()
}

fn wsl_unc_rest(path: &str) -> Option<&str> {
    path.strip_prefix(r"\\wsl.localhost\")
        .or_else(|| path.strip_prefix(r"\\wsl$\"))
}

pub fn wsl_unc_distro(path: &str) -> Option<&str> {
    wsl_unc_rest(path).map(|rest| rest.split('\\').next().unwrap_or(rest))
}

pub fn linux_path(path: &str) -> String {
    match wsl_unc_rest(path) {
        Some(rest) => match rest.split_once('\\') {
            Some((_, relative)) => format!("/{}", relative.replace('\\', "/")),
            None => "/".to_owned(),
        },
        None => wsl_path(path),
    }
}

pub fn wsl_path(path: &str) -> String {
    let mut characters = path.chars();
    match (characters.next(), characters.next(), characters.next()) {
        (Some(drive), Some(':'), Some('/' | '\\')) if drive.is_ascii_alphabetic() => format!(
            "/mnt/{}/{}",
            drive.to_ascii_lowercase(),
            path[3..].replace('\\', "/")
        ),
        _ => path.to_string(),
    }
}

/// `~` is the Linux home in WSL and the Windows home there. Only the app's own folders do not care.
pub fn depends_on_home(folder: &str) -> bool {
    folder.starts_with('~') && !folder.starts_with("~/.rusty-teams/")
}

/// The Windows folder behind a WSL path, or `None` when it lies inside the Linux system.
pub fn windows_path(path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return Some(path.to_owned());
    }
    let rest = path.strip_prefix("/mnt/")?;
    let (drive, folder) = rest.split_once('/').unwrap_or((rest, ""));
    (drive.len() == 1 && drive.starts_with(|drive: char| drive.is_ascii_alphabetic())).then(|| {
        format!(
            "{}:\\{}",
            drive.to_ascii_uppercase(),
            folder.replace('/', "\\")
        )
    })
}

fn write_mcp_config(
    directory: &Path,
    session_id: &str,
    endpoint: &McpEndpoint,
) -> Result<PathBuf, InvocationError> {
    let to_error = |error: std::io::Error| InvocationError::McpConfig(error.to_string());
    std::fs::create_dir_all(directory).map_err(to_error)?;
    let path = directory.join(format!("mcp-{session_id}.json"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(to_error)?;
    std::io::Write::write_all(&mut file, mcp_config_json(endpoint).as_bytes()).map_err(to_error)?;
    Ok(path)
}

fn mcp_config_argument(flag: &str, path: &Path, environment: &Environment) -> String {
    let text = path.to_string_lossy();
    let text = match environment {
        Environment::Wsl { .. } if cfg!(windows) => wsl_path(&text),
        _ => text.into_owned(),
    };
    if flag.ends_with("additional-mcp-config") {
        format!("@{text}")
    } else {
        text
    }
}

fn wsl_prefix(environment: &Environment) -> Vec<String> {
    match environment {
        Environment::Wsl {
            distro: Some(distro),
        } => vec!["-d".to_string(), distro.clone()],
        _ => Vec::new(),
    }
}

fn working_directory(profile: &AgentProfile, action: &AgentAction) -> String {
    match profile.environment {
        Environment::Host => expand_home(&action.working_dir),
        Environment::Wsl { .. } => action.working_dir.clone(),
    }
}

/// Claude Code flags the app pins, whatever the action's args and the user's own Claude Code settings say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pins {
    Unpinned,
    /// Every action but Build, Answer and the user's own ones alike: they work on someone else's
    /// message. No built-in tools, no MCP server but `teams`, and the default permission mode, so the
    /// user's `defaultMode` and allow rules cannot widen it.
    Answer,
    /// Build is meant to edit files, but in `acceptEdits` unless the action names a mode itself, never
    /// in the user's `defaultMode`.
    Build,
}

/// The Answer pins. `--tools=` is one argument with an empty value: an empty argument of its own could get
/// lost on the way through `wsl.exe` and the shell. `--strict-mcp-config` keeps out every MCP server but
/// the run's own `teams` config, which is the app itself; `--no-chrome` keeps out Claude in Chrome, which
/// strict mode does not. `--disable-slash-commands` keeps out the user's skills and commands.
/// `mcp__teams` needs no approval, as with the default Answer args.
const ANSWER_PINS: [&str; 7] = [
    "--permission-mode",
    "default",
    "--tools=",
    "--strict-mcp-config",
    "--no-chrome",
    "--disable-slash-commands",
    "--allowedTools=mcp__teams",
];
const BUILD_PINS: [&str; 2] = ["--permission-mode", "acceptEdits"];

/// The pins for a run, and where Claude Code sits in the command: the pins go right after it.
fn pins_for(profile: &AgentProfile, action: &AgentAction) -> (Pins, usize) {
    let Some(at) = claude_code_at(&split_command(&profile.command)) else {
        return (Pins::Unpinned, 0);
    };
    let pins = if action.id == BUILD_ID {
        Pins::Build
    } else {
        Pins::Answer
    };
    (pins, at)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlagValues {
    None,
    One,
    List,
}

/// The values a Claude Code flag that could widen an Answer run takes, if `name` is one. `--tools` and
/// `--mcp-config` add up when repeated, so a pin could not undo them. A bare `--` would turn the
/// `--mcp-config` after it into plain text.
fn widening_flag_values(name: &str) -> Option<FlagValues> {
    match name {
        "--" | "--dangerously-skip-permissions" | "--allow-dangerously-skip-permissions" => {
            Some(FlagValues::None)
        }
        "--chrome" | "--ide" => Some(FlagValues::None),
        // An agent's own `mcpServers` load even with `--strict-mcp-config`.
        "--agent" | "--agents" => Some(FlagValues::One),
        "--permission-mode" => Some(FlagValues::One),
        // More settings, plugins, folders or system prompt text than the pins allow for.
        "--settings"
        | "--setting-sources"
        | "--plugin-dir"
        | "--plugin-url"
        | "--system-prompt"
        | "--system-prompt-file"
        | "--append-system-prompt"
        | "--append-system-prompt-file" => Some(FlagValues::One),
        "--tools" | "--mcp-config" | "--add-dir" => Some(FlagValues::List),
        _ => None,
    }
}

/// Drops the flags that would widen an Answer run, with their values, read the way Claude Code reads
/// them: `--flag=value` holds its value, `--flag value` takes the next argument, and a list flag also
/// takes the arguments after it up to the next option.
fn without_widening_flags(tokens: Vec<String>) -> Vec<String> {
    let mut kept = Vec::with_capacity(tokens.len());
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        let (name, inline_value) = match token.split_once('=') {
            Some((name, _)) => (name, true),
            None => (token.as_str(), false),
        };
        let Some(values) = widening_flag_values(name) else {
            kept.push(token);
            continue;
        };
        if inline_value || values == FlagValues::None {
            continue;
        }
        tokens.next();
        if values == FlagValues::List {
            while tokens
                .next_if(|next| next.len() < 2 || !next.starts_with('-'))
                .is_some()
            {}
        }
    }
    kept
}

/// True when the args pick a permission mode themselves.
fn names_a_permission_mode(tokens: &[String]) -> bool {
    tokens.iter().any(|token| {
        let name = token
            .split_once('=')
            .map_or(token.as_str(), |(name, _)| name);
        matches!(name, "--permission-mode" | "--dangerously-skip-permissions")
    })
}

/// The prompt starts with text from other people; a leading dash would make the CLI read it as an option.
fn never_an_option(prompt: &str) -> String {
    if prompt.starts_with('-') {
        format!(" {prompt}")
    } else {
        prompt.to_string()
    }
}

pub fn build_invocation(
    profile: &AgentProfile,
    action: &AgentAction,
    prompt: &str,
    session_id: &str,
    mcp: Option<&McpEndpoint>,
    mcp_config_directory: Option<&Path>,
) -> Result<RunPlan, InvocationError> {
    let working_dir = working_directory(profile, action);
    let values = Values {
        session_id: session_id.to_string(),
        agent: profile.id.clone(),
        prompt: never_an_option(prompt),
        cwd: working_dir.clone(),
        ..Values::default()
    };
    let (pins, claude_at) = pins_for(profile, action);
    let mut raw_tokens: Vec<String> = split_command(&profile.command)
        .into_iter()
        .chain(split_command(action.extra_args_for(profile)))
        .collect();
    if raw_tokens.is_empty() {
        return Err(InvocationError::EmptyCommand);
    }
    if pins == Pins::Answer {
        // Only Claude Code's own args: a launcher's, such as `wsl -d <distro>`, stay.
        let args = raw_tokens.split_off(claude_at + 1);
        raw_tokens.extend(without_widening_flags(args));
    }
    let uses_prompt_placeholder = raw_tokens
        .iter()
        .any(|token| placeholders_in(token).iter().any(|name| name == "prompt"));
    let mut tokens = raw_tokens
        .iter()
        .map(|token| render(token, &values))
        .collect::<Result<Vec<_>, _>>()?;
    let mut pinned: Vec<String> = match pins {
        Pins::Answer => ANSWER_PINS.map(String::from).to_vec(),
        Pins::Build if !names_a_permission_mode(&raw_tokens) => {
            BUILD_PINS.map(String::from).to_vec()
        }
        Pins::Build | Pins::Unpinned => Vec::new(),
    };
    let mut cleanup = Vec::new();
    if let Some(endpoint) = mcp
        && let Some(directory) = mcp_config_directory
        && !profile.mcp_config_flag.is_empty()
    {
        let path = write_mcp_config(directory, session_id, endpoint)?;
        let mut argument =
            mcp_config_argument(&profile.mcp_config_flag, &path, &profile.environment);
        // `wsl -e claude` on a Windows host profile: Claude Code runs in Linux and needs the /mnt path.
        if profile.environment == Environment::Host
            && pins != Pins::Unpinned
            && launched_through_wsl(&split_command(&profile.command), claude_at)
        {
            argument = wsl_path(&argument);
        }
        if pins == Pins::Unpinned {
            tokens.push(profile.mcp_config_flag.clone());
            tokens.push(argument);
        } else {
            // One token, so the list flag takes no argument after it.
            pinned.push(format!("{}={argument}", profile.mcp_config_flag));
        }
        cleanup.push(path);
    }
    // Right after Claude Code: an option at the end of the args that lacks its value would take the
    // first pin as its value, and a bare `--` would turn the pins into plain text.
    tokens.splice(claude_at + 1..claude_at + 1, pinned);
    let stdin = (!uses_prompt_placeholder).then(|| prompt.to_string());

    match &profile.environment {
        Environment::Host => {
            let mut tokens = tokens.into_iter();
            let program = tokens.next().ok_or(InvocationError::EmptyCommand)?;
            Ok(RunPlan {
                run: Invocation {
                    program,
                    args: tokens.collect(),
                    cwd: Some(PathBuf::from(working_dir)),
                    stdin,
                },
                stop: None,
                cleanup,
            })
        }
        Environment::Wsl { .. } => {
            let mut args = wsl_prefix(&profile.environment);
            args.extend(
                ["-e", "sh", "-lc", WSL_SCRIPT, "sh"]
                    .into_iter()
                    .map(String::from),
            );
            args.push(working_dir);
            args.extend(tokens);
            Ok(RunPlan {
                run: Invocation {
                    program: WSL_PROGRAM.to_string(),
                    args,
                    cwd: None,
                    stdin,
                },
                stop: Some(app_stop_invocation(&profile.environment, session_id)),
                cleanup,
            })
        }
    }
}

fn app_stop_invocation(environment: &Environment, session_id: &str) -> Invocation {
    let mut args = wsl_prefix(environment);
    args.extend(["-e", "sh", "-c", APP_STOP_SCRIPT, "sh", session_id].map(String::from));
    Invocation {
        program: WSL_PROGRAM.to_string(),
        args,
        cwd: None,
        stdin: None,
    }
}

pub fn wsl_stop_invocation(environment: &Environment, session_id: &str) -> Option<Invocation> {
    (matches!(environment, Environment::Wsl { .. }) && is_plain_session_id(session_id))
        .then(|| app_stop_invocation(environment, session_id))
}

fn is_plain_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

pub fn kill_process_invocation(process_id: u32, session_id: &str) -> Option<Invocation> {
    if !is_plain_session_id(session_id) {
        return None;
    }
    if cfg!(windows) {
        let script = format!(
            "$p = Get-CimInstance Win32_Process -Filter 'ProcessId={process_id}'; if ($p -and $p.CommandLine -like '*{session_id}*') {{ taskkill /PID {process_id} /T /F }}"
        );
        return Some(Invocation {
            program: "powershell".to_string(),
            args: ["-NoProfile", "-Command", &script]
                .map(String::from)
                .to_vec(),
            cwd: None,
            stdin: None,
        });
    }
    Some(Invocation {
        program: "sh".to_string(),
        args: [
            "-c",
            r#"grep -qaF -- "$2" "/proc/$1/cmdline" && kill -9 "$1""#,
            "sh",
            &process_id.to_string(),
            session_id,
        ]
        .map(String::from)
        .to_vec(),
        cwd: None,
        stdin: None,
    })
}

pub fn supports_resume(profile: &AgentProfile) -> bool {
    profile.is_command() && profile.command.contains(SESSION_FLAG)
}

pub fn resume_invocation(
    profile: &AgentProfile,
    action: &AgentAction,
    prompt: &str,
    session_id: &str,
    mcp: Option<&McpEndpoint>,
    mcp_config_directory: Option<&Path>,
) -> Result<RunPlan, InvocationError> {
    resume_with_flag(
        profile,
        action,
        prompt,
        session_id,
        RESUME_FLAG,
        mcp,
        mcp_config_directory,
    )
}

fn resume_with_flag(
    profile: &AgentProfile,
    action: &AgentAction,
    prompt: &str,
    session_id: &str,
    flag: &str,
    mcp: Option<&McpEndpoint>,
    mcp_config_directory: Option<&Path>,
) -> Result<RunPlan, InvocationError> {
    if !supports_resume(profile) {
        return Err(InvocationError::CannotResume);
    }
    if !is_plain_session_id(session_id) {
        return Err(InvocationError::InvalidSessionId);
    }
    let resuming_profile = AgentProfile {
        command: profile.command.replace(SESSION_FLAG, flag),
        ..profile.clone()
    };
    build_invocation(
        &resuming_profile,
        action,
        prompt,
        session_id,
        mcp,
        mcp_config_directory,
    )
}

pub fn open_session_invocation(
    profile: &AgentProfile,
    action: &AgentAction,
    session_id: &str,
) -> Result<Invocation, InvocationError> {
    let values = Values {
        session_id: session_id.to_string(),
        agent: profile.id.clone(),
        cwd: working_directory(profile, action),
        ..Values::default()
    };
    let mut tokens = split_command(&profile.open_session_command)
        .iter()
        .map(|token| render(token, &values))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter();
    let program = tokens.next().ok_or(InvocationError::EmptyCommand)?;
    Ok(Invocation {
        program,
        args: tokens.collect(),
        cwd: None,
        stdin: None,
    })
}

/// How to show an "Open session" command to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLaunch {
    pub invocation: Invocation,
    /// Windows opens a plain console window for it.
    pub new_console: bool,
}

/// Windows Terminal may be missing (Windows 10, or removed by the company), and it searches only
/// the `PATH` for the program to run. So that program gets its full path, and without Windows
/// Terminal it runs in a console window of its own.
pub fn terminal_launch(
    invocation: Invocation,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> TerminalLaunch {
    /// Commands of wt.exe itself, which can stand where a program is expected.
    const OWN_COMMANDS: [&str; 6] = ["new-tab", "nt", "split-pane", "sp", "focus-tab", "ft"];
    let keep = |invocation| TerminalLaunch {
        invocation,
        new_console: false,
    };
    if !crate::settings::runs_windows_terminal(&invocation.program) {
        return keep(invocation);
    }
    let (folder, start) = match invocation.args.as_slice() {
        [flag, folder, ..] if flag == "-d" => (Some(PathBuf::from(folder)), 2),
        _ => (None, 0),
    };
    let Some(program) = invocation
        .args
        .get(start)
        .filter(|program| !program.starts_with('-') && !OWN_COMMANDS.contains(&program.as_str()))
    else {
        return keep(invocation);
    };
    let program = match resolve(program) {
        Some(found) if program != WSL_PROGRAM => found.to_string_lossy().into_owned(),
        _ => program.clone(),
    };
    if resolve(&invocation.program).is_some() {
        let mut invocation = invocation;
        invocation.args[start] = program;
        return keep(invocation);
    }
    TerminalLaunch {
        invocation: Invocation {
            program,
            args: invocation.args[start + 1..].to_vec(),
            cwd: folder,
            stdin: None,
        },
        new_console: true,
    }
}

pub fn version_check_invocation(profile: &AgentProfile) -> Invocation {
    let program = split_command(&profile.command)
        .into_iter()
        .next()
        .unwrap_or_default();
    match &profile.environment {
        Environment::Host => Invocation {
            program,
            args: vec!["--version".to_string()],
            cwd: None,
            stdin: None,
        },
        Environment::Wsl { .. } => {
            let mut args = wsl_prefix(&profile.environment);
            args.extend(
                ["-e", "sh", "-lc", WSL_SCRIPT, "sh", "~"]
                    .into_iter()
                    .map(String::from),
            );
            args.push(program);
            args.push("--version".to_string());
            Invocation {
                program: WSL_PROGRAM.to_string(),
                args,
                cwd: None,
                stdin: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_invocation_has_exact_args() {
        let mut profile = AgentProfile::claude_wsl();
        profile.environment = Environment::Wsl {
            distro: Some("Ubuntu".to_string()),
        };
        let action = AgentAction::answer_this("claude");
        let plan = build_invocation(&profile, &action, "hi there", "sid-1", None, None).unwrap();
        let expected_args: Vec<String> = [
            "-d",
            "Ubuntu",
            "-e",
            "sh",
            "-lc",
            WSL_SCRIPT,
            "sh",
            "~/.rusty-teams/answer",
            "claude",
            "--permission-mode",
            "default",
            "--tools=",
            "--strict-mcp-config",
            "--no-chrome",
            "--disable-slash-commands",
            "--allowedTools=mcp__teams",
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--session-id",
            "sid-1",
            "--allowedTools",
            "mcp__teams",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(plan.run.program, "wsl.exe");
        assert_eq!(plan.run.args, expected_args);
        assert_eq!(plan.run.cwd, None);
        assert_eq!(plan.run.stdin.as_deref(), Some("hi there"));
        let stop = plan.stop.unwrap();
        assert_eq!(stop.program, "wsl.exe");
        assert_eq!(
            stop.args,
            [
                "-d",
                "Ubuntu",
                "-e",
                "sh",
                "-c",
                APP_STOP_SCRIPT,
                "sh",
                "sid-1"
            ]
            .map(String::from)
        );
    }

    #[test]
    fn prompt_placeholder_goes_in_args_without_stdin() {
        let profile = AgentProfile::copilot_wsl();
        let action = AgentAction::answer_this("copilot");
        let plan = build_invocation(&profile, &action, "a b\nc", "sid-2", None, None).unwrap();
        assert_eq!(plan.run.stdin, None);
        assert_eq!(plan.run.args[..2], ["-e".to_string(), "sh".to_string()]);
        let prompt_position = plan.run.args.iter().position(|arg| arg == "-p").unwrap() + 1;
        assert_eq!(plan.run.args[prompt_position], "a b\nc");
    }

    #[test]
    fn copilot_runs_without_claude_only_flags() {
        for action in [
            AgentAction::answer_this("copilot"),
            AgentAction::build_this("copilot"),
        ] {
            let plan = build_invocation(
                &AgentProfile::copilot_host(),
                &action,
                "p",
                "sid",
                None,
                None,
            )
            .unwrap();
            assert!(
                plan.run
                    .args
                    .iter()
                    .any(|arg| arg.starts_with("--allow-tool="))
            );
            for claude_only in ["--allowedTools", "--permission-mode"] {
                assert!(
                    !plan.run.args.iter().any(|arg| arg == claude_only),
                    "{claude_only}"
                );
            }
        }
    }

    #[test]
    fn a_prompt_from_a_sender_never_reads_as_an_option() {
        let profile = AgentProfile::copilot_wsl();
        let action = AgentAction::answer_this("copilot");
        let prompt = "--allow-all-tools do it";
        let plan = build_invocation(&profile, &action, prompt, "sid-3", None, None).unwrap();
        let prompt_position = plan.run.args.iter().position(|arg| arg == "-p").unwrap() + 1;
        assert_eq!(plan.run.args[prompt_position], " --allow-all-tools do it");
    }

    #[test]
    fn host_invocation_expands_home() {
        let mut action = AgentAction::build_this("claude-host");
        action.working_dir = "~/work".to_string();
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &action,
            "p",
            "sid-3",
            None,
            None,
        )
        .unwrap();
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap();
        assert_eq!(plan.run.program, "claude");
        assert_eq!(plan.run.cwd, Some(PathBuf::from(format!("{home}/work"))));
        assert_eq!(plan.run.stdin.as_deref(), Some("p"));
        assert!(
            plan.run
                .args
                .ends_with(&["--permission-mode".to_string(), "acceptEdits".to_string()])
        );
        assert_eq!(plan.stop, None);
    }

    fn endpoint() -> McpEndpoint {
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".to_string(),
            token: "tok".to_string(),
        }
    }

    #[test]
    fn mcp_endpoint_writes_a_config_file_and_passes_its_path() {
        let directory = tempfile::tempdir().unwrap();
        let action = AgentAction::answer_this("claude");
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &action,
            "p",
            "sid",
            Some(&endpoint()),
            Some(directory.path()),
        )
        .unwrap();
        let expected_path = directory.path().join("mcp-sid.json");
        assert!(
            plan.run
                .args
                .contains(&format!("--mcp-config={}", expected_path.to_string_lossy()))
        );
        assert_eq!(plan.cleanup, vec![expected_path.clone()]);
        assert!(plan.run.args.contains(&"--strict-mcp-config".to_string()));
        assert!(!plan.run.args.iter().any(|arg| arg.contains("tok")));
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&expected_path).unwrap()).unwrap();
        let server = &json["mcpServers"]["teams"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["url"], "http://127.0.0.1:9/mcp");
        assert_eq!(server["headers"]["Authorization"], "Bearer tok");
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(&expected_path).unwrap().permissions()
            ) & 0o777,
            0o600
        );
    }

    #[test]
    fn mcp_flag_is_omitted_without_endpoint_or_directory() {
        let directory = tempfile::tempdir().unwrap();
        let action = AgentAction::answer_this("claude");
        let profile = AgentProfile::claude_host();
        let without_endpoint =
            build_invocation(&profile, &action, "p", "sid", None, Some(directory.path())).unwrap();
        assert!(
            !without_endpoint
                .run
                .args
                .iter()
                .any(|arg| arg.starts_with("--mcp-config"))
        );
        let without_directory =
            build_invocation(&profile, &action, "p", "sid", Some(&endpoint()), None).unwrap();
        assert!(
            !without_directory
                .run
                .args
                .iter()
                .any(|arg| arg.starts_with("--mcp-config"))
        );
        assert!(without_directory.cleanup.is_empty());
    }

    #[test]
    fn copilot_takes_the_config_path_with_an_at_prefix() {
        let directory = tempfile::tempdir().unwrap();
        let action = AgentAction::answer_this("copilot");
        let plan = build_invocation(
            &AgentProfile::copilot_wsl(),
            &action,
            "p",
            "sid",
            Some(&endpoint()),
            Some(directory.path()),
        )
        .unwrap();
        let flag_position = plan
            .run
            .args
            .iter()
            .position(|arg| arg == "--additional-mcp-config")
            .unwrap();
        // copilot runs under WSL on Windows hosts and gets the /mnt/... form there;
        // wsl_path leaves other platforms' paths alone.
        assert_eq!(
            plan.run.args[flag_position + 1],
            format!(
                "@{}",
                wsl_path(&directory.path().join("mcp-sid.json").to_string_lossy())
            )
        );
    }

    #[test]
    fn windows_paths_translate_to_the_wsl_mount() {
        assert_eq!(
            wsl_path(r"C:\Users\x\AppData\mcp-1.json"),
            "/mnt/c/Users/x/AppData/mcp-1.json"
        );
        assert_eq!(wsl_path("D:/data/mcp.json"), "/mnt/d/data/mcp.json");
        assert_eq!(wsl_path("/tmp/mcp.json"), "/tmp/mcp.json");
        assert_eq!(wsl_path("relative/mcp.json"), "relative/mcp.json");
    }

    #[test]
    fn wsl_folders_on_a_drive_have_a_windows_path() {
        assert_eq!(
            windows_path("/mnt/c/Work/app").as_deref(),
            Some(r"C:\Work\app")
        );
        assert_eq!(windows_path("/mnt/d").as_deref(), Some("D:\\"));
        assert_eq!(windows_path("~/repo").as_deref(), Some("~/repo"));
        assert_eq!(windows_path(r"C:\Work").as_deref(), Some(r"C:\Work"));
        assert_eq!(windows_path("/home/me/repo"), None);
        assert_eq!(windows_path("/mnt/wslg/x"), None);
    }

    #[test]
    fn the_home_folder_is_found_in_every_spelling() {
        for folder in ["~", "~/", "~/.", "~/work/..", "~/.."] {
            assert!(contains_home(folder), "{folder}");
        }
        for folder in ["~/work", crate::BUILD_WORKING_DIR] {
            assert!(!contains_home(folder), "{folder}");
        }
        assert_eq!(plain_path(r"C:\Users\\Me\x\.."), ["c:", "users", "me"]);
    }

    #[test]
    fn agent_placeholder_renders_profile_id() {
        let mut profile = AgentProfile::claude_host();
        profile.command = "tool --agent {agent}".to_string();
        let mut action = AgentAction::build_this("x");
        action.extra_args = String::new();
        let plan = build_invocation(&profile, &action, "p", "s", None, None).unwrap();
        assert_eq!(plan.run.args, ["--agent", "claude-host"].map(String::from));
    }

    #[test]
    fn empty_command_is_an_error() {
        let mut profile = AgentProfile::claude_host();
        profile.command = String::new();
        let mut action = AgentAction::build_this("x");
        action.extra_args = String::new();
        assert_eq!(
            build_invocation(&profile, &action, "p", "s", None, None),
            Err(InvocationError::EmptyCommand)
        );
    }

    #[test]
    fn open_session_renders_cwd_and_session() {
        let action = AgentAction::build_this("claude");
        let invocation =
            open_session_invocation(&AgentProfile::claude_wsl(), &action, "sid-4").unwrap();
        assert_eq!(invocation.program, "wt.exe");
        assert_eq!(
            invocation.args,
            [
                "wsl.exe",
                "--cd",
                "~/.rusty-teams/build",
                "-e",
                "sh",
                "-lc",
                "exec claude --resume sid-4"
            ]
            .map(String::from)
        );
    }

    #[test]
    fn a_session_opens_without_windows_terminal() {
        let args = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_owned()).collect()
        };
        let host = Invocation {
            program: "wt.exe".to_owned(),
            args: args(&["-d", "C:/work", "claude", "--resume", "sid"]),
            cwd: None,
            stdin: None,
        };
        let claude = PathBuf::from("C:/bin/claude.exe");
        let with_terminal = terminal_launch(host.clone(), |program| match program {
            "wt.exe" => Some(PathBuf::from("C:/apps/wt.exe")),
            _ => Some(claude.clone()),
        });
        assert!(!with_terminal.new_console);
        assert_eq!(with_terminal.invocation.program, "wt.exe");
        assert_eq!(
            with_terminal.invocation.args,
            args(&["-d", "C:/work", "C:/bin/claude.exe", "--resume", "sid"])
        );
        let without = terminal_launch(host, |program| {
            (program == "claude").then(|| claude.clone())
        });
        assert!(without.new_console);
        assert_eq!(without.invocation.program, "C:/bin/claude.exe");
        assert_eq!(without.invocation.args, args(&["--resume", "sid"]));
        assert_eq!(without.invocation.cwd, Some(PathBuf::from("C:/work")));

        let wsl = Invocation {
            program: "wt.exe".to_owned(),
            args: args(&["wsl.exe", "--cd", "~", "-e", "claude"]),
            cwd: None,
            stdin: None,
        };
        let without = terminal_launch(wsl, |_| None);
        assert_eq!(without.invocation.program, "wsl.exe");
        assert_eq!(
            without.invocation.args,
            args(&["--cd", "~", "-e", "claude"])
        );

        // Other forms of wt.exe and other terminals stay as the user wrote them.
        for (program, first) in [("wt.exe", "new-tab"), ("wt.exe", "-w"), ("kitty", "claude")] {
            let own = Invocation {
                program: program.to_owned(),
                args: args(&[first, "x"]),
                cwd: None,
                stdin: None,
            };
            let launch = terminal_launch(own.clone(), |_| None);
            assert_eq!(launch.invocation, own);
            assert!(!launch.new_console);
        }
    }

    #[test]
    fn version_check_runs_the_first_token_in_the_same_environment() {
        let host = version_check_invocation(&AgentProfile::claude_host());
        assert_eq!(host.program, "claude");
        assert_eq!(host.args, ["--version"].map(String::from));
        let mut wsl_profile = AgentProfile::claude_wsl();
        wsl_profile.environment = Environment::Wsl {
            distro: Some("Ubuntu".to_string()),
        };
        let wsl = version_check_invocation(&wsl_profile);
        assert_eq!(wsl.program, "wsl.exe");
        assert_eq!(
            wsl.args,
            [
                "-d",
                "Ubuntu",
                "-e",
                "sh",
                "-lc",
                WSL_SCRIPT,
                "sh",
                "~",
                "claude",
                "--version"
            ]
            .map(String::from)
        );
    }

    #[test]
    fn resume_swaps_the_session_flag_and_keeps_the_extra_args() {
        let mut profile = AgentProfile::claude_wsl();
        profile.environment = Environment::Wsl {
            distro: Some("Ubuntu".to_string()),
        };
        let action = AgentAction::answer_this("claude");
        let plan = resume_invocation(&profile, &action, "go on", "sid-9", None, None).unwrap();
        let expected_args: Vec<String> = [
            "-d",
            "Ubuntu",
            "-e",
            "sh",
            "-lc",
            WSL_SCRIPT,
            "sh",
            "~/.rusty-teams/answer",
            "claude",
            "--permission-mode",
            "default",
            "--tools=",
            "--strict-mcp-config",
            "--no-chrome",
            "--disable-slash-commands",
            "--allowedTools=mcp__teams",
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--resume",
            "sid-9",
            "--allowedTools",
            "mcp__teams",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(plan.run.args, expected_args);
        assert_eq!(plan.run.stdin.as_deref(), Some("go on"));
        assert_eq!(
            plan.stop.unwrap().args,
            [
                "-d",
                "Ubuntu",
                "-e",
                "sh",
                "-c",
                APP_STOP_SCRIPT,
                "sh",
                "sid-9"
            ]
            .map(String::from)
        );
    }

    #[test]
    fn resume_on_the_host_keeps_the_permission_mode() {
        let action = AgentAction::build_this("claude-host");
        let plan = resume_invocation(
            &AgentProfile::claude_host(),
            &action,
            "go on",
            "sid-8",
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.run.program, "claude");
        assert!(!plan.run.args.contains(&"--session-id".to_string()));
        assert!(
            plan.run
                .args
                .windows(2)
                .any(|pair| pair == ["--resume", "sid-8"])
        );
        assert!(
            plan.run
                .args
                .ends_with(&["--permission-mode".to_string(), "acceptEdits".to_string()])
        );
        assert_eq!(plan.stop, None);
    }

    #[test]
    fn resume_rejects_a_session_id_that_is_not_plain() {
        let action = AgentAction::answer_this("claude");
        assert!(matches!(
            resume_invocation(
                &AgentProfile::claude_wsl(),
                &action,
                "x",
                "a b; rm",
                None,
                None
            ),
            Err(InvocationError::InvalidSessionId)
        ));
    }

    #[test]
    fn linux_path_maps_drives_and_wsl_unc_paths() {
        assert_eq!(linux_path(r"C:\Users\dd\repo"), "/mnt/c/Users/dd/repo");
        assert_eq!(
            linux_path(r"\\wsl.localhost\Ubuntu\home\daniel\repo"),
            "/home/daniel/repo"
        );
        assert_eq!(linux_path(r"\\wsl$\Ubuntu\home"), "/home");
        assert_eq!(linux_path(r"\\wsl.localhost\Ubuntu"), "/");
        assert_eq!(
            wsl_unc_distro(r"\\wsl.localhost\Ubuntu\home"),
            Some("Ubuntu")
        );
        assert_eq!(wsl_unc_distro(r"\\wsl$\Debian"), Some("Debian"));
        assert_eq!(wsl_unc_distro(r"C:\Users"), None);
        assert_eq!(linux_path("/home/daniel"), "/home/daniel");
    }

    #[test]
    fn copilot_resumes_with_the_prompt_in_its_args() {
        let action = AgentAction::answer_this("copilot");
        let plan = resume_invocation(
            &AgentProfile::copilot_wsl(),
            &action,
            "go on",
            "sid-7",
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.run.stdin, None);
        assert!(
            plan.run
                .args
                .windows(2)
                .any(|pair| pair == ["--resume", "sid-7"])
        );
        assert!(plan.run.args.contains(&"go on".to_string()));
    }

    #[test]
    fn kill_refuses_a_session_id_that_is_not_plain() {
        assert_eq!(kill_process_invocation(1, ""), None);
        assert_eq!(kill_process_invocation(1, "a'; rm -rf /; '"), None);
        assert_eq!(kill_process_invocation(1, "a b"), None);
    }

    #[cfg(windows)]
    #[test]
    fn kill_checks_the_command_line_before_taskkill() {
        let invocation = kill_process_invocation(4242, "abc-123").unwrap();
        assert_eq!(invocation.program, "powershell");
        assert_eq!(
            invocation.args[..2],
            ["-NoProfile", "-Command"].map(String::from)
        );
        let script = &invocation.args[2];
        assert!(script.contains("ProcessId=4242"));
        assert!(script.contains("-like '*abc-123*'"));
        assert!(script.contains("taskkill /PID 4242 /T /F"));
    }

    #[cfg(unix)]
    mod unix_kill {
        use super::super::*;

        // `; true` keeps the shell alive. Bash, unlike dash, execs a lone simple command
        // in place, so `/proc/<pid>/cmdline` would read `sleep 30` and lose the arguments
        // the stop scripts match on. The `sleep` outlives a killed shell, so it must not
        // hold the test's output open.
        const SLEEPER: &str = "sleep 30 </dev/null >/dev/null 2>&1; true";

        fn spawn_agent_like(arguments: &[&str]) -> std::process::Child {
            std::process::Command::new("sh")
                .args(["-c", SLEEPER, "claude"])
                .args(arguments)
                .spawn()
                .unwrap()
        }

        fn run_app_stop(session_id: &str) {
            std::process::Command::new("sh")
                .args(["-c", APP_STOP_SCRIPT, "sh", session_id])
                .status()
                .unwrap();
        }

        fn is_running(child: &mut std::process::Child) -> bool {
            child.try_wait().unwrap().is_none()
        }

        #[cfg_attr(target_os = "macos", ignore = "the stop script reads /proc cmdline")]
        #[test]
        fn the_app_stop_matches_by_the_role_of_the_session_id() {
            let session = uuid::Uuid::new_v4().to_string();
            let fork_id = uuid::Uuid::new_v4().to_string();
            let mut headless = spawn_agent_like(&[
                "--print",
                "--resume",
                &session,
                "--output-format",
                "stream-json",
            ]);
            let mut fork = spawn_agent_like(&[
                "-p",
                "--output-format",
                "stream-json",
                "--resume",
                &session,
                "--fork-session",
                "--session-id",
                &fork_id,
            ]);
            let mut terminal = spawn_agent_like(&["--resume", &session]);
            std::thread::sleep(std::time::Duration::from_millis(200));
            run_app_stop(&session);
            assert!(headless.wait().is_ok_and(|status| !status.success()));
            assert!(is_running(&mut fork));
            assert!(is_running(&mut terminal));
            run_app_stop(&fork_id);
            assert!(fork.wait().is_ok_and(|status| !status.success()));
            assert!(is_running(&mut terminal));
            terminal.kill().unwrap();
            terminal.wait().unwrap();
        }

        #[test]
        fn a_running_stop_script_is_never_killed_by_another() {
            let session = uuid::Uuid::new_v4().to_string();
            let mut lookalike = std::process::Command::new("sh")
                .args([
                    "-c",
                    // Only the marker: the whole script also holds `--fork-session`,
                    // which skips the kill on its own.
                    &format!("{SLEEPER} # app-stop-marker"),
                    "sh",
                    "-p",
                    "--output-format",
                    "--resume",
                    &session,
                ])
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            run_app_stop(&session);
            assert!(is_running(&mut lookalike));
            lookalike.kill().unwrap();
            lookalike.wait().unwrap();
        }

        fn spawn_sleeper(label: &str) -> std::process::Child {
            std::process::Command::new("sh")
                .args(["-c", SLEEPER, label])
                .spawn()
                .unwrap()
        }

        fn run_kill(process_id: u32, session_id: &str) {
            let invocation = kill_process_invocation(process_id, session_id).unwrap();
            std::process::Command::new(invocation.program)
                .args(invocation.args)
                .status()
                .unwrap();
        }

        #[cfg_attr(target_os = "macos", ignore = "the stop script reads /proc cmdline")]
        #[test]
        fn kills_a_process_whose_command_line_has_the_session_id() {
            let mut child = spawn_sleeper("fake-session-1");
            run_kill(child.id(), "fake-session-1");
            let status = child.wait().unwrap();
            assert!(!status.success());
        }

        #[test]
        fn leaves_a_process_without_the_session_id_alone() {
            let mut child = spawn_sleeper("other-session");
            run_kill(child.id(), "fake-session-2");
            assert!(child.try_wait().unwrap().is_none());
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    fn pinned_mode(args: &[String]) -> Vec<&str> {
        args.windows(2)
            .filter(|pair| pair[0] == "--permission-mode")
            .map(|pair| pair[1].as_str())
            .collect()
    }

    fn answer_plans(action: &AgentAction, directory: &Path) -> Vec<RunPlan> {
        let mut wsl = AgentProfile::claude_wsl();
        wsl.environment = Environment::Wsl {
            distro: Some("Ubuntu".to_string()),
        };
        let mut plans = Vec::new();
        for profile in [AgentProfile::claude_host(), wsl] {
            plans.push(
                build_invocation(
                    &profile,
                    action,
                    "p",
                    "sid-a",
                    Some(&endpoint()),
                    Some(directory),
                )
                .unwrap(),
            );
            plans.push(
                resume_invocation(
                    &profile,
                    action,
                    "go on",
                    "sid-a",
                    Some(&endpoint()),
                    Some(directory),
                )
                .unwrap(),
            );
        }
        plans
    }

    #[test]
    fn answer_runs_always_carry_the_pins() {
        let directory = tempfile::tempdir().unwrap();
        for plan in answer_plans(&AgentAction::answer_this("claude"), directory.path()) {
            let args = &plan.run.args;
            assert_eq!(pinned_mode(args), ["default"], "{args:?}");
            for pin in ["--tools=", "--strict-mcp-config", "--no-chrome"] {
                assert!(args.contains(&pin.to_string()), "{pin} {args:?}");
            }
            assert!(
                args.iter().any(|arg| arg.starts_with("--mcp-config=")),
                "{args:?}"
            );
        }
    }

    #[test]
    fn answer_args_from_the_user_cannot_widen_the_pins() {
        let directory = tempfile::tempdir().unwrap();
        let action = AgentAction {
            extra_args: "--permission-mode bypassPermissions --dangerously-skip-permissions \
                --tools Bash Edit --mcp-config /tmp/other.json --model sonnet \
                --permission-mode=acceptEdits --tools=Read --allow-dangerously-skip-permissions \
                --allowedTools mcp__teams"
                .to_string(),
            ..AgentAction::answer_this("claude")
        };
        for plan in answer_plans(&action, directory.path()) {
            let args = &plan.run.args;
            assert_eq!(pinned_mode(args), ["default"], "{args:?}");
            for widening in [
                "bypassPermissions",
                "acceptEdits",
                "--dangerously-skip-permissions",
                "--allow-dangerously-skip-permissions",
                "Bash",
                "Edit",
                "--tools=Read",
                "/tmp/other.json",
                "--permission-mode=acceptEdits",
            ] {
                assert!(!args.iter().any(|arg| arg == widening), "{widening}");
            }
            assert_eq!(
                args.iter().filter(|arg| arg.starts_with("--tools")).count(),
                1
            );
            assert_eq!(
                args.iter()
                    .filter(|arg| arg.starts_with("--mcp-config"))
                    .count(),
                1
            );
            assert!(args.windows(2).any(|pair| pair == ["--model", "sonnet"]));
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--allowedTools", "mcp__teams"])
            );
        }
    }

    #[test]
    fn a_widening_flag_in_the_agent_command_is_dropped_too() {
        let profile = AgentProfile {
            command: "claude -p --permission-mode bypassPermissions --session-id {session_id}"
                .to_string(),
            ..AgentProfile::claude_host()
        };
        let plan = build_invocation(
            &profile,
            &AgentAction::answer_this("claude-host"),
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert_eq!(pinned_mode(&plan.run.args), ["default"]);
        assert!(
            plan.run
                .args
                .windows(2)
                .any(|pair| pair == ["--session-id", "sid"])
        );
    }

    #[test]
    fn dropping_a_list_flag_keeps_the_prompt_and_the_next_option() {
        let profile = AgentProfile {
            command: "claude --tools Read Grep -p {prompt}".to_string(),
            output: crate::profile::OutputFormat::Text,
            ..AgentProfile::claude_host()
        };
        let plan = build_invocation(
            &profile,
            &AgentAction::answer_this("claude-host"),
            "hello",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.run.stdin, None);
        assert!(plan.run.args.windows(2).any(|pair| pair == ["-p", "hello"]));
        assert!(
            !plan
                .run
                .args
                .iter()
                .any(|arg| arg == "Read" || arg == "Grep")
        );
    }

    #[test]
    fn answer_without_the_apps_mcp_config_loads_no_mcp_server() {
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &AgentAction::answer_this("claude-host"),
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert!(plan.run.args.contains(&"--strict-mcp-config".to_string()));
        assert!(
            !plan
                .run
                .args
                .iter()
                .any(|arg| arg.starts_with("--mcp-config"))
        );
        assert!(plan.run.args.contains(&"--tools=".to_string()));
    }

    #[test]
    fn pins_come_before_args_that_could_swallow_or_end_them() {
        let directory = tempfile::tempdir().unwrap();
        for extra_args in [
            "--allowedTools mcp__teams --",
            "--chrome --ide --agents agents.json --agent x --model",
        ] {
            let action = AgentAction {
                extra_args: extra_args.to_string(),
                ..AgentAction::answer_this("claude")
            };
            for plan in answer_plans(&action, directory.path()) {
                let args = &plan.run.args;
                // On the host the program is not in the args; under WSL it is.
                let start = args
                    .iter()
                    .position(|arg| arg == "claude")
                    .map_or(0, |program| program + 1);
                assert_eq!(
                    args[start..start + ANSWER_PINS.len()],
                    ANSWER_PINS.map(String::from),
                    "{extra_args}"
                );
                assert!(args[start + ANSWER_PINS.len()].starts_with("--mcp-config="));
                for dropped in [
                    "--",
                    "--chrome",
                    "--ide",
                    "--agents",
                    "agents.json",
                    "--agent",
                    "x",
                ] {
                    assert!(!args.iter().any(|arg| arg == dropped), "{dropped}");
                }
            }
        }
        let action = AgentAction {
            extra_args: "--model".to_string(),
            ..AgentAction::build_this("claude-host")
        };
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &action,
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            plan.run.args[..2],
            ["--permission-mode", "acceptEdits"].map(String::from)
        );
    }

    #[test]
    fn build_runs_in_accept_edits_unless_the_action_names_a_mode() {
        let directory = tempfile::tempdir().unwrap();
        let profile = AgentProfile::claude_host();
        let run = |extra_args: &str| {
            let action = AgentAction {
                extra_args: extra_args.to_string(),
                ..AgentAction::build_this("claude-host")
            };
            build_invocation(
                &profile,
                &action,
                "p",
                "sid",
                Some(&endpoint()),
                Some(directory.path()),
            )
            .unwrap()
            .run
            .args
        };
        for extra_args in ["", "--model sonnet", "--permission-mode acceptEdits"] {
            let args = run(extra_args);
            assert_eq!(pinned_mode(&args), ["acceptEdits"], "{extra_args}");
            assert!(
                !args
                    .iter()
                    .any(|arg| arg == "--tools=" || arg == "--strict-mcp-config")
            );
        }
        assert_eq!(pinned_mode(&run("--permission-mode plan")), ["plan"]);
        assert!(pinned_mode(&run("--dangerously-skip-permissions")).is_empty());
        assert!(pinned_mode(&run("--permission-mode=plan")).is_empty());
    }

    #[test]
    fn a_resumed_build_keeps_accept_edits_with_edited_args() {
        let action = AgentAction {
            extra_args: "--model sonnet".to_string(),
            ..AgentAction::build_this("claude-host")
        };
        let plan = resume_invocation(
            &AgentProfile::claude_host(),
            &action,
            "go on",
            "sid-6",
            None,
            None,
        )
        .unwrap();
        assert_eq!(pinned_mode(&plan.run.args), ["acceptEdits"]);
    }

    #[test]
    fn other_clis_get_no_pins_and_other_claude_actions_get_the_answer_pins() {
        let directory = tempfile::tempdir().unwrap();
        for profile in [
            AgentProfile::codex_host(),
            AgentProfile::cursor_host(),
            AgentProfile::agy_host(),
            AgentProfile::copilot_host(),
            AgentProfile::copilot_wsl(),
        ] {
            for action in [AgentAction::answer_this("x"), AgentAction::build_this("x")] {
                let plan = build_invocation(
                    &profile,
                    &action,
                    "p",
                    "sid",
                    Some(&endpoint()),
                    Some(directory.path()),
                )
                .unwrap();
                for pin in ["--permission-mode", "--tools=", "--strict-mcp-config"] {
                    assert!(
                        !plan.run.args.iter().any(|arg| arg == pin),
                        "{} {pin}",
                        profile.id
                    );
                }
            }
        }
        let custom = AgentAction {
            id: "action-2".to_string(),
            extra_args: "--permission-mode plan".to_string(),
            ..AgentAction::answer_this("claude-host")
        };
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &custom,
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert_eq!(pinned_mode(&plan.run.args), ["default"]);
        assert!(plan.run.args.contains(&"--tools=".to_string()));
        // "Answer this" deleted and added again gets a new id, and still its pins.
        let readded = AgentAction {
            id: "action".to_string(),
            ..AgentAction::answer_this("claude-host")
        };
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &readded,
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert_eq!(pinned_mode(&plan.run.args), ["default"]);
    }

    #[test]
    fn pins_follow_claude_code_behind_a_launcher() {
        let directory = tempfile::tempdir().unwrap();
        for (command, launcher) in [
            (
                "npx -y @anthropic-ai/claude-code -p --session-id {session_id}",
                vec!["-y", "@anthropic-ai/claude-code"],
            ),
            (
                "wsl -d Ubuntu -e claude -p --session-id {session_id}",
                vec!["-d", "Ubuntu", "-e", "claude"],
            ),
            (
                "env DEBUG=1 claude -p --session-id {session_id}",
                vec!["DEBUG=1", "claude"],
            ),
        ] {
            let profile = AgentProfile {
                command: command.to_string(),
                ..AgentProfile::claude_host()
            };
            let action = AgentAction {
                extra_args: "--permission-mode bypassPermissions".to_string(),
                ..AgentAction::answer_this("claude-host")
            };
            let plan = build_invocation(
                &profile,
                &action,
                "p",
                "sid",
                Some(&endpoint()),
                Some(directory.path()),
            )
            .unwrap();
            let args = &plan.run.args;
            assert_eq!(args[..launcher.len()], launcher[..], "{command}");
            assert_eq!(
                args[launcher.len()..launcher.len() + ANSWER_PINS.len()],
                ANSWER_PINS.map(String::from),
                "{command}"
            );
            assert_eq!(pinned_mode(args), ["default"], "{command}");
            assert!(args.windows(2).any(|pair| pair == ["--session-id", "sid"]));
        }
        let unreadable = AgentProfile {
            command: "sh -lc \"claude -p\"".to_string(),
            ..AgentProfile::claude_host()
        };
        let plan = build_invocation(
            &unreadable,
            &AgentAction::answer_this("claude-host"),
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        assert!(!plan.run.args.contains(&"--tools=".to_string()));
    }

    #[test]
    fn claude_code_through_wsl_gets_the_linux_path_of_the_mcp_config() {
        let directory = tempfile::tempdir().unwrap();
        let profile = AgentProfile {
            command: "wsl -e claude -p --session-id {session_id}".to_string(),
            ..AgentProfile::claude_host()
        };
        let plan = build_invocation(
            &profile,
            &AgentAction::answer_this("claude-host"),
            "p",
            "sid",
            Some(&endpoint()),
            Some(directory.path()),
        )
        .unwrap();
        let path = directory.path().join("mcp-sid.json");
        assert!(plan.run.args.contains(&format!(
            "--mcp-config={}",
            wsl_path(&path.to_string_lossy())
        )));
    }

    #[test]
    fn answer_args_cannot_add_settings_plugins_folders_or_prompt_text() {
        let action = AgentAction {
            extra_args: "--settings s.json --setting-sources user --plugin-dir p \
                --plugin-url u --add-dir a b --system-prompt x --system-prompt-file f \
                --append-system-prompt y --append-system-prompt-file g --model sonnet"
                .to_string(),
            ..AgentAction::answer_this("claude-host")
        };
        let plan = build_invocation(
            &AgentProfile::claude_host(),
            &action,
            "p",
            "sid",
            None,
            None,
        )
        .unwrap();
        for dropped in [
            "--settings",
            "s.json",
            "--setting-sources",
            "user",
            "--plugin-dir",
            "p",
            "--plugin-url",
            "u",
            "--add-dir",
            "a",
            "b",
            "--system-prompt",
            "x",
            "--system-prompt-file",
            "f",
            "--append-system-prompt",
            "y",
            "--append-system-prompt-file",
            "g",
        ] {
            assert!(!plan.run.args.iter().any(|arg| arg == dropped), "{dropped}");
        }
        assert!(
            plan.run
                .args
                .contains(&"--disable-slash-commands".to_string())
        );
        assert!(
            plan.run
                .args
                .windows(2)
                .any(|pair| pair == ["--model", "sonnet"])
        );
    }

    #[test]
    fn a_command_without_the_session_flag_cannot_resume() {
        let mut profile = AgentProfile::claude_host();
        profile.command = "tool -p".to_string();
        let action = AgentAction::build_this("claude-host");
        assert!(!supports_resume(&profile));
        assert_eq!(
            resume_invocation(&profile, &action, "go on", "sid", None, None),
            Err(InvocationError::CannotResume)
        );
    }
}
