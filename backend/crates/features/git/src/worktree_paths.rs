use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::error::GitServiceError;
use minicode_kernel::LimitExceeded;
use minicode_platform::path_limits::{PathLimits, path_limits};

pub(crate) fn project_identity(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

pub(crate) fn encode_project(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'/' => encoded.push('-'),
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'.' => encoded.push(char::from(byte)),
            other => encoded.push_str(&format!("~{other:02X}")),
        }
    }
    encoded
}

pub(crate) fn worktrees_folder(home: &Path) -> PathBuf {
    home.join(".minicode").join("worktrees")
}

pub(crate) fn root_with(home: &Path, project: &Path, limits: PathLimits) -> PathBuf {
    let project = project.to_string_lossy();
    let identity = project_identity(&project);
    let encoded = encode_project(identity);
    let name = match limits.name_max {
        Some(max) if encoded.len() as u64 > max => hex::encode(Sha256::digest(identity)),
        _ => encoded,
    };
    worktrees_folder(home).join(name)
}

pub(crate) async fn worktree_root(home: &Path, project: &Path) -> Result<PathBuf, GitServiceError> {
    let limits = volume_limits(&worktrees_folder(home)).await?;
    Ok(root_with(home, project, limits))
}

pub(crate) async fn volume_limits(path: &Path) -> Result<PathLimits, GitServiceError> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || path_limits(&path))
        .await
        .map_err(|error| GitServiceError::Failed(format!("the path limit query failed: {error}")))
}

pub(crate) fn path_limit_error(path: &Path, limits: PathLimits) -> GitServiceError {
    let bytes = path.as_os_str().as_encoded_bytes();
    let attempted = bytes.len() as u64;
    let longest = bytes
        .split(|byte| *byte == b'/')
        .map(|component| component.len() as u64)
        .max()
        .unwrap_or(0);
    let shown = |limit: Option<u64>| limit.map_or("not reported".to_owned(), |max| max.to_string());
    let message = format!(
        "Cannot create worktree {}: attempted_bytes={attempted}, longest_component_bytes={longest}, \
         name_max={}, path_max={}. Shorten the branch name, home, worktree root or project path.",
        path.display(),
        shown(limits.name_max),
        shown(limits.path_max),
    );
    let exceeded = match limits {
        PathLimits {
            name_max: Some(max),
            ..
        } if longest > max => Some(LimitExceeded {
            name: "name_max",
            limit: max,
            actual: longest,
        }),
        PathLimits {
            path_max: Some(max),
            ..
        } if attempted > max => Some(LimitExceeded {
            name: "path_max",
            limit: max,
            actual: attempted,
        }),
        _ => None,
    };
    GitServiceError::PathTooLong { message, exceeded }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_kernel::error::{BackendError, ErrorCode};

    #[test]
    fn project_paths_encode_byte_by_byte() {
        assert_eq!(encode_project("/a-b/~x_é"), "-a~2Db-~7Ex_~C3~A9");
        assert_eq!(encode_project("/repo.v2/Src_9"), "-repo.v2-Src_9");
        assert_eq!(project_identity("/a/b//"), "/a/b");
        assert_eq!(project_identity("/"), "/");
        assert_eq!(project_identity("/a\\b"), "/a\\b");
        assert_ne!(encode_project("/a-b"), encode_project("/a/b"));
    }

    #[test]
    fn an_encoding_longer_than_name_max_becomes_the_identity_hash() {
        let home = Path::new("/fixture");
        let long = format!("/long/{}", "é".repeat(200));
        let limited = PathLimits {
            name_max: Some(255),
            path_max: None,
        };
        let root = root_with(home, Path::new(&long), limited);
        let name = root.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, hex::encode(Sha256::digest(&long)));
        assert_eq!(
            root.parent().unwrap(),
            Path::new("/fixture/.minicode/worktrees")
        );

        assert_eq!(
            root_with(home, Path::new(&long), PathLimits::default()),
            worktrees_folder(home).join(encode_project(&long))
        );

        let fits = format!("/{}", "a".repeat(254));
        let at_limit = |path: &str| {
            root_with(home, Path::new(path), limited)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(at_limit(&fits), encode_project(&fits));
        let over = format!("{fits}a");
        assert_eq!(at_limit(&over), hex::encode(Sha256::digest(&over)));
        assert_eq!(at_limit(&format!("{fits}/")), encode_project(&fits));
    }

    #[test]
    fn an_overlong_path_names_its_bytes_and_the_volume_limits() {
        let path = PathBuf::from(format!("/home/{}/x", "é".repeat(150)));
        let error = BackendError::from(path_limit_error(
            &path,
            PathLimits {
                name_max: Some(255),
                path_max: None,
            },
        ));
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(error.reason.as_deref(), Some("worktree_path_too_long"));
        assert!(
            error.message.contains(
                "attempted_bytes=308, longest_component_bytes=300, name_max=255, \
                 path_max=not reported. Shorten"
            ),
            "{}",
            error.message
        );
        assert!(
            error.message.ends_with("name_max=255, asked for 300"),
            "{}",
            error.message
        );

        let unreported = BackendError::from(path_limit_error(&path, PathLimits::default()));
        assert_eq!(unreported.code, ErrorCode::LimitExceeded);
        assert!(unreported.limit.is_none());
        assert!(
            unreported
                .message
                .contains("name_max=not reported, path_max=not reported"),
            "{}",
            unreported.message
        );
    }
}
