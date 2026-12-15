use std::path::{Path, PathBuf};

use crate::profile::{AgentProfile, Environment};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliHit {
    pub profile: AgentProfile,
    pub binary: PathBuf,
}

struct Template {
    names: &'static [&'static str],
    build: fn() -> AgentProfile,
    cursor: bool,
}

pub fn scan_clis() -> Vec<CliHit> {
    let templates = [
        Template {
            names: &["claude"],
            build: AgentProfile::claude_host,
            cursor: false,
        },
        Template {
            names: &["copilot"],
            build: AgentProfile::copilot_host,
            cursor: false,
        },
        Template {
            names: &["codex"],
            build: AgentProfile::codex_host,
            cursor: false,
        },
        Template {
            names: &["cursor-agent", "agent"],
            build: AgentProfile::cursor_host,
            cursor: true,
        },
        Template {
            names: &["agy"],
            build: AgentProfile::agy_host,
            cursor: false,
        },
    ];
    templates
        .into_iter()
        .filter_map(|template| {
            let binary = find_binary(template.names, template.cursor)?;
            let program = binary
                .file_name()
                .and_then(|name| name.to_str())
                .map_or(template.names[0], without_extension);
            let mut profile = with_program((template.build)(), program);
            profile.environment = Environment::Host;
            Some(CliHit { profile, binary })
        })
        .collect()
}

/// A bare program name is looked up on `PATH` and in `~/.local/bin`.
/// A desktop session often omits the user bin directory, so `claude` and
/// `cursor-agent` exist for the shell but not for the app.
pub fn resolve_program(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() || program.contains('/') || program.contains('\\') {
        if path.is_file() || !cfg!(windows) {
            return path.is_file().then(|| path.to_path_buf());
        }
        // Windows starts a path that ends in `claude` as `claude.exe`.
        return extensions(program)
            .iter()
            .map(|extension| PathBuf::from(format!("{program}{extension}")))
            .find(|path| is_program(path));
    }
    find_in(&candidate_dirs(), program, |_| true)
}

/// The first match in `directories`. On Windows a real program in any of them comes before a
/// `.cmd` script: a script runs through cmd.exe, which takes no arguments of several lines.
fn find_in(directories: &[PathBuf], name: &str, accept: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    extensions(name).iter().find_map(|extension| {
        directories
            .iter()
            .map(|directory| directory.join(format!("{name}{extension}")))
            .find(|path| is_program(path) && !is_vs_code_shim(path) && accept(path))
    })
}

/// npm puts a Unix shell script named `claude` next to `claude.cmd`. Windows cannot start it, so a
/// name without an extension never matches as it is there.
fn extensions(name: &str) -> &'static [&'static str] {
    if cfg!(windows) && without_extension(name) == name {
        &[".exe", ".cmd"]
    } else if cfg!(windows) {
        &[""]
    } else {
        &["", ".exe", ".cmd"]
    }
}

fn without_extension(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(_, extension)| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        .map_or(name, |(stem, _)| stem)
}

/// `claude` for `claude`, `claude.exe`, `/usr/bin/claude` and the like, in lower case.
pub(crate) fn program_name(program: &str) -> String {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    without_extension(file).to_ascii_lowercase()
}

/// Windows Terminal and other Store programs are links that only Windows itself can follow.
fn is_program(path: &Path) -> bool {
    path.is_file()
        || (cfg!(windows)
            && path
                .symlink_metadata()
                .is_ok_and(|link| !link.is_dir() && !link.is_symlink()))
}

/// VS Code puts a `copilot` on the `PATH` that only offers to install the real one.
fn is_vs_code_shim(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|folder| folder.to_str())
        .is_some_and(|folder| {
            folder.eq_ignore_ascii_case("copilot-shim") || folder.eq_ignore_ascii_case("copilotCli")
        })
}

pub fn already_installed(existing: &[AgentProfile], hit: &AgentProfile) -> bool {
    let program = program_name(hit.command_program());
    existing.iter().any(|agent| {
        agent.is_command()
            && agent.environment == hit.environment
            && program_name(agent.command_program()) == program
    })
}

