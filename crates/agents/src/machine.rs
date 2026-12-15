use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::catalog::{program_name, resolve_program};
use crate::profile::{AgentProfile, Environment};
use crate::settings::{AgentSettings, host_preset_of};
use crate::template::{placeholders_in, split_command};

/// Distributions that other programs register for themselves. Nobody installs an agent in them.
const TOOL_DISTROS: [&str; 3] = ["docker-desktop", "rancher-desktop", "podman-machine"];

/// The agents with a known install page and a version for this computer.
const KNOWN: [Known; 2] = [
    Known {
        program: "claude",
        name: "Claude Code",
        install_url: "https://code.claude.com/docs/en/setup",
    },
    Known {
        program: "copilot",
        name: "Copilot CLI",
        install_url: "https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli",
    },
];

struct Known {
    program: &'static str,
    name: &'static str,
    install_url: &'static str,
}

fn known(program: &str) -> Option<&'static Known> {
    let name = program_name(program);
    KNOWN.iter().find(|known| known.program == name)
}

/// The product name of a known agent program, otherwise the program as written.
pub fn product_name(program: &str) -> String {
    known(program).map_or_else(|| program.to_owned(), |known| known.name.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WslState {
    /// Not looked up, or no clear answer. Nothing is changed or blocked because of it.
    #[default]
    Unknown,
    /// Every registered distribution, also the ones that only serve another program.
    Distros(Vec<String>),
}

impl WslState {
    fn has_no_linux(&self) -> bool {
        match self {
            WslState::Unknown => false,
            WslState::Distros(names) => names.iter().all(|name| {
                let name = name.to_ascii_lowercase();
                TOOL_DISTROS.iter().any(|tool| name.starts_with(tool))
            }),
        }
    }

    fn lacks(&self, distro: &str) -> bool {
        match self {
            WslState::Unknown => false,
            WslState::Distros(names) => !names.iter().any(|name| name.eq_ignore_ascii_case(distro)),
        }
    }
}

/// Why an agent cannot run on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentProblem {
    /// Set to run in WSL, which has no Linux distribution (or is not installed).
    NoLinux,
    DistroMissing {
        distro: String,
    },
    ProgramMissing {
        program: String,
    },
    /// Only a `.cmd` script was found. Windows cannot pass a prompt of several lines to one.
    PromptNeedsExe {
        program: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentFix {
    /// The same agent is installed on Windows and can be used instead.
    UseWindows {
        name: String,
    },
    Install {
        name: String,
        url: &'static str,
    },
    /// Only the user knows what the agent should run.
    EditSettings,
}

/// What this computer has to run agents with. An empty one knows nothing and reports no problems.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub wsl: WslState,
    /// Where each program was found, or `None` when it was looked up and is missing.
    pub programs: HashMap<String, Option<PathBuf>>,
}

fn first_token(command: &str) -> String {
    split_command(command)
        .into_iter()
        .next()
        .unwrap_or_default()
}

fn is_script(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    })
}

impl Machine {
    /// Looks at the disk and the registry. It starts no program, so also no WSL distribution, but
    /// a `PATH` on a network drive can be slow: not for the UI thread.
    pub fn detect(agents: &[AgentProfile]) -> Self {
        let mut programs: HashMap<String, Option<PathBuf>> = KNOWN
            .iter()
            .map(|known| (known.program.to_owned(), resolve_program(known.program)))
            .collect();
        for agent in agents {
            let program = first_token(&agent.command);
            // A relative path depends on the working directory of the run.
            let has_folder = program.contains(['/', '\\']);
            if agent.environment != Environment::Host
                || program.is_empty()
                || (has_folder && !Path::new(&program).is_absolute())
            {
                continue;
            }
            programs
                .entry(program)
                .or_insert_with_key(|program| resolve_program(program));
        }
        Machine {
            wsl: wsl_state(),
            programs,
        }
    }

