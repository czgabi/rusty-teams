use agents::{AgentFix, AgentProblem, product_name};
use app_base::ui_locale::{tr, tr_with};

/// Why the agent cannot run, in one sentence.
pub fn describe(problem: &AgentProblem, agent_name: &str) -> String {
    match problem {
        AgentProblem::NoLinux => tr_with("agents.problem.no_linux", &[("agent", agent_name)]),
        AgentProblem::DistroMissing { distro } => tr_with(
            "agents.problem.distro_missing",
            &[("agent", agent_name), ("distro", distro)],
        ),
        AgentProblem::ProgramMissing { program } => tr_with(
            "agents.problem.program_missing",
            &[("program", &product_name(program))],
        ),
        AgentProblem::PromptNeedsExe { program } => tr_with(
            "agents.problem.prompt_needs_exe",
            &[("program", &product_name(program))],
        ),
    }
}

/// What the user can do about it, in one sentence.
pub fn advice(problem: &AgentProblem, fix: &AgentFix) -> String {
    match (problem, fix) {
        (_, AgentFix::UseWindows { name }) => {
            tr_with("agents.problem.advice_windows", &[("program", name)])
        }
        (AgentProblem::PromptNeedsExe { .. }, _) => tr("agents.problem.advice_winget"),
        (_, AgentFix::Install { name, .. }) => {
            tr_with("agents.problem.advice_install", &[("program", name)])
        }
        (_, AgentFix::EditSettings) => tr("agents.problem.advice_settings"),
    }
}
