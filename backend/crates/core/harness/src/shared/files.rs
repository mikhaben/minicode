use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use minicode_kernel::{
    LimitExceeded,
    error::{BackendError, ErrorCode},
};

pub const MAX_EXTERNAL_FILE_BYTES: u64 = super::jsonl::HARNESS_LINE_BYTES as u64;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    LimitExceeded(#[from] LimitExceeded),
}

impl ReadError {
    pub fn backend(self, path: &Path) -> BackendError {
        match self {
            Self::LimitExceeded(limit) => {
                BackendError::limit(limit, &format!("cannot read {}:", path.display()))
            }
            Self::Io(error) => BackendError::new(
                ErrorCode::Internal,
                format!("cannot read {}: {error}", path.display()),
            ),
        }
    }

    pub fn harness(self, name: &str) -> crate::api::HarnessError {
        match self {
            Self::LimitExceeded(limit) => crate::api::HarnessError::LimitExceeded(limit),
            Self::Io(error) => crate::api::HarnessError::Failed {
                message: format!("attachment {name} is unreadable: {error}"),
            },
        }
    }
}

pub fn read_bounded(path: &Path, name: &'static str, cap: u64) -> Result<Vec<u8>, ReadError> {
    let mut bytes = Vec::new();
    minicode_platform::fs::open_regular_nonblocking(path)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let actual = bytes.len() as u64;
    if actual > cap {
        return Err(LimitExceeded {
            name,
            limit: cap,
            actual,
        }
        .into());
    }
    Ok(bytes)
}

pub fn read_external(path: &Path) -> Result<Vec<u8>, ReadError> {
    read_bounded(path, "harness_file_bytes", MAX_EXTERNAL_FILE_BYTES)
}

pub fn inside_workspace(change_paths: &[PathBuf], grant_root: Option<&Path>, cwd: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(cwd) else {
        return false;
    };
    let inside = |path: &Path| resolved(cwd, path).is_some_and(|path| path.starts_with(&root));
    !change_paths.is_empty()
        && change_paths.iter().all(|path| inside(path))
        && grant_root.is_none_or(inside)
}

fn resolved(cwd: &Path, path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    for existing in absolute.ancestors() {
        let real = match std::fs::canonicalize(existing) {
            Ok(real) => real,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && absent(existing) => {
                continue;
            }
            Err(_) => return None,
        };
        let rest = absolute.strip_prefix(existing).ok()?;
        if rest
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        {
            return None;
        }
        return Some(real.join(rest));
    }
    None
}

fn absent(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_reads_validate_the_handle_and_report_actual_cap_plus_one() {
        let dir = tempfile::tempdir().expect("root");
        let file = dir.path().join("config");
        std::fs::write(&file, b"12345").expect("file");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        assert_eq!(
            read_bounded(&link, "fixture_bytes", 5).expect("regular symlink"),
            b"12345"
        );
        let error = read_bounded(&link, "fixture_bytes", 3).expect_err("cap");
        assert!(
            matches!(&error, ReadError::LimitExceeded(limit) if limit.name == "fixture_bytes" && limit.limit == 3 && limit.actual == 4)
        );
        assert!(matches!(
            error.harness("config"),
            crate::api::HarnessError::LimitExceeded(_)
        ));
        let fifo = dir.path().join("fifo");
        assert!(
            std::process::Command::new("/usr/bin/mkfifo")
                .arg(&fifo)
                .status()
                .expect("mkfifo")
                .success()
        );
        assert!(matches!(read_external(&fifo), Err(ReadError::Io(_))));
        assert!(matches!(read_external(dir.path()), Err(ReadError::Io(_))));
    }

    #[test]
    fn dot_dot_and_symlinks_out_of_the_folder_are_outside() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().join("work");
        std::fs::create_dir(&cwd).expect("cwd");
        std::os::unix::fs::symlink(dir.path(), cwd.join("up")).expect("symlink");
        assert!(inside_workspace(
            &[PathBuf::from("new/file.rs")],
            None,
            &cwd
        ));
        assert!(!inside_workspace(&[cwd.join("new/../../x")], None, &cwd));
        assert!(!inside_workspace(&[cwd.join("up/secret")], None, &cwd));
        assert!(inside_workspace(&[cwd.join("a")], Some(&cwd), &cwd));
        assert!(!inside_workspace(&[cwd.join("a")], Some(dir.path()), &cwd));
    }

    #[test]
    fn links_and_folders_that_cannot_be_resolved_are_never_inside() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().join("work");
        std::fs::create_dir(&cwd).expect("cwd");
        let outside = dir.path().join("outside");
        std::os::unix::fs::symlink(outside.join("target.rs"), cwd.join("dangling.rs"))
            .expect("dangling link");
        std::os::unix::fs::symlink(&outside, cwd.join("gone")).expect("link to a missing folder");
        assert!(!inside_workspace(&[cwd.join("dangling.rs")], None, &cwd));
        assert!(!inside_workspace(&[cwd.join("gone/new.rs")], None, &cwd));
        std::fs::write(cwd.join("file"), b"x").expect("file");
        assert!(!inside_workspace(&[cwd.join("file/below.rs")], None, &cwd));
        let sealed = cwd.join("sealed");
        std::fs::create_dir(&sealed).expect("sealed");
        std::fs::set_permissions(
            &sealed,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
        )
        .expect("chmod");
        let unverifiable = inside_workspace(&[sealed.join("inner/new.rs")], None, &cwd);
        std::fs::set_permissions(
            &sealed,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
        )
        .expect("chmod back");
        assert!(!unverifiable);
        assert!(inside_workspace(&[cwd.join("new/dir/file.rs")], None, &cwd));
        assert!(!outside.exists(), "the check wrote nothing outside");
    }
}
