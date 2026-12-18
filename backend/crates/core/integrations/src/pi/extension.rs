use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};

use minicode_harness::api::{HarnessError, TurnConfig};
use minicode_protocol::sessions::RuntimeMode;

pub(crate) const EXTENSION: &str = include_str!("assets/minicode-permissions.ts");

pub(crate) const CHECKPOINTS: &str = include_str!("assets/minicode-checkpoints.ts");

pub(crate) const CHECKPOINT_TITLE: &str = "minicode.checkpoint";

pub(crate) const MODE_ENV: &str = "MINICODE_PI_PERMISSION_MODE";

pub(crate) fn permission_mode(config: &TurnConfig) -> Option<&'static str> {
    match config.runtime_mode {
        RuntimeMode::FullAccess => None,
        RuntimeMode::AutoAcceptEdits => Some("auto-accept-edits"),
        RuntimeMode::Supervised | RuntimeMode::Auto | RuntimeMode::Unknown => Some("supervised"),
    }
}

#[derive(Debug)]
pub(crate) struct Written(PathBuf);

impl Written {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn write_extension(state_dir: &Path) -> Result<Written, HarnessError> {
    write_checked(state_dir, |_| {})
}

pub(crate) fn write_checkpoints(state_dir: &Path) -> Result<Written, HarnessError> {
    write_asset(state_dir, "minicode-checkpoints", CHECKPOINTS, |_| {})
}

pub(crate) fn write_checked(
    state_dir: &Path,
    between: impl FnOnce(&Path),
) -> Result<Written, HarnessError> {
    write_asset(state_dir, "minicode-permissions", EXTENSION, between)
}

fn write_asset(
    state_dir: &Path,
    prefix: &str,
    content: &str,
    between: impl FnOnce(&Path),
) -> Result<Written, HarnessError> {
    check_folder(state_dir)?;
    let name = format!("{prefix}-{}.ts", uuid::Uuid::now_v7().as_simple());
    let path = state_dir.join(&name);
    let temp = state_dir.join(format!(".{name}.tmp"));
    if let Err(error) = write_new(&temp, &path, content) {
        let _ = std::fs::remove_file(&temp);
        return Err(refuse(format!(
            "could not be written to {}: {error}",
            path.display()
        )));
    }
    let written = Written(path);
    between(written.path());
    verify(written.path(), content)?;
    Ok(written)
}

fn check_folder(dir: &Path) -> Result<(), HarnessError> {
    let shown = dir.display();
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|error| refuse(format!("folder {shown} can't be read: {error}")))?;
    if meta.file_type().is_symlink() {
        return Err(refuse(format!("folder {shown} is a symlink")));
    }
    if !meta.is_dir() {
        return Err(refuse(format!("folder {shown} is not a folder")));
    }
    owned_and_private(&meta, &format!("folder {shown}"), 0o700)
}

fn write_new(temp: &Path, path: &Path, content: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temp)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(temp, path)
}

fn verify(path: &Path, content: &str) -> Result<(), HarnessError> {
    let shown = path.display();
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| {
        refuse(format!(
            "{shown} can't be opened without following links: {error}"
        ))
    })?;
    let mut file = File::from(fd);
    let meta = file
        .metadata()
        .map_err(|error| refuse(format!("{shown} can't be read: {error}")))?;
    if !meta.is_file() {
        return Err(refuse(format!("{shown} is not a regular file")));
    }
    owned_and_private(&meta, &shown.to_string(), 0o600)?;
    let mut bytes = Vec::with_capacity(content.len() + 1);
    (&mut file)
        .take(content.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| refuse(format!("{shown} can't be read: {error}")))?;
    let want = hex::encode(Sha256::digest(content.as_bytes()));
    let got = hex::encode(Sha256::digest(&bytes));
    if got != want {
        return Err(refuse(format!(
            "{shown} has the wrong content: hash mismatch, sha256 {got}, expected {want}"
        )));
    }
    Ok(())
}

