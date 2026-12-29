use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::{GitError, GitRunner};
use sha2::{Digest, Sha256};

use crate::policy::JOB_BUNDLE_BYTES;

const SNAPSHOT_AUTHOR_NAME: &str = "Minicode";
const SNAPSHOT_AUTHOR_EMAIL: &str = "minicode@localhost";
const LFS_HEADER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub commit: String,
    pub tree: String,
    pub dirty: bool,
    pub relative_cwd: Option<String>,
    pub repo_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleFile {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

pub fn is_secret_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower.starts_with(".env") && lower != ".env.example" {
        return true;
    }
    if lower.ends_with(".pem")
        || lower.ends_with(".p12")
        || lower.ends_with(".key")
        || lower.ends_with(".mobileprovision")
    {
        return true;
    }
    if lower.starts_with("id_rsa") || lower.starts_with("id_ed25519") {
        return true;
    }
    if lower.ends_with(".json")
        && (lower.starts_with("credentials") || lower.starts_with("google-services"))
    {
        return true;
    }
    false
}

pub fn job_ref_name(job_id: &str) -> String {
    format!("refs/minicode/jobs/{job_id}")
}

pub async fn snapshot(
    git: &GitRunner,
    cwd: &Path,
    _job_id: &str,
) -> Result<Snapshot, BackendError> {
    let top_raw = git
        .checked(cwd, &["rev-parse", "--show-toplevel"], git.options())
        .await
        .map_err(|_| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("{} is not inside a Git checkout", cwd.display()),
            )
            .with_reason("not_a_git_repo")
        })?;
    let repo_root = PathBuf::from(top_raw.trim());
    let canon_root = fs::canonicalize(&repo_root).unwrap_or_else(|_| repo_root.clone());
    let canon_cwd = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let relative_cwd = canon_cwd
        .strip_prefix(&canon_root)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(|rel| rel.to_string_lossy().into_owned());

    let head = git
        .checked(
            &repo_root,
            &["rev-parse", "--verify", "HEAD"],
            git.options(),
        )
        .await
        .map_err(|_| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "{} has no commits yet; make an initial commit before running a remote job",
                    repo_root.display()
                ),
            )
            .with_reason("no_commits")
        })?
        .trim()
        .to_owned();

    let head_tree = git
        .checked(
            &repo_root,
            &["rev-parse", "--verify", "HEAD^{tree}"],
            git.options(),
        )
        .await
        .map_err(git_failed)?
        .trim()
        .to_owned();

    check_submodules(git, &repo_root).await?;
    let changed_paths = list_changed_paths(git, &repo_root).await?;
    check_secret_paths(&changed_paths)?;
    check_lfs_pointers(git, &repo_root, &changed_paths).await?;

    if changed_paths.is_empty() {
        return Ok(Snapshot {
            commit: head,
            tree: head_tree,
            dirty: false,
            relative_cwd,
            repo_root,
        });
    }

    let index_raw = git
        .checked(
            &repo_root,
            &["rev-parse", "--git-path", "index"],
            git.options(),
        )
        .await
        .map_err(git_failed)?;
    let index_rel = PathBuf::from(index_raw.trim());
    let real_index = if index_rel.is_absolute() {
        index_rel
    } else {
        repo_root.join(index_rel)
    };

    let temp_dir = std::env::temp_dir().join(format!("minicode-idx-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&temp_dir).map_err(io_failed)?;
    let temp_index = temp_dir.join("index");
    let _guard = TempDirGuard(temp_dir);

    if real_index.exists() {
        fs::copy(&real_index, &temp_index).map_err(io_failed)?;
    }

    let mut add_opts = git.options();
    add_opts
        .env
        .0
        .insert("GIT_INDEX_FILE".into(), temp_index.as_os_str().to_owned());
    git.checked(&repo_root, &["add", "-A"], add_opts)
        .await
        .map_err(git_failed)?;

    let mut write_opts = git.options();
    write_opts
        .env
        .0
        .insert("GIT_INDEX_FILE".into(), temp_index.as_os_str().to_owned());
    let tree = git
        .checked(&repo_root, &["write-tree"], write_opts)
        .await
        .map_err(git_failed)?
        .trim()
        .to_owned();

    if tree == head_tree {
        return Ok(Snapshot {
            commit: head,
            tree: head_tree,
            dirty: false,
            relative_cwd,
            repo_root,
        });
    }

    let dates = git
        .checked(
            &repo_root,
            &["show", "-s", "--format=%aI\n%cI", "HEAD"],
            git.options(),
        )
        .await
        .map_err(git_failed)?;
    let mut lines = dates.lines();
    let author_date = lines.next().unwrap_or("2026-01-01T00:00:00Z").trim();
    let committer_date = lines.next().unwrap_or(author_date).trim();

    let mut commit_opts = git.options();
    commit_opts
        .env
        .0
        .insert("GIT_AUTHOR_NAME".into(), SNAPSHOT_AUTHOR_NAME.into());
    commit_opts
        .env
        .0
        .insert("GIT_AUTHOR_EMAIL".into(), SNAPSHOT_AUTHOR_EMAIL.into());
    commit_opts
        .env
        .0
        .insert("GIT_AUTHOR_DATE".into(), author_date.into());
    commit_opts
        .env
        .0
        .insert("GIT_COMMITTER_NAME".into(), SNAPSHOT_AUTHOR_NAME.into());
    commit_opts
        .env
        .0
        .insert("GIT_COMMITTER_EMAIL".into(), SNAPSHOT_AUTHOR_EMAIL.into());
    commit_opts
        .env
        .0
        .insert("GIT_COMMITTER_DATE".into(), committer_date.into());

    let commit = git
        .checked(
            &repo_root,
            &[
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                "minicode job snapshot",
            ],
            commit_opts,
        )
        .await
        .map_err(git_failed)?
        .trim()
        .to_owned();

    Ok(Snapshot {
        commit,
        tree,
        dirty: true,
        relative_cwd,
        repo_root,
    })
}

pub async fn bundle(
    git: &GitRunner,
    snap: &Snapshot,
    job_id: &str,
    have: &[String],
    out_dir: &Path,
) -> Result<Option<BundleFile>, BackendError> {
    if have.iter().any(|sha| sha == &snap.commit) {
        return Ok(None);
    }
    let valid_have = filter_known_commits(git, &snap.repo_root, have).await?;
    let ref_name = job_ref_name(job_id);
    git.checked(
        &snap.repo_root,
        &["update-ref", &ref_name, &snap.commit],
        git.options(),
    )
    .await
    .map_err(git_failed)?;

    fs::create_dir_all(out_dir).map_err(io_failed)?;
    let bundle_path = out_dir.join(format!("{job_id}.bundle"));
    let bundle_arg = bundle_path.to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec!["bundle", "create", &bundle_arg, &ref_name];
    if !valid_have.is_empty() {
        args.push("--not");
        for sha in &valid_have {
            args.push(sha.as_str());
        }
    }
    let result = git.output(&snap.repo_root, &args, git.options()).await;
    let _ = git
        .output(
            &snap.repo_root,
            &["update-ref", "-d", &ref_name],
            git.options(),
        )
        .await;

    let output = result.map_err(|error| git_failed(GitError::Command(error)))?;
    if output.code != Some(0) {
        let _ = fs::remove_file(&bundle_path);
        let stderr = output.stderr.trim();
        if stderr.contains("Refusing to create empty bundle") {
            return Ok(None);
        }
        return Err(BackendError::new(
            ErrorCode::Internal,
            if stderr.is_empty() {
                "git bundle create failed".to_owned()
            } else {
                stderr.to_owned()
            },
        )
        .with_reason("git_bundle_failed"));
    }

    let meta = fs::metadata(&bundle_path).map_err(io_failed)?;
    let bytes = meta.len();
    if bytes > JOB_BUNDLE_BYTES {
        let _ = fs::remove_file(&bundle_path);
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_bundle_bytes",
                limit: JOB_BUNDLE_BYTES,
                actual: bytes,
            },
            "snapshot bundle is too large:",
        ));
    }
    let sha256 = sha256_file(&bundle_path)?;
    Ok(Some(BundleFile {
        path: bundle_path,
        bytes,
        sha256,
    }))
}

