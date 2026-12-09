//! Local settings of the whole app, the same in every org of the account. Each org has its own
//! cache, and an org switch restarts on another one, so these live in a file beside
//! [`crate::orgs::ORGS_FILE`] instead.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const APP_SETTINGS_FILE: &str = "app-settings.json";

pub fn path() -> Option<PathBuf> {
    crate::support::local_data_dir().map(|root| root.join(APP_SETTINGS_FILE))
}

/// A missing or unreadable file has no settings.
pub fn read(path: &Path, key: &str) -> Option<String> {
    load(path).remove(key)
}

/// Writes through a temporary file, so quitting mid-write never leaves a broken file.
pub fn write(path: &Path, key: &str, value: &str) -> std::io::Result<()> {
    let mut settings = load(path);
    settings.insert(key.to_owned(), value.to_owned());
    let bytes = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
    let directory = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&bytes)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn load(path: &Path) -> BTreeMap<String, String> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_and_keep_the_other_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        assert_eq!(read(&path, "a"), None);
        write(&path, "a", "1").unwrap();
        write(&path, "b", "2").unwrap();
        write(&path, "a", "3").unwrap();
        assert_eq!(read(&path, "a").as_deref(), Some("3"));
        assert_eq!(read(&path, "b").as_deref(), Some("2"));
    }

    #[test]
    fn a_broken_file_reads_as_empty_and_is_replaced_on_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(APP_SETTINGS_FILE);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(read(&path, "a"), None);
        write(&path, "a", "1").unwrap();
        assert_eq!(read(&path, "a").as_deref(), Some("1"));
    }
}
