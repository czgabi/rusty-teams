//! Start flags that act once at start. A restart (update, org switch, sign-in browser change)
//! keeps the other flags of the process but must not repeat these.
use std::ffi::OsString;

use crate::orgs::{HANDOVER_FLAG, OPEN_CONVERSATION_FLAG, REFUSED_ORG_FLAG, WINDOW_PLACEMENT_FLAG};

pub const JOIN_FLAG: &str = "--join";
pub const HANG_UP_FLAG: &str = "--hang-up";
pub const ADMIT_ALL_FLAG: &str = "--admit-all";
pub const UNMUTE_FLAG: &str = "--unmute";
pub const CALL_FLAG: &str = "--call";

const ONE_SHOT_WITH_VALUE: [&str; 10] = [
    "--query",
    "--type",
    "--open",
    "--open-channel",
    OPEN_CONVERSATION_FLAG,
    REFUSED_ORG_FLAG,
    WINDOW_PLACEMENT_FLAG,
    HANDOVER_FLAG,
    JOIN_FLAG,
    CALL_FLAG,
];
/// `--channels-tab` too: kept, it would win over the last view on every restart (`last_view`).
const ONE_SHOT: [&str; 6] = [
    "--switcher",
    "--reply-last",
    "--channels-tab",
    HANG_UP_FLAG,
    ADMIT_ALL_FLAG,
    UNMUTE_FLAG,
];

/// `current` without its one-shot flags, plus the flags and values in `added` for the next start.
pub fn restart_arguments(
    current: impl IntoIterator<Item = OsString>,
    added: &[(&str, &str)],
) -> Vec<OsString> {
    let mut arguments = Vec::new();
    let mut current = current.into_iter();
    while let Some(argument) = current.next() {
        if ONE_SHOT_WITH_VALUE.iter().any(|flag| argument == *flag) {
            current.next();
            continue;
        }
        if ONE_SHOT.iter().any(|flag| argument == *flag) {
            continue;
        }
        arguments.push(argument);
    }
    for (flag, value) in added {
        arguments.push(flag.into());
        arguments.push(value.into());
    }
    arguments
}

/// This process's own arguments for the process that replaces it.
pub fn current_restart_arguments(added: &[(&str, &str)]) -> Vec<OsString> {
    restart_arguments(std::env::args_os().skip(1), added)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_restart_keeps_the_flags_and_replaces_the_open_target() {
        let current = arguments(&[
            "--endpoint",
            "x",
            OPEN_CONVERSATION_FLAG,
            "19:old",
            WINDOW_PLACEMENT_FLAG,
            "windowed 1 2 640 480",
            HANDOVER_FLAG,
            "4242",
        ]);
        assert_eq!(
            restart_arguments(
                current,
                &[
                    (WINDOW_PLACEMENT_FLAG, "maximized 0 0 1300 850"),
                    (OPEN_CONVERSATION_FLAG, "19:new"),
                ]
            ),
            arguments(&[
                "--endpoint",
                "x",
                WINDOW_PLACEMENT_FLAG,
                "maximized 0 0 1300 850",
                OPEN_CONVERSATION_FLAG,
                "19:new",
            ])
        );
    }

    #[test]
    fn a_restart_drops_every_one_shot_flag() {
        let current = arguments(&[
            "--demo",
            REFUSED_ORG_FLAG,
            "bbbb-02",
            JOIN_FLAG,
            "https://teams.microsoft.com/l/meetup-join/x",
            "--switcher",
            "--query",
            "standup",
            "--channels-tab",
            HANG_UP_FLAG,
            "--database",
            "cache.sqlite3",
            "--autostart",
        ]);
        assert_eq!(
            restart_arguments(current, &[]),
            arguments(&["--demo", "--database", "cache.sqlite3", "--autostart"])
        );
    }
}