pub async fn cleanup_stale_job_refs(git: &GitRunner, repo_root: &Path) {
    let Ok(output) = git
        .checked(
            repo_root,
            &["for-each-ref", "--format=%(refname)", "refs/minicode/jobs"],
            git.options(),
        )
        .await
    else {
        return;
    };
    for ref_name in output.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let _ = git
            .output(repo_root, &["update-ref", "-d", ref_name], git.options())
            .await;
    }
}

async fn filter_known_commits(
    git: &GitRunner,
    repo_root: &Path,
    have: &[String],
) -> Result<Vec<String>, BackendError> {
    if have.is_empty() {
        return Ok(Vec::new());
    }
    let mut opts = git.options();
    let mut stdin = String::new();
    for sha in have {
        let trimmed = sha.trim();
        if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            stdin.push_str(trimmed);
            stdin.push('\n');
        }
    }
    if stdin.is_empty() {
        return Ok(Vec::new());
    }
    opts.input = Some(stdin.into_bytes());
    let output = git
        .checked(repo_root, &["cat-file", "--batch-check"], opts)
        .await
        .map_err(git_failed)?;
    let mut known = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(sha) = parts.next() else {
            continue;
        };
        let Some(kind) = parts.next() else {
            continue;
        };
        if kind == "commit" {
            known.push(sha.to_owned());
        }
    }
    Ok(known)
}