fn with_program(mut profile: AgentProfile, program: &str) -> AgentProfile {
    let rest = profile.command.split_once(' ').map(|(_, rest)| rest);
    profile.command = match rest {
        Some(rest) => format!("{program} {rest}"),
        None => program.to_owned(),
    };
    profile
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        // A relative entry would let the folder the app was started in decide what runs.
        dirs.extend(std::env::split_paths(&path).filter(|directory| directory.is_absolute()));
    }
    let from = |variable: &str, rest: &[&str]| {
        std::env::var_os(variable).map(|root| {
            rest.iter()
                .fold(PathBuf::from(root), |path, part| path.join(part))
        })
    };
    dirs.extend(
        from("HOME", &[".local", "bin"]).or_else(|| from("USERPROFILE", &[".local", "bin"])),
    );
    if cfg!(windows) {
        // Where the installers put programs. The `PATH` of a running app misses a fresh install.
        dirs.extend(from("USERPROFILE", &[".local", "bin"]));
        dirs.extend(from("LOCALAPPDATA", &["Microsoft", "WinGet", "Links"]));
        dirs.extend(from("APPDATA", &["npm"]));
    }
    dirs
}

fn find_binary(names: &[&str], cursor: bool) -> Option<PathBuf> {
    let directories = candidate_dirs();
    names.iter().find_map(|name| {
        find_in(&directories, name, |path| {
            !cursor || *name != "agent" || looks_like_cursor(path)
        })
    })
}

fn looks_like_cursor(path: &Path) -> bool {
    let linked = std::fs::read_link(path).unwrap_or_else(|_| path.to_path_buf());
    let text = format!("{} {}", path.display(), linked.display());
    text.contains("cursor-agent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wsl_claude_does_not_hide_the_host_binary() {
        let wsl = AgentProfile::claude_wsl();
        let host = AgentProfile::claude_host();
        assert!(!already_installed(&[wsl], &host));
        assert!(already_installed(&[host.clone()], &host));
    }

    #[test]
    fn an_absolute_program_is_used_and_a_missing_name_is_not() {
        let directory = std::env::temp_dir().join(format!("agents-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let binary = directory.join("claude");
        std::fs::write(&binary, b"").unwrap();
        assert_eq!(
            resolve_program(binary.to_str().unwrap()).as_deref(),
            Some(binary.as_path())
        );
        assert!(resolve_program("definitely-not-a-real-program").is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_found_program_counts_as_installed_with_and_without_its_extension() {
        let mut saved = AgentProfile::claude_host();
        saved.command = saved.command.replacen("claude", "claude.exe", 1);
        assert!(already_installed(&[saved], &AgentProfile::claude_host()));
        assert_eq!(program_name(r"C:\bin\Claude.EXE"), "claude");
        assert_eq!(program_name("/usr/bin/python3.11"), "python3.11");
    }

    #[test]
    fn the_vs_code_shim_is_not_copilot() {
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("copilot-shim");
        let real = root.path().join("bin");
        for directory in [&shim, &real] {
            std::fs::create_dir_all(directory).unwrap();
        }
        std::fs::write(shim.join("copilot.exe"), b"").unwrap();
        let directories = [shim, real.clone()];
        assert_eq!(find_in(&directories, "copilot", |_| true), None);
        std::fs::write(real.join("copilot.exe"), b"").unwrap();
        assert_eq!(
            find_in(&directories, "copilot", |_| true),
            Some(real.join("copilot.exe"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_full_path_works_without_its_extension() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("claude.exe");
        std::fs::write(&program, b"").unwrap();
        let written = root.path().join("claude");
        assert_eq!(resolve_program(written.to_str().unwrap()), Some(program));
        let missing = root.path().join("copilot");
        assert_eq!(resolve_program(missing.to_str().unwrap()), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_program_comes_before_a_script_and_a_unix_script_never_matches() {
        let root = tempfile::tempdir().unwrap();
        let npm = root.path().join("npm");
        let links = root.path().join("links");
        for directory in [&npm, &links] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let directories = [npm.clone(), links.clone()];
        std::fs::write(npm.join("claude"), b"#!/bin/sh").unwrap();
        assert_eq!(find_in(&directories, "claude", |_| true), None);
        std::fs::write(npm.join("claude.cmd"), b"").unwrap();
        assert_eq!(
            find_in(&directories, "claude", |_| true),
            Some(npm.join("claude.cmd"))
        );
        std::fs::write(links.join("claude.exe"), b"").unwrap();
        assert_eq!(
            find_in(&directories, "claude", |_| true),
            Some(links.join("claude.exe"))
        );
    }

    #[test]
    fn the_program_token_is_replaced_and_the_rest_stays() {
        let profile = with_program(AgentProfile::cursor_host(), "cursor-agent");
        assert_eq!(
            profile.command,
            "cursor-agent -p --trust --approve-mcps {prompt}"
        );
    }
}
