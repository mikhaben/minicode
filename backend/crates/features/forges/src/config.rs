use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{
    check_private, ensure_private_dir, open_private_file, sync_dir, write_atomic,
};

const FILE: &str = "gitlab-config.json";

const NAME: &str = "gitlab";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UrlConfig {
    pub version: u32,
    pub url: String,
    pub token: String,
}

impl std::fmt::Debug for UrlConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlConfig")
            .field("version", &self.version)
            .field("url", &self.url)
            .field("token", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ForgeConfig {
    data: PathBuf,
    directory: PathBuf,
}

impl ForgeConfig {
    pub fn new(data_dir: &Path) -> ForgeConfig {
        ForgeConfig {
            data: data_dir.to_owned(),
            directory: data_dir.join("inbox"),
        }
    }

    fn path(&self) -> PathBuf {
        self.directory.join(FILE)
    }

    pub(crate) async fn blocking<T, F>(&self, op: F) -> Result<T, BackendError>
    where
        F: FnOnce(&ForgeConfig) -> Result<T, BackendError> + Send + 'static,
        T: Send + 'static,
    {
        let config = self.clone();
        tokio::task::spawn_blocking(move || op(&config))
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("the inbox settings task failed: {error}"),
                )
            })?
    }

    pub(crate) fn read_raw(&self) -> Result<Option<String>, BackendError> {
        private_folder(&self.data)?;
        if !private_folder_if_present(&self.directory)? {
            return Ok(None);
        }
        let path = self.path();
        let unreadable = |detail: String| {
            BackendError::new(
                ErrorCode::Unavailable,
                format!("Could not read {NAME} settings: {detail}"),
            )
            .with_reason("inbox_config_unreadable")
        };
        let Some(mut file) =
            open_private_file(&path).map_err(|error| private_read_error(&path, error))?
        else {
            return Ok(None);
        };
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|error| unreadable(error.to_string()))?;
        Ok(Some(text))
    }

    pub(crate) fn read(&self) -> Result<Option<UrlConfig>, BackendError> {
        let Some(raw) = self.read_raw()? else {
            return Ok(None);
        };
        let invalid = || {
            BackendError::new(
                ErrorCode::Unavailable,
                format!("{NAME} settings are invalid"),
            )
            .with_reason("inbox_config_invalid")
        };
        let value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
        if value.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
            let found = value
                .get("version")
                .map(ToString::to_string)
                .unwrap_or_else(|| "none".to_owned());
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("{} has version {found}; expected 1", self.path().display()),
            )
            .with_reason("inbox_config_invalid"));
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|_| invalid())
    }

    pub(crate) fn write<T: Serialize>(&self, value: &T) -> Result<(), BackendError> {
        let json = serde_json::to_string(value).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode {NAME} settings: {error}"),
            )
        })?;
        self.write_raw(&json)
    }

    pub(crate) fn write_raw(&self, value: &str) -> Result<(), BackendError> {
        private_folder(&self.data)?;
        let unwritable = |error: io::Error| {
            BackendError::new(
                ErrorCode::Unavailable,
                format!("Could not write {NAME} settings: {error}"),
            )
            .with_reason("inbox_config_unwritable")
        };
        ensure_private_dir(&self.directory).map_err(unwritable)?;
        private_folder(&self.directory)?;
        write_atomic(&self.path(), value.as_bytes()).map_err(unwritable)
    }

    pub(crate) fn delete(&self) -> Result<(), BackendError> {
        private_folder(&self.data)?;
        if !private_folder_if_present(&self.directory)? {
            return Ok(());
        }
        let path = self.path();
        let failed = |error: io::Error| {
            BackendError::new(
                ErrorCode::Unavailable,
                format!("Could not remove {NAME} settings: {error}"),
            )
            .with_reason("inbox_config_unwritable")
        };
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(not_private(&path, "it isn't a regular file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(failed(error)),
        }
        fs::remove_file(&path).map_err(failed)?;
        sync_dir(&self.directory).map_err(failed)
    }
}

fn not_private(path: &Path, detail: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        format!(
            "{} is not private to this user ({detail}), so the inbox keeps no credentials there",
            path.display()
        ),
    )
    .with_reason("inbox_config_not_private")
}

fn private_folder(path: &Path) -> Result<(), BackendError> {
    if !private_folder_if_present(path)? {
        return Err(not_private(path, "it doesn't exist"));
    }
    Ok(())
}

