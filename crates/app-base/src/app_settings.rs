//! Local settings of the whole app, the same in every org of the account (ADR 0035). Each org has
//! its own cache, and an org switch restarts on another one, so these live in a file beside
//! [`crate::orgs::ORGS_FILE`] instead. Demo and `--database` runs never touch the file: [`path`]
//! stays `None` unless the start called [`enable`].
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::{diagnostics, support};

pub const APP_SETTINGS_FILE: &str = "app-settings.json";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// A missing or broken file, or a value of the wrong type, reads as no settings at all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Width of the list column next to the rail (`app_state::chat_list_width`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    /// Our own opt-in: the chat list leaves out meeting chats without recent activity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_quiet_meeting_chats: Option<bool>,
    /// "When switching organizations": `false` is "Start fresh"; unset returns to where the user
    /// left off in that org (`app_state::last_view`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_to_last_view: Option<bool>,
    /// Keys this version does not know (a newer one wrote them), kept on every write.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// Lets [`path`] name the file. Called once by a start on the real account data.
pub fn enable() {
    ENABLED.store(true, Ordering::SeqCst);
}

pub fn path() -> Option<PathBuf> {
    if !ENABLED.load(Ordering::SeqCst) {
        return None;
    }
    support::local_data_dir().map(|root| root.join(APP_SETTINGS_FILE))
}

impl AppSettings {
    pub fn load(path: &Path) -> AppSettings {
        support::load_json(path)
    }

    /// Reads the file again and writes it back with `change`, so writers in different places
    /// keep each other's keys. Writes through a temporary file; a failed write is logged.
    pub fn update(path: &Path, change: impl FnOnce(&mut AppSettings)) {
        let mut settings = AppSettings::load(path);
        change(&mut settings);
        if let Err(error) = support::save_json(path, &settings) {
            diagnostics::record(format!("{APP_SETTINGS_FILE} not saved: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_and_keep_the_other_values() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        assert_eq!(AppSettings::load(&path), AppSettings::default());
        AppSettings::update(&path, |settings| settings.sidebar_width = Some(400.));
        AppSettings::update(&path, |settings| {
            settings.hide_quiet_meeting_chats = Some(true)
        });
        let settings = AppSettings::load(&path);
        assert_eq!(settings.sidebar_width, Some(400.));
        assert_eq!(settings.hide_quiet_meeting_chats, Some(true));
    }

    #[test]
    fn keys_of_another_version_survive_a_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        std::fs::write(&path, r#"{"sidebar_width": 300, "future": {"a": 1}}"#).unwrap();
        AppSettings::update(&path, |settings| settings.sidebar_width = Some(350.));
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["sidebar_width"], 350.);
        assert_eq!(written["future"]["a"], 1);
    }

    #[test]
    fn a_broken_file_reads_as_defaults_and_is_replaced_on_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(AppSettings::load(&path), AppSettings::default());
        std::fs::write(&path, r#"{"sidebar_width": "wide"}"#).unwrap();
        assert_eq!(AppSettings::load(&path), AppSettings::default());
        AppSettings::update(&path, |settings| settings.sidebar_width = Some(300.));
        assert_eq!(AppSettings::load(&path).sidebar_width, Some(300.));
    }

    #[test]
    fn unset_values_are_left_out_of_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        AppSettings::update(&path, |settings| settings.sidebar_width = Some(300.));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("hide_quiet_meeting_chats"));
    }
}
