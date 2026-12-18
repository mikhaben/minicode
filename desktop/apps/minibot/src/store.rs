use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const STORE_FILE: &str = "minibot.json";

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
struct Stored {
    #[serde(default)]
    theme: ThemeMode,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot read {}: {error}", path.display())]
    Read { path: PathBuf, error: io::Error },
    #[error("{} is not a MiniBot store ({error}); move it aside to start empty", path.display())]
    Corrupt { path: PathBuf, error: String },
}

#[derive(Debug)]
pub struct Store {
    stored: Stored,
}

impl Store {
    pub fn open(data_root: &Path) -> Result<Store, StoreError> {
        let path = data_root.join(STORE_FILE);
        let stored = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
                path: path.clone(),
                error: error.to_string(),
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Stored::default(),
            Err(error) => return Err(StoreError::Read { path, error }),
        };
        Ok(Store { stored })
    }

    pub fn theme(&self) -> ThemeMode {
        self.stored.theme
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_choice_is_read_from_the_store_and_defaults_to_system() {
        let root = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            Store::open(root.path()).expect("open").theme(),
            ThemeMode::System
        );
        std::fs::write(root.path().join(STORE_FILE), br#"{"theme":"light"}"#).expect("plant");
        assert_eq!(
            Store::open(root.path()).expect("open").theme(),
            ThemeMode::Light
        );
    }

    #[test]
    fn a_corrupt_store_is_an_error_naming_its_path_not_an_empty_store() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(root.path().join(STORE_FILE), b"{not json").expect("plant");
        let error = Store::open(root.path()).expect_err("corrupt");
        assert!(error.to_string().contains(STORE_FILE), "{error}");
    }
}