fn private_folder_if_present(path: &Path) -> Result<bool, BackendError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => check_private(path)
            .map(|()| true)
            .map_err(|error| not_private(path, &error.to_string())),
        Ok(_) => Err(not_private(path, "it isn't a folder")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(not_private(path, &error.to_string())),
    }
}

fn private_read_error(path: &Path, error: minicode_platform::fs::FsError) -> BackendError {
    use minicode_platform::fs::FsError;
    match error {
        FsError::NotOwner { owner, .. } => {
            not_private(path, &format!("it is owned by uid {owner}"))
        }
        FsError::InsecurePermissions { mode, .. } => {
            not_private(path, &format!("it has mode {mode:o}"))
        }
        FsError::InsecureAcl { .. } => {
            not_private(path, "it has an ACL granting access to another principal")
        }
        other => BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "Could not read {NAME} settings: {}",
                match other {
                    FsError::Io { source, .. } => source.to_string(),
                    FsError::Symlink { path } => format!("{} is a symbolic link", path.display()),
                    FsError::NotRegular { path } =>
                        format!("{} is not a regular file", path.display()),
                    other => other.to_string(),
                }
            ),
        )
        .with_reason("inbox_config_unreadable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_platform::fs::FsError;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn configuration_versions_are_checked_without_rewriting() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        ensure_private_dir(&data).unwrap();
        let config = ForgeConfig::new(&data);
        for (version, found) in [(None, "none"), (Some(2), "2"), (Some(0), "0")] {
            let mut value = serde_json::json!({"url": "https://gitlab.test", "token": "secret"});
            if let Some(version) = version {
                value["version"] = serde_json::json!(version);
            }
            let raw = serde_json::to_string_pretty(&value).unwrap();
            config.write_raw(&raw).unwrap();
            let error = config.read().unwrap_err();
            assert_eq!(error.reason.as_deref(), Some("inbox_config_invalid"));
            assert_eq!(
                error.message,
                format!(
                    "{} has version {found}; expected 1",
                    config.path().display()
                )
            );
            assert_eq!(fs::read_to_string(config.path()).unwrap(), raw);
        }
        let credentials = UrlConfig {
            version: 1,
            url: "https://gitlab.test".into(),
            token: "secret".into(),
        };
        config.write(&credentials).unwrap();
        let bytes = fs::read(config.path()).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["version"],
            1
        );
        assert_eq!(config.read().unwrap(), Some(credentials));
        assert_eq!(fs::read(config.path()).unwrap(), bytes);
    }

    #[test]
    fn foreign_read_acl_refuses_credentials() {
        const PROBE: &str = "MINICODE_FORGE_ACL_PROBE";
        if std::env::var_os(PROBE).is_none() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home");
            fs::create_dir(&home).unwrap();
            let (_, module) = module_path!().split_once("::").unwrap();
            let name = format!("{module}::foreign_read_acl_refuses_credentials");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&name, "--exact"])
                .env_clear()
                .env("HOME", &home)
                .env("MINICODE_TEST", "1")
                .env("MINICODE_TEST_ROOT", root.path())
                .env(PROBE, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{name} failed in its rooted process\n{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let root = minicode_kernel::testing::test_root()
            .unwrap()
            .join(format!("forge-acl-{}", uuid::Uuid::new_v4()));
        ensure_private_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let config = ForgeConfig::new(&root);
        config.write_raw("test credential").unwrap();
        assert_eq!(
            config.read_raw().unwrap().as_deref(),
            Some("test credential")
        );
        let path = config.path();
        if !minicode_platform::grant_test_foreign_read_acl(&path).unwrap() {
            return;
        }
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let error = config.read_raw().unwrap_err();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(error.reason.as_deref(), Some("inbox_config_not_private"));
    }

    #[test]
    fn owner_and_mode_errors_keep_inbox_messages() {
        let path = Path::new("/test/gitlab-config.json");
        for (error, detail) in [
            (
                FsError::NotOwner {
                    path: path.into(),
                    owner: 123,
                    expected: 456,
                },
                "it is owned by uid 123",
            ),
            (
                FsError::InsecurePermissions {
                    path: path.into(),
                    mode: 0o644,
                },
                "it has mode 644",
            ),
        ] {
            let error = private_read_error(path, error);
            assert_eq!(error.code, ErrorCode::Unavailable);
            assert_eq!(error.reason.as_deref(), Some("inbox_config_not_private"));
            assert_eq!(
                error.message,
                format!(
                    "{} is not private to this user ({detail}), so the inbox keeps no credentials there",
                    path.display()
                )
            );
        }
    }
}