    pub fn problem(&self, agent: &AgentProfile) -> Option<AgentProblem> {
        if !agent.is_command() {
            return None;
        }
        match &agent.environment {
            Environment::Wsl { distro } => {
                let distro = distro.as_deref().unwrap_or_default();
                if !distro.is_empty() && !self.wsl.lacks(distro) {
                    None
                } else if self.wsl.has_no_linux() {
                    // With a version on Windows that cannot take the prompt, WSL is not the point.
                    windows_version(agent)
                        .and_then(|on_windows| self.problem(&on_windows))
                        .filter(|problem| matches!(problem, AgentProblem::PromptNeedsExe { .. }))
                        .or(Some(AgentProblem::NoLinux))
                } else if !distro.is_empty() {
                    Some(AgentProblem::DistroMissing {
                        distro: distro.to_owned(),
                    })
                } else {
                    None
                }
            }
            Environment::Host => {
                let program = first_token(&agent.command);
                match self.programs.get(&program)? {
                    None => Some(AgentProblem::ProgramMissing { program }),
                    Some(path)
                        if is_script(path)
                            // Another script may get a prompt of one line, which works.
                            && known(&program).is_some()
                            && placeholders_in(&agent.command)
                                .iter()
                                .any(|name| name == "prompt") =>
                    {
                        Some(AgentProblem::PromptNeedsExe { program })
                    }
                    Some(_) => None,
                }
            }
        }
    }

    /// The same agent on Windows, when the one in WSL has a version there that can run.
    pub fn on_windows(&self, agent: &AgentProfile) -> Option<AgentProfile> {
        let candidate = windows_version(agent)?;
        let program = first_token(&candidate.command);
        let found = matches!(self.programs.get(&program), Some(Some(_)));
        (found && self.problem(&candidate).is_none()).then_some(candidate)
    }

    pub fn fix(&self, agent: &AgentProfile) -> AgentFix {
        let Some(known) = known(&first_token(&agent.command)) else {
            return AgentFix::EditSettings;
        };
        if self.on_windows(agent).is_some() {
            AgentFix::UseWindows {
                name: known.name.to_owned(),
            }
        } else if matches!(
            self.problem(agent),
            Some(AgentProblem::DistroMissing { .. })
        ) {
            // Another distribution may have the agent.
            AgentFix::EditSettings
        } else {
            AgentFix::Install {
                name: known.name.to_owned(),
                url: known.install_url,
            }
        }
    }

    /// Moves the WSL presets the user never edited to Windows when WSL cannot run them and Windows
    /// can. The ids stay, so actions and stored runs still find their agent. An agent whose actions
    /// got other rights or a Linux folder waits for a click: the user chose those for WSL.
    /// True when one moved.
    pub fn move_presets_to_windows(&self, settings: &mut AgentSettings) -> bool {
        let moves: Vec<AgentProfile> = settings
            .agents
            .iter()
            .filter(|agent| {
                agent.is_untouched_wsl_preset()
                    && self.problem(agent) == Some(AgentProblem::NoLinux)
                    && settings.actions_fit_windows(&agent.id)
            })
            .filter_map(|agent| self.on_windows(agent))
            .collect();
        let moved = !moves.is_empty();
        for on_windows in moves {
            settings.move_to_windows(on_windows);
        }
        moved
    }
}

/// The agent as it would run on Windows, whether or not its program is there.
fn windows_version(agent: &AgentProfile) -> Option<AgentProfile> {
    if !agent.is_command() || agent.environment == Environment::Host {
        return None;
    }
    let on_windows = if agent.is_untouched_wsl_preset() {
        host_preset_of(agent.clone())
    } else {
        edited_on_windows(agent)?
    };
    Some(pinned(on_windows))
}

fn pinned(agent: AgentProfile) -> AgentProfile {
    AgentProfile {
        command: ask_before_tools(&agent.command),
        // The opened session contains the same text from other people.
        open_session_command: agent.open_session_command.replace(
            " claude --resume ",
            " claude --permission-mode default --resume ",
        ),
        ..agent
    }
}

impl AgentProfile {
    /// The user chose where the agent runs. Out of WSL it must not take over a looser mode from
    /// the user's Windows settings, as with [`Machine::on_windows`].
    pub fn set_environment(&mut self, environment: Environment) {
        let leaves_wsl = cfg!(windows)
            && self.environment != Environment::Host
            && environment == Environment::Host;
        self.environment = environment;
        if leaves_wsl {
            *self = pinned(self.clone());
        }
    }
}