async fn check_submodules(git: &GitRunner, repo_root: &Path) -> Result<(), BackendError> {
    let output = git
        .checked(repo_root, &["ls-files", "--stage"], git.options())
        .await
        .map_err(git_failed)?;
    let mut submodules = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("160000 ")
            && let Some((_, path)) = rest.split_once('\t')
        {
            submodules.push(path.to_owned());
        }
    }
    if !submodules.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "remote jobs do not support Git submodules: {}",
                submodules.join(", ")
            ),
        )
        .with_reason("submodules_unsupported"));
    }
    Ok(())
}

async fn list_changed_paths(
    git: &GitRunner,
    repo_root: &Path,
) -> Result<Vec<String>, BackendError> {
    let output = git
        .output(
            repo_root,
            &["status", "--porcelain=v1", "-z", "-uall"],
            git.options(),
        )
        .await
        .map_err(|error| git_failed(GitError::Command(error)))?;
    if output.code != Some(0) {
        return Err(BackendError::new(
            ErrorCode::Internal,
            format!("git status failed: {}", output.stderr.trim()),
        ));
    }
    let mut paths = Vec::new();
    let mut entries = output.stdout.split(|byte| *byte == 0).peekable();
    while let Some(raw) = entries.next() {
        if raw.len() < 4 {
            continue;
        }
        let x = raw[0] as char;
        let y = raw[1] as char;
        let path = String::from_utf8_lossy(&raw[3..]).into_owned();
        if !path.is_empty() {
            paths.push(path);
        }
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            if let Some(orig) = entries.next() {
                let orig_path = String::from_utf8_lossy(orig).into_owned();
                if !orig_path.is_empty() {
                    paths.push(orig_path);
                }
            }
        }
    }
    Ok(paths)
}

fn check_secret_paths(paths: &[String]) -> Result<(), BackendError> {
    let mut refused: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| is_secret_path(Path::new(path)))
        .collect();
    refused.sort_unstable();
    refused.dedup();
    if !refused.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "refusing to send uncommitted files that look like secrets: {}",
                refused.join(", ")
            ),
        )
        .with_reason("secret_file_refused"));
    }
    Ok(())
}

async fn check_lfs_pointers(
    git: &GitRunner,
    repo_root: &Path,
    changed_paths: &[String],
) -> Result<(), BackendError> {
    let mut lfs_files = Vec::new();
    if repo_root.join(".gitattributes").is_file() {
        let tracked = git
            .checked(repo_root, &["ls-files"], git.options())
            .await
            .map_err(git_failed)?;
        if !tracked.trim().is_empty() {
            let mut opts = git.options();
            opts.input = Some(tracked.into_bytes());
            if let Ok(attrs) = git
                .checked(repo_root, &["check-attr", "--stdin", "filter"], opts)
                .await
            {
                for line in attrs.lines() {
                    if let Some((path, rest)) = line.split_once(": filter: ")
                        && rest.trim() == "lfs"
                    {
                        lfs_files.push(path.to_owned());
                    }
                }
            }
        }
    }
    for rel in changed_paths {
        let full = repo_root.join(rel);
        if is_lfs_pointer_file(&full) && !lfs_files.iter().any(|existing| existing == rel) {
            lfs_files.push(rel.clone());
        }
    }
    if !lfs_files.is_empty() {
        lfs_files.sort();
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "remote jobs do not support Git LFS pointers: {}",
                lfs_files.join(", ")
            ),
        )
        .with_reason("git_lfs_unsupported"));
    }
    Ok(())
}

fn is_lfs_pointer_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 1024 {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = [0_u8; 64];
    let Ok(read) = file.read(&mut buf) else {
        return false;
    };
    buf[..read].starts_with(LFS_HEADER)
}

pub fn sha256_file(path: &Path) -> Result<String, BackendError> {
    let mut file = File::open(path).map_err(io_failed)?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(io_failed)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git_failed(error: GitError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("git error: {error}"))
}

fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("snapshot I/O error: {error}"))
}

#[cfg(test)]
mod tests;
