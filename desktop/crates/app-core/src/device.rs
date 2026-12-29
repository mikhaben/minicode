use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use minicode_app_client::rules::models::{recent_model_choices, with_recent_choice};
use minicode_app_client::rules::navigator::{NavigatorBucket, STATUS_SECTIONS};
use minicode_connection::minicode_protocol::settings::{FavoriteModel, FollowUpBehavior};

pub const FILE: &str = "device-settings.json";
pub const APPEARANCE_STORAGE_KEY: &str = "minicode.appearance";
pub const PREFERENCES_DIR: &str = "preferences";
pub const FOLLOW_UP: &str = "minicode.followUp.v1";
pub const UNDO_SEND: &str = "minicode.undoSend.v1";
pub const RECENT_MODELS: &str = "monocode.recentModels";
pub const NAVIGATOR_BUCKET: &str = "minicode.navigatorBucket";
pub const NAVIGATOR_MACHINE: &str = "minicode.navigatorMachine";
const ALL_BUCKETS: &str = "all";
const REACT_LAYOUT: &str = r#"{"sessionsIn":"explorer"}"#;

pub fn seed_parity_settings(
    data_root: &Path,
    storage: &BTreeMap<String, String>,
) -> Result<(), String> {
    let appearance = APPEARANCE_STORAGE_KEY;
    let mut preferences = DeviceSettings::load(&data_root.join(PREFERENCES_DIR));
    preferences.set(
        appearance,
        storage.get(appearance).map_or(REACT_LAYOUT, String::as_str),
    )?;
    let mut settings = DeviceSettings::load(data_root);
    for (key, value) in storage.iter().filter(|(key, _)| *key != appearance) {
        settings.set(key, value)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteFailure {
    pub reason: String,
    pub storage_full: bool,
}

impl WriteFailure {
    pub fn other(reason: impl Into<String>) -> WriteFailure {
        WriteFailure {
            reason: reason.into(),
            storage_full: false,
        }
    }

    fn of(error: &std::io::Error, reason: String) -> WriteFailure {
        WriteFailure {
            reason,
            storage_full: matches!(
                error.kind(),
                ErrorKind::StorageFull | ErrorKind::QuotaExceeded
            ),
        }
    }
}

impl From<std::io::Error> for WriteFailure {
    fn from(error: std::io::Error) -> WriteFailure {
        WriteFailure::of(&error, error.to_string())
    }
}

impl std::fmt::Display for WriteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl From<WriteFailure> for String {
    fn from(failure: WriteFailure) -> String {
        failure.reason
    }
}

pub struct DeviceSettings {
    path: PathBuf,
    values: BTreeMap<String, String>,
    problem: Option<String>,
}

impl DeviceSettings {
    pub fn load(data_root: &Path) -> DeviceSettings {
        let path = data_root.join(FILE);
        let read = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<BTreeMap<String, String>>(&text).map_err(|error| {
                format!(
                    "{} is not a JSON object of strings: {error}",
                    path.display()
                )
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(format!("cannot read {}: {error}", path.display())),
        };
        let (values, problem) = match read {
            Ok(values) => (values, None),
            Err(problem) => (
                BTreeMap::new(),
                Some(format!(
                    "Device settings start from their defaults: {problem}"
                )),
            ),
        };
        DeviceSettings {
            path,
            values,
            problem,
        }
    }

    pub fn data_root(&self) -> &Path {
        self.path
            .parent()
            .expect("device settings live in their data root")
    }

    pub fn take_problem(&mut self) -> Option<String> {
        self.problem.take()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), WriteFailure> {
        #[cfg(any(test, feature = "testing"))]
        let started = std::time::Instant::now();
        let saved = self.save(key, value);
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::add(
            "device settings set us",
            started.elapsed().as_micros() as u32,
        );
        saved
    }

    fn save(&mut self, key: &str, value: &str) -> Result<(), WriteFailure> {
        let mut values = self.stored().unwrap_or_else(|| self.values.clone());
        if values.get(key).map(String::as_str) == Some(value) {
            self.values = values;
            return Ok(());
        }
        values.insert(key.to_owned(), value.to_owned());
        let text = serde_json::to_string_pretty(&values).map_err(|error| {
            WriteFailure::other(format!("cannot write device settings: {error}"))
        })?;
        let staged = self.path.with_extension("json.tmp");
        let written = self
            .path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&staged, text))
            .and_then(|()| fs::rename(&staged, &self.path));
        written.map_err(|error| {
            WriteFailure::of(
                &error,
                format!(
                    "Saving device settings to {} failed: {error}",
                    self.path.display()
                ),
            )
        })?;
        self.values = values;
        Ok(())
    }

    pub fn update(
        &mut self,
        key: &str,
        change: impl FnOnce(Option<&str>) -> String,
    ) -> Result<(), WriteFailure> {
        let current = self.stored().unwrap_or_else(|| self.values.clone());
        let value = change(current.get(key).map(String::as_str));
        self.set(key, &value)
    }

    fn stored(&self) -> Option<BTreeMap<String, String>> {
        let text = fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn follow_up(&self) -> FollowUpBehavior {
        match self.get(FOLLOW_UP) {
            Some("queue") => FollowUpBehavior::Queue,
            _ => FollowUpBehavior::Steer,
        }
    }

    pub fn undo_send(&self) -> bool {
        !matches!(self.get(UNDO_SEND), Some("0" | "false"))
    }

    pub fn recent_models(&self) -> Vec<FavoriteModel> {
        recent_model_choices(self.get(RECENT_MODELS))
    }

    pub fn remember_model(
        &mut self,
        picked: FavoriteModel,
    ) -> Result<Vec<FavoriteModel>, WriteFailure> {
        let recents = with_recent_choice(&self.recent_models(), picked);
        let raw = serde_json::to_string(&recents)
            .map_err(|error| WriteFailure::other(error.to_string()))?;
        self.set(RECENT_MODELS, &raw)?;
        Ok(recents)
    }

    pub fn bucket(&self) -> NavigatorBucket {
        let stored = self.get(NAVIGATOR_BUCKET);
        STATUS_SECTIONS
            .iter()
            .find(|status| Some(status.as_str()) == stored)
            .map_or(NavigatorBucket::All, |status| {
                NavigatorBucket::Status(*status)
            })
    }

    pub fn set_bucket(&mut self, bucket: NavigatorBucket) -> Result<(), WriteFailure> {
        let raw = match bucket {
            NavigatorBucket::All => ALL_BUCKETS,
            NavigatorBucket::Status(status) => status.as_str(),
        };
        self.set(NAVIGATOR_BUCKET, raw)
    }

    pub fn machine(&self) -> &str {
        self.get(NAVIGATOR_MACHINE).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use minicode_app_client::rules::navigator::StatusBucket;

    use super::*;

    #[test]
    fn undo_send_reads_reacts_stored_flags() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let mut settings = DeviceSettings::load(root.path());
        for (stored, on) in [("0", false), ("false", false), ("1", true), ("true", true)] {
            settings.set(UNDO_SEND, stored).expect("saved");
            assert_eq!(settings.undo_send(), on, "{stored}");
        }
    }

    #[test]
    fn two_windows_writing_different_keys_keep_each_others_values() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let mut first = DeviceSettings::load(root.path());
        let mut second = DeviceSettings::load(root.path());
        first.set(FOLLOW_UP, "queue").expect("first window saved");
        second.set(UNDO_SEND, "0").expect("second window saved");
        first.set(UNDO_SEND, "1").expect("first window saved again");
        second
            .set(UNDO_SEND, "0")
            .expect("second window saved again");
        let reread = DeviceSettings::load(root.path());
        assert_eq!(reread.follow_up(), FollowUpBehavior::Queue);
        assert!(!reread.undo_send());
    }

    #[test]
    fn a_missing_file_reads_as_reacts_defaults() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let mut settings = DeviceSettings::load(root.path());
        assert_eq!(settings.take_problem(), None);
        assert_eq!(settings.follow_up(), FollowUpBehavior::Steer);
        assert!(settings.undo_send());
        assert_eq!(settings.bucket(), NavigatorBucket::All);
        assert_eq!(settings.machine(), "");
    }

    #[test]
    fn choices_saved_under_the_data_root_read_back_on_the_next_start() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let nested = root.path().join("not-yet-made");
        let mut settings = DeviceSettings::load(&nested);
        settings.set(FOLLOW_UP, "queue").expect("saved");
        settings
            .set_bucket(NavigatorBucket::Status(StatusBucket::Working))
            .expect("saved");
        settings
            .set(NAVIGATOR_MACHINE, "mock-remote")
            .expect("saved");
        let mut again = DeviceSettings::load(&nested);
        assert_eq!(again.take_problem(), None);
        assert_eq!(again.follow_up(), FollowUpBehavior::Queue);
        assert_eq!(
            again.bucket(),
            NavigatorBucket::Status(StatusBucket::Working)
        );
        assert_eq!(again.machine(), "mock-remote");
        assert!(!nested.join("device-settings.json.tmp").exists());
    }

    #[test]
    fn an_unreadable_file_says_so_and_unknown_values_read_as_reacts_defaults() {
        let root = tempfile::tempdir().expect("a temporary data root");
        fs::write(root.path().join(FILE), "[1, 2]").expect("written");
        let mut settings = DeviceSettings::load(root.path());
        let problem = settings
            .take_problem()
            .expect("the broken file is reported");
        assert!(
            problem.contains("is not a JSON object of strings"),
            "{problem}"
        );
        assert_eq!(settings.follow_up(), FollowUpBehavior::Steer);

        fs::write(
            root.path().join(FILE),
            r#"{"minicode.followUp.v1": "sideways", "minicode.navigatorBucket": "later"}"#,
        )
        .expect("written");
        let mut settings = DeviceSettings::load(root.path());
        assert_eq!(settings.take_problem(), None);
        assert_eq!(settings.follow_up(), FollowUpBehavior::Steer);
        assert_eq!(settings.bucket(), NavigatorBucket::All);
    }

    #[test]
    fn a_rejected_overwrite_keeps_the_saved_value_and_a_repaired_retry_writes() {
        let root = tempfile::tempdir().expect("isolated preference writes");
        let mut settings = DeviceSettings::load(root.path());
        settings
            .set(FOLLOW_UP, "steer")
            .expect("initial choice saved");
        let path = root.path().join(FILE);
        fs::remove_file(&path).expect("remove only the synthetic saved file");
        fs::create_dir(&path).expect("block the synthetic rename destination");
        assert!(settings.set(FOLLOW_UP, "queue").is_err());
        assert_eq!(settings.get(FOLLOW_UP), Some("steer"));
        fs::remove_dir(&path).expect("unblock the empty synthetic destination");
        settings
            .set(FOLLOW_UP, "queue")
            .expect("retry really writes");
        assert_eq!(
            DeviceSettings::load(root.path()).get(FOLLOW_UP),
            Some("queue")
        );
    }
}
