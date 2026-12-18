use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::files::{ReadError, read_external};
use crate::api::accounts::{LiveGuard, SlotError};
use crate::api::json_text::JsonObjectText;
use minicode_kernel::LimitExceeded;
use minicode_platform::fs::{NewFileMode, ensure_private_dir, stage_user_file, write_atomic};

const MERGE_ATTEMPTS: u64 = 3;

const MERGE_RETRY: Duration = Duration::from_millis(50);

pub async fn read_text(guard: &LiveGuard, path: &Path) -> Result<Option<String>, SlotError> {
    guard.check(path)?;
    let owned = path.to_owned();
    let result = tokio::task::spawn_blocking(move || read_external(&owned))
        .await
        .map_err(finish_error)?;
    match result {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| SlotError::Unreadable {
                path: path.to_owned(),
            }),
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(ReadError::Io(error)) => Err(SlotError::io("read", path, error)),
        Err(ReadError::LimitExceeded(limit)) => Err(SlotError::ReadLimit {
            path: path.to_owned(),
            limit,
        }),
    }
}

pub async fn read_object(
    guard: &LiveGuard,
    path: &Path,
) -> Result<Option<JsonObjectText>, SlotError> {
    read_text(guard, path)
        .await?
        .map(|raw| {
            JsonObjectText::parse(raw).map_err(|_| SlotError::Unreadable {
                path: path.to_owned(),
            })
        })
        .transpose()
}

pub async fn write_private(guard: &LiveGuard, path: &Path, text: String) -> Result<(), SlotError> {
    guard.check(path)?;
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || write_private_blocking(&path, &text))
        .await
        .map_err(finish_error)?
}

pub fn write_private_blocking(path: &Path, text: &str) -> Result<(), SlotError> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent).map_err(|error| SlotError::io("create", parent, error))?;
    }
    write_atomic(path, text.as_bytes()).map_err(|error| SlotError::io("write", path, error))
}

pub async fn merge_object<F>(
    guard: &LiveGuard,
    path: &Path,
    new: NewFileMode,
    edit: F,
) -> Result<(), SlotError>
where
    F: FnMut(Option<JsonObjectText>) -> Result<Option<String>, SlotError> + Send + 'static,
{
    guard.check(path)?;
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || merge_object_blocking(&path, new, edit))
        .await
        .map_err(finish_error)?
}

fn merge_object_blocking<F>(path: &Path, new: NewFileMode, mut edit: F) -> Result<(), SlotError>
where
    F: FnMut(Option<JsonObjectText>) -> Result<Option<String>, SlotError>,
{
    let read = || match read_external(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(ReadError::Io(error)) => Err(SlotError::io("read", path, error)),
        Err(ReadError::LimitExceeded(limit)) => Err(SlotError::ReadLimit {
            path: path.to_owned(),
            limit,
        }),
    };
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent).map_err(|error| SlotError::io("create", parent, error))?;
    }
    for round in 0..MERGE_ATTEMPTS {
        if round > 0 {
            std::thread::sleep(MERGE_RETRY);
        }
        let before = read()?;
        let current = before
            .as_ref()
            .map(|bytes| {
                std::str::from_utf8(bytes)
                    .ok()
                    .and_then(|text| JsonObjectText::parse(text.to_owned()).ok())
                    .ok_or_else(|| SlotError::Unreadable {
                        path: path.to_owned(),
                    })
            })
            .transpose()?;
        let Some(text) = edit(current)? else {
            return Ok(());
        };
        let staged = stage_user_file(path, text.as_bytes(), new)
            .map_err(|error| SlotError::io("write", path, error))?;
        if read()? != before {
            continue;
        }
        return staged
            .commit()
            .map_err(|error| SlotError::io("write", path, error));
    }
    Err(SlotError::FileBusy {
        path: path.to_owned(),
        limit: LimitExceeded {
            name: "write_attempts",
            limit: MERGE_ATTEMPTS,
            actual: MERGE_ATTEMPTS + 1,
        },
    })
}

pub fn finish_error(error: tokio::task::JoinError) -> SlotError {
    SlotError::io(
        "finish",
        PathBuf::new(),
        io::Error::other(error.to_string()),
    )
}

pub async fn remove_file(guard: &LiveGuard, path: &Path) -> Result<(), SlotError> {
    guard.check(path)?;
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SlotError::io("remove", path, error)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[tokio::test]
    async fn a_write_between_the_read_and_the_rename_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude.json");
        std::fs::write(&path, r#"{"numStartups": 1}"#).unwrap();
        let guard = LiveGuard {
            home: dir.path().to_owned(),
            isolated: false,
        };
        let concurrent = path.clone();
        let mut rounds = 0;
        merge_object(&guard, &path, NewFileMode::UserUmask, move |state| {
            rounds += 1;
            if rounds == 1 {
                std::fs::write(&concurrent, r#"{"numStartups": 2, "projects": {}}"#).unwrap();
            }
            let mut state = state.unwrap();
            state
                .set_raw("oauthAccount", r#"{"emailAddress":"a@example.com"}"#)
                .unwrap();
            Ok(Some(state.into_string()))
        })
        .await
        .unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["numStartups"], 2, "{written}");
        assert!(written.get("projects").is_some(), "{written}");
        assert_eq!(written["oauthAccount"]["emailAddress"], "a@example.com");
    }
}