fn owned_and_private(meta: &std::fs::Metadata, what: &str, mode: u32) -> Result<(), HarnessError> {
    let us = rustix::process::geteuid().as_raw();
    if meta.uid() != us {
        return Err(refuse(format!(
            "{what} is owned by uid {}, not uid {us}",
            meta.uid()
        )));
    }
    let actual = meta.mode() & 0o777;
    if actual != mode {
        return Err(refuse(format!(
            "{what} has mode {actual:04o}, not {mode:04o}"
        )));
    }
    Ok(())
}

fn refuse(detail: String) -> HarnessError {
    HarnessError::Spawn {
        message: format!("Pi's permission extension is unsafe to load: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        dir
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn each_spawn_writes_its_own_private_file_and_removes_it() {
        let dir = state_dir();
        let first = write_extension(dir.path()).expect("written");
        let second = write_extension(dir.path()).expect("written");
        assert_ne!(first.path(), second.path());
        for written in [&first, &second] {
            assert_eq!(mode(written.path()), 0o600);
            assert_eq!(
                std::fs::read_to_string(written.path()).expect("read"),
                EXTENSION
            );
            let name = written
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            assert!(
                name.starts_with("minicode-permissions-") && name.ends_with(".ts"),
                "{name}"
            );
        }
        assert_eq!(names(dir.path()).len(), 2, "a temp file was left");
        drop(first);
        drop(second);
        assert_eq!(names(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn bytes_swapped_before_the_check_are_refused() {
        let dir = state_dir();
        let error = write_checked(dir.path(), |path| {
            std::fs::write(path, "export default function () {}\n").expect("swap");
        })
        .expect_err("refused");
        assert!(error.to_string().contains("hash mismatch"), "{error}");
        assert_eq!(names(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn a_symlink_swapped_in_is_refused() {
        let dir = state_dir();
        let elsewhere = tempfile::tempdir().expect("tempdir");
        let decoy = elsewhere.path().join("decoy.ts");
        std::fs::write(&decoy, EXTENSION).expect("decoy");
        std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        let error = write_checked(dir.path(), |path| {
            std::fs::remove_file(path).expect("remove");
            std::os::unix::fs::symlink(&decoy, path).expect("link");
        })
        .expect_err("refused");
        assert!(
            error.to_string().contains("without following links"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&decoy).expect("decoy"), EXTENSION);
    }

    #[test]
    fn a_symlinked_or_open_folder_is_refused() {
        let dir = state_dir();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).expect("real");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("link");
        let error = write_extension(&link).expect_err("symlink refused");
        assert!(error.to_string().contains("is a symlink"), "{error}");

        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let error = write_extension(&real).expect_err("0755 refused");
        assert!(error.to_string().contains("mode 0755, not 0700"), "{error}");
        assert_eq!(names(&real), Vec::<String>::new());
    }

    #[test]
    fn full_access_loads_no_extension_and_auto_asks() {
        let config = |runtime_mode| TurnConfig {
            runtime_mode,
            ..TurnConfig::default()
        };
        assert_eq!(permission_mode(&config(RuntimeMode::FullAccess)), None);
        assert_eq!(
            permission_mode(&config(RuntimeMode::AutoAcceptEdits)),
            Some("auto-accept-edits")
        );
        assert_eq!(
            permission_mode(&config(RuntimeMode::Auto)),
            Some("supervised")
        );
        assert_eq!(
            permission_mode(&config(RuntimeMode::Supervised)),
            Some("supervised")
        );
    }

    #[test]
    fn the_extension_reads_its_mode() {
        assert!(
            EXTENSION.contains(&format!("process.env.{MODE_ENV}")),
            "the extension doesn't read {MODE_ENV}"
        );
        assert!(
            EXTENSION.contains("\"auto-accept-edits\""),
            "the extension never checks auto-accept-edits"
        );
    }

    #[test]
    fn block_reasons_use_the_shared_envelope() {
        use minicode_harness::shared::envelope::TAG;
        assert!(!EXTENSION.contains("monocode"));
        assert_eq!(
            EXTENSION
                .matches(&format!(
                    "<{TAG} kind=\\\"message\\\" from=\\\"{TAG}\\\" to=\\\"pi\\\">"
                ))
                .count(),
            2
        );
    }
}