fn edited_on_windows(agent: &AgentProfile) -> Option<AgentProfile> {
    let program = first_token(&agent.command);
    let known = known(&program)?;
    // A quoted program is not found at the start; the user has to change that command.
    let rest = agent.command.trim_start().strip_prefix(&program)?;
    let preset = host_preset_of(if known.program == "copilot" {
        AgentProfile::copilot_wsl()
    } else {
        AgentProfile::claude_wsl()
    });
    let wsl_name = [AgentProfile::claude_wsl(), AgentProfile::copilot_wsl()]
        .iter()
        .any(|wsl| wsl.name == agent.name);
    let opens_in_wsl = agent
        .open_session_command
        .to_ascii_lowercase()
        .contains("wsl");
    Some(AgentProfile {
        name: if wsl_name {
            preset.name
        } else {
            agent.name.clone()
        },
        environment: Environment::Host,
        command: format!("{}{rest}", known.program),
        open_session_command: if opens_in_wsl {
            preset.open_session_command
        } else {
            agent.open_session_command.clone()
        },
        ..agent.clone()
    })
}

/// Pins Claude Code's own default permission mode. Without it the run would take over a looser
/// mode from the user's Windows settings, such as `bypassPermissions`, and the prompt contains
/// text from other people. A mode in the action's extra args comes later, so it still wins.
fn ask_before_tools(command: &str) -> String {
    let chosen = split_command(command).iter().any(|token| {
        token.starts_with("--permission-mode") || token == "--dangerously-skip-permissions"
    });
    match command.strip_prefix("claude ") {
        Some(rest) if !chosen => format!("claude --permission-mode default {rest}"),
        _ => command.to_owned(),
    }
}

/// Read from the registry, where WSL keeps its distributions. `wsl.exe --list` would also work,
/// but it can hang, and where WSL is missing it offers to install it.
#[cfg(windows)]
fn wsl_state() -> WslState {
    const DISTROS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    const NOT_FOUND: u32 = 0x8007_0002;

    if resolve_program("wsl.exe").is_none() {
        return WslState::Distros(Vec::new());
    }
    let key = match windows_registry::CURRENT_USER.open(DISTROS) {
        Ok(key) => key,
        Err(error) if error.code().0 as u32 == NOT_FOUND => {
            return WslState::Distros(Vec::new());
        }
        Err(_) => return WslState::Unknown,
    };
    let Ok(ids) = key.keys() else {
        return WslState::Unknown;
    };
    let mut names = Vec::new();
    for id in ids {
        match key
            .open(&id)
            .and_then(|distro| distro.get_string("DistributionName"))
        {
            Ok(name) => names.push(name),
            // A key without a name, or one that vanished while we read.
            Err(error) if error.code().0 as u32 == NOT_FOUND => {}
            Err(_) => return WslState::Unknown,
        }
    }
    WslState::Distros(names)
}

#[cfg(not(windows))]
fn wsl_state() -> WslState {
    WslState::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = r"C:\Users\me\.local\bin\claude.exe";
    const COPILOT: &str = r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\copilot.exe";

    fn machine(distros: &[&str], programs: &[(&str, Option<&str>)]) -> Machine {
        Machine {
            wsl: WslState::Distros(distros.iter().map(|name| (*name).to_owned()).collect()),
            programs: programs
                .iter()
                .map(|(program, path)| ((*program).to_owned(), path.map(PathBuf::from)))
                .collect(),
        }
    }

    fn wsl_settings() -> AgentSettings {
        AgentSettings {
            agents: vec![AgentProfile::claude_wsl(), AgentProfile::copilot_wsl()],
            ..AgentSettings::default()
        }
    }

    #[test]
    fn untouched_presets_move_to_windows_when_wsl_has_no_linux() {
        for distros in [&[][..], &["docker-desktop", "docker-desktop-data"][..]] {
            let machine = machine(distros, &[("claude", Some(CLAUDE)), ("copilot", None)]);
            let mut settings = wsl_settings();
            assert!(machine.move_presets_to_windows(&mut settings));
            let claude = &settings.agents[0];
            assert_eq!(claude.id, "claude");
            assert_eq!(claude.name, "Claude Code");
            assert_eq!(claude.environment, Environment::Host);
            assert_eq!(
                claude.command,
                "claude --permission-mode default -p --output-format stream-json --verbose --session-id {session_id}"
            );
            assert_eq!(machine.problem(claude), None);
            // Copilot is not on Windows, so it stays as it was and says why it cannot run.
            assert_eq!(settings.agents[1], AgentProfile::copilot_wsl());
            assert_eq!(
                machine.problem(&settings.agents[1]),
                Some(AgentProblem::NoLinux)
            );
            assert!(!machine.move_presets_to_windows(&mut settings));
            let loaded = AgentSettings::from_json(&settings.to_json()).unwrap();
            assert_eq!(loaded.agents[0].environment, Environment::Host);
        }
    }

    #[test]
    fn a_working_or_unknown_wsl_is_never_left() {
        let found = [("claude", Some(CLAUDE)), ("copilot", Some(COPILOT))];
        let unknown = Machine {
            wsl: WslState::Unknown,
            ..machine(&[], &found)
        };
        for machine in [
            machine(&["Ubuntu"], &found),
            machine(&["docker-desktop", "Debian"], &found),
            unknown,
        ] {
            let mut settings = wsl_settings();
            assert!(!machine.move_presets_to_windows(&mut settings));
            assert_eq!(settings, wsl_settings());
            assert_eq!(machine.problem(&settings.agents[0]), None);
        }
    }

    #[test]
    fn an_edited_agent_moves_only_when_asked() {
        let machine = machine(&[], &[("claude", Some(CLAUDE)), ("copilot", Some(COPILOT))]);
        let mut edited = AgentProfile::claude_wsl();
        edited.command = "/home/me/.local/bin/claude -p --model opus".to_owned();
        edited.name = "My agent".to_owned();
        let mut settings = AgentSettings {
            agents: vec![edited.clone()],
            ..AgentSettings::default()
        };
        assert!(!machine.move_presets_to_windows(&mut settings));
        assert_eq!(settings.agents, [edited.clone()]);
        assert_eq!(
            machine.fix(&edited),
            AgentFix::UseWindows {
                name: "Claude Code".to_owned()
            }
        );
        let moved = machine.on_windows(&edited).unwrap();
        assert_eq!(moved.id, edited.id);
        assert_eq!(moved.name, "My agent");
        assert_eq!(
            moved.command,
            "claude --permission-mode default -p --model opus"
        );
        assert_eq!(
            moved.open_session_command,
            AgentProfile::claude_host()
                .open_session_command
                .replace("claude --", "claude --permission-mode default --")
        );
    }

    #[test]
    fn an_agent_with_changed_rights_or_a_linux_folder_waits_for_a_click() {
        let machine = machine(&[], &[("claude", Some(CLAUDE))]);
        let mut free = wsl_settings();
        free.actions[0].extra_args = "--permission-mode bypassPermissions".to_owned();
        assert!(free.acts_without_asking("claude"));
        let mut linux = wsl_settings();
        linux.actions[1].working_dir = "/home/me/repo".to_owned();
        assert!(!linux.acts_without_asking("claude"));
        let mut below_home = wsl_settings();
        below_home.actions[1].working_dir = "~/repo".to_owned();
        let mut home = wsl_settings();
        home.actions[1].working_dir = "~".to_owned();
        assert!(home.acts_without_asking("claude"));
        let mut auto = wsl_settings();
        auto.actions[0].extra_args = "--permission-mode auto".to_owned();
        assert!(auto.acts_without_asking("claude"));
        for mut settings in [free, linux, below_home, home, auto] {
            let before = settings.clone();
            assert!(!machine.move_presets_to_windows(&mut settings));
            assert_eq!(settings, before);
            assert!(machine.on_windows(&settings.agents[0]).is_some());
        }
    }

    #[test]
    fn folders_on_a_windows_drive_move_along() {
        let machine = machine(&[], &[("claude", Some(CLAUDE))]);
        let mut settings = wsl_settings();
        settings.actions[1].working_dir = "/mnt/c/Work/app".to_owned();
        for folder in ["/home/me/x", "/mnt/d/y", "~/z"] {
            settings.remember_working_dir("claude", folder);
        }
        assert!(machine.move_presets_to_windows(&mut settings));
        assert_eq!(settings.actions[1].working_dir, r"C:\Work\app");
        assert_eq!(settings.recent_working_dirs_of("claude"), ["~/z", r"D:\y"]);
    }

    #[test]
    fn a_permission_mode_the_user_chose_is_kept() {
        for command in [
            "claude -p --permission-mode plan",
            "claude -p --dangerously-skip-permissions",
            "copilot -p {prompt}",
        ] {
            assert_eq!(ask_before_tools(command), command);
        }
        assert_eq!(
            ask_before_tools("claude -p --permission-prompt-tool ask"),
            "claude --permission-mode default -p --permission-prompt-tool ask"
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_agent_switched_to_windows_in_the_settings_asks_before_tools() {
        let mut agent = AgentProfile::claude_wsl();
        agent.set_environment(Environment::Host);
        assert!(
            agent
                .command
                .starts_with("claude --permission-mode default -p")
        );
        let pinned = agent.clone();
        agent.set_environment(Environment::Host);
        assert_eq!(agent, pinned);
    }

    #[test]
    fn missing_programs_and_distros_are_named() {
        let machine = machine(&["Ubuntu"], &[("claude", None), ("mytool", None)]);
        let mut named = AgentProfile::claude_wsl();
        named.environment = Environment::Wsl {
            distro: Some("ubuntu".to_owned()),
        };
        assert_eq!(machine.problem(&named), None);
        named.environment = Environment::Wsl {
            distro: Some("Debian".to_owned()),
        };
        assert_eq!(
            machine.problem(&named),
            Some(AgentProblem::DistroMissing {
                distro: "Debian".to_owned()
            })
        );
        assert_eq!(machine.fix(&named), AgentFix::EditSettings);
        let podman = Machine {
            wsl: WslState::Distros(vec!["podman-machine-default".to_owned()]),
            ..machine.clone()
        };
        named.environment = Environment::Wsl {
            distro: Some("podman-machine-default".to_owned()),
        };
        assert_eq!(podman.problem(&named), None, "the user chose it by name");
        let claude = AgentProfile::claude_host();
        assert_eq!(
            machine.problem(&claude),
            Some(AgentProblem::ProgramMissing {
                program: "claude".to_owned()
            })
        );
        assert!(matches!(machine.fix(&claude), AgentFix::Install { .. }));
        let mut own = AgentProfile::claude_host();
        own.command = "mytool --go".to_owned();
        assert!(machine.problem(&own).is_some());
        assert_eq!(machine.fix(&own), AgentFix::EditSettings);
        own.command = "never-looked-up".to_owned();
        assert_eq!(machine.problem(&own), None);
        assert_eq!(machine.problem(&AgentProfile::ollama()), None);
        assert_eq!(Machine::default().problem(&claude), None);
    }

    #[test]
    fn a_script_cannot_take_the_prompt_as_an_argument() {
        let script = r"C:\Users\me\AppData\Roaming\npm\copilot.cmd";
        let machine = machine(
            &[],
            &[
                ("copilot", Some(script)),
                ("claude", Some("C:/npm/claude.cmd")),
            ],
        );
        assert_eq!(
            machine.problem(&AgentProfile::copilot_host()),
            Some(AgentProblem::PromptNeedsExe {
                program: "copilot".to_owned()
            })
        );
        assert_eq!(machine.on_windows(&AgentProfile::copilot_wsl()), None);
        // Installing it from npm again would not help, so the script is the reason, not WSL.
        assert_eq!(
            machine.problem(&AgentProfile::copilot_wsl()),
            machine.problem(&AgentProfile::copilot_host())
        );
        // Claude Code reads the prompt from stdin.
        assert_eq!(machine.problem(&AgentProfile::claude_host()), None);
    }
}
