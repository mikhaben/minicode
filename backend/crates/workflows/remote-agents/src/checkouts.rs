use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use minicode_jobs::workspace::WorkspaceManager;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::{GitError, GitRunner};

pub const REMOTE_AGENT_CHECKOUTS: u32 = 3;
pub const REMOTE_AGENT_DEFAULT_LIMIT: u32 = 1;

#[derive(Clone)]
pub struct CheckoutManager {
    data_dir: PathBuf,
    git: GitRunner,
}

impl CheckoutManager {
    pub fn new(data_dir: PathBuf, git: GitRunner) -> CheckoutManager {
        CheckoutManager { data_dir, git }
    }

    pub fn repo_dir(&self, workspace_key: &str) -> PathBuf {
        self.data_dir
            .join("agents")
            .join("repos")
            .join(workspace_key)
    }

    pub fn worktree_dir(&self, workspace_key: &str, slot: u32) -> PathBuf {
        self.data_dir
            .join("agents")
            .join("checkouts")
            .join(workspace_key)
            .join(slot.to_string())
    }

    pub fn upload_dir(&self, child_id: &str) -> PathBuf {
        self.data_dir.join("agents").join("uploads").join(child_id)
    }

    pub fn return_bundle_path(&self, child_id: &str, turn_id: &str) -> PathBuf {
        let safe_turn: String = turn_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.data_dir
            .join("agents")
            .join("bundles")
            .join(format!("{child_id}-{safe_turn}.bundle"))
    }

    pub fn local_files_dir(&self, workspace_key: &str) -> PathBuf {
        self.data_dir
            .join("jobs")
            .join("local-files")
            .join(workspace_key)
    }

    pub async fn ensure_repo(
        &self,
        workspace_key: &str,
        repository_key: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        WorkspaceManager::validate_key(workspace_key)?;
        let repo = self.repo_dir(workspace_key);
        let needs_init = !repo.join(".git").exists();
        if needs_init {
            let dir = repo.clone();
            tokio::task::spawn_blocking(move || fs::create_dir_all(&dir))
                .await
                .map_err(join_err)?
                .map_err(io_err)?;
            self.git
                .checked(&repo, &["init", "-q"], self.git.options())
                .await
                .map_err(git_err)?;
        }
        if let Some(url) = repository_key.and_then(clean_origin_url) {
            let current = self
                .git
                .output(&repo, &["remote", "get-url", "origin"], self.git.options())
                .await
                .ok()
                .filter(|out| out.code == Some(0))
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
            match current.as_deref() {
                Some(existing) if existing == url => {}
                Some(_) => {
                    let _ = self
                        .git
                        .checked(
                            &repo,
                            &["remote", "set-url", "origin", &url],
                            self.git.options(),
                        )
                        .await;
                }
                None => {
                    let _ = self
                        .git
                        .checked(
                            &repo,
                            &["remote", "add", "origin", &url],
                            self.git.options(),
                        )
                        .await;
                }
            }
        }
        Ok(repo)
    }

    pub async fn known_commits(&self, workspace_key: &str) -> Result<Vec<String>, BackendError> {
        WorkspaceManager::validate_key(workspace_key)?;
        let repo = self.repo_dir(workspace_key);
        if !repo.join(".git").exists() {
            return Ok(Vec::new());
        }
        let out = self
            .git
            .output(
                &repo,
                &["for-each-ref", "--format=%(objectname)", "refs/"],
                self.git.options(),
            )
            .await
            .map_err(|e| git_err(GitError::Command(e)))?;
        if out.code != Some(0) {
            return Ok(Vec::new());
        }
        let mut commits: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
            .collect();
        commits.sort();
        commits.dedup();
        Ok(commits)
    }

    pub async fn import_bundle(
        &self,
        workspace_key: &str,
        child_id: &str,
        bundle_path: &Path,
        expected_commit: &str,
    ) -> Result<(), BackendError> {
        let repo = self.ensure_repo(workspace_key, None).await?;
        let bundle_str = bundle_path.to_string_lossy().into_owned();
        let ref_spec = format!("refs/minicode/agents/{child_id}:refs/minicode/agents/{child_id}");
        let res = self
            .git
            .output(
                &repo,
                &["fetch", "--no-tags", &bundle_str, &ref_spec],
                self.git.options(),
            )
            .await
            .map_err(|e| git_err(GitError::Command(e)))?;
        if res.code != Some(0) {
            let _ = self
                .git
                .checked(
                    &repo,
                    &[
                        "fetch",
                        "--no-tags",
                        &bundle_str,
                        &format!("+refs/*:refs/minicode/import/{child_id}/*"),
                    ],
                    self.git.options(),
                )
                .await
                .map_err(git_err)?;
        }
        self.pin_commit(workspace_key, child_id, expected_commit)
            .await
    }

    pub async fn pin_commit(
        &self,
        workspace_key: &str,
        child_id: &str,
        commit: &str,
    ) -> Result<(), BackendError> {
        let repo = self.repo_dir(workspace_key);
        let check = self
            .git
            .output(&repo, &["cat-file", "-t", commit], self.git.options())
            .await
            .map_err(|e| git_err(GitError::Command(e)))?;
        if check.code != Some(0) || String::from_utf8_lossy(&check.stdout).trim() != "commit" {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("runner repository does not have commit {commit}"),
            )
            .with_reason("missing_commit"));
        }
        let pin_ref = format!("refs/minicode/agents/{child_id}");
        self.git
            .checked(&repo, &["update-ref", &pin_ref, commit], self.git.options())
            .await
            .map_err(git_err)?;
        Ok(())
    }

    pub async fn prepare_worktree(
        &self,
        workspace_key: &str,
        repository_key: Option<&str>,
        slot: u32,
        branch_name: &str,
        start_commit: &str,
    ) -> Result<(PathBuf, PathBuf), BackendError> {
        let repo = self.ensure_repo(workspace_key, repository_key).await?;
        let wt = self.worktree_dir(workspace_key, slot);
        let wt_str = wt.to_string_lossy().into_owned();
        if wt.exists() {
            let valid = self
                .git
                .output(
                    &wt,
                    &["rev-parse", "--is-inside-work-tree"],
                    self.git.options(),
                )
                .await
                .is_ok_and(|out| out.code == Some(0));
            if !valid {
                let _ = self
                    .git
                    .output(
                        &repo,
                        &["worktree", "remove", "--force", &wt_str],
                        self.git.options(),
                    )
                    .await;
                let rm = wt.clone();
                let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm)).await;
                let _ = self
                    .git
                    .output(&repo, &["worktree", "prune"], self.git.options())
                    .await;
            }
        }
        if !wt.exists() {
            if let Some(parent) = wt.parent() {
                let p = parent.to_path_buf();
                tokio::task::spawn_blocking(move || fs::create_dir_all(p))
                    .await
                    .map_err(join_err)?
                    .map_err(io_err)?;
            }
            self.git
                .checked(
                    &repo,
                    &["worktree", "add", "-B", branch_name, &wt_str, start_commit],
                    self.git.options(),
                )
                .await
                .map_err(git_err)?;
        } else {
            self.git
                .checked(
                    &wt,
                    &["checkout", "-f", "-B", branch_name, start_commit],
                    self.git.options(),
                )
                .await
                .map_err(git_err)?;
            self.git
                .checked(&wt, &["reset", "--hard", start_commit], self.git.options())
                .await
                .map_err(git_err)?;
            self.git
                .checked(&wt, &["clean", "-fd"], self.git.options())
                .await
                .map_err(git_err)?;
        }

        let local_files = self.local_files_dir(workspace_key);
        let wt_copy = wt.clone();
        let git_dir_out = self
            .git
            .checked(&wt, &["rev-parse", "--git-dir"], self.git.options())
            .await
            .map_err(git_err)?;
        let git_dir_raw = PathBuf::from(git_dir_out.trim());
        let git_dir = if git_dir_raw.is_absolute() {
            git_dir_raw
        } else {
            wt.join(git_dir_raw)
        };
        tokio::task::spawn_blocking(move || {
            copy_local_files_and_exclude(&local_files, &wt_copy, &git_dir)
        })
        .await
        .map_err(join_err)??;

        Ok((repo, wt))
    }

    pub fn local_file_rel_paths(&self, workspace_key: &str) -> BTreeSet<String> {
        let dir = self.local_files_dir(workspace_key);
        let mut out = BTreeSet::new();
        collect_rel_paths(&dir, &dir, &mut out);
        out
    }

    pub async fn remove_pin_ref(&self, workspace_key: &str, child_id: &str) {
        let repo = self.repo_dir(workspace_key);
        if !repo.join(".git").exists() {
            return;
        }
        let pin_ref = format!("refs/minicode/agents/{child_id}");
        let _ = self
            .git
            .output(&repo, &["update-ref", "-d", &pin_ref], self.git.options())
            .await;
    }
}

pub fn clean_origin_url(repository_key: &str) -> Option<String> {
    let trimmed = repository_key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let no_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let without_scheme = no_query
        .strip_prefix("https://")
        .or_else(|| no_query.strip_prefix("http://"))
        .or_else(|| no_query.strip_prefix("ssh://"))
        .unwrap_or(no_query);
    let without_creds = match without_scheme.rsplit_once('@') {
        Some((_, host_path)) => host_path,
        None => without_scheme,
    };
    let normalized = without_creds.trim_matches('/');
    if normalized.is_empty() || !normalized.contains('/') {
        return None;
    }
    let with_git = if normalized.ends_with(".git") {
        normalized.to_owned()
    } else {
        format!("{normalized}.git")
    };
    Some(format!("https://{with_git}"))
}

fn copy_local_files_and_exclude(
    local_dir: &Path,
    worktree: &Path,
    git_dir: &Path,
) -> Result<(), BackendError> {
    if !local_dir.is_dir() {
        return Ok(());
    }
    let mut copied = BTreeSet::new();
    copy_dir_recursive(local_dir, local_dir, worktree, &mut copied).map_err(io_err)?;
    if copied.is_empty() {
        return Ok(());
    }
    let exclude_path = git_dir.join("info").join("exclude");
    if let Some(parent) = exclude_path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let existing = fs::read_to_string(&exclude_path).unwrap_or_default();
    let existing_lines: BTreeSet<&str> = existing.lines().collect();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&exclude_path)
        .map_err(io_err)?;
    for rel in copied {
        if !existing_lines.contains(rel.as_str()) {
            writeln!(file, "{rel}").map_err(io_err)?;
        }
    }
    Ok(())
}

fn copy_dir_recursive(
    root: &Path,
    current: &Path,
    dest_root: &Path,
    copied: &mut BTreeSet<String>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path.strip_prefix(root).map_err(std::io::Error::other)?;
        let dest = dest_root.join(rel);
        if meta.is_dir() {
            fs::create_dir_all(&dest)?;
            copy_dir_recursive(root, &path, dest_root, copied)?;
        } else if meta.is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&path, &dest)?;
            copied.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn collect_rel_paths(root: &Path, current: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_rel_paths(root, &path, out);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn git_err(error: GitError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("git checkout error: {error}"))
}

fn io_err(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("checkout I/O error: {error}"))
}

fn join_err(error: tokio::task::JoinError) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("checkout task failed: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::clean_origin_url;

    #[test]
    fn clean_origin_url_strips_credentials_and_query_and_normalizes_https() {
        assert_eq!(
            clean_origin_url("github.com/acme/app"),
            Some("https://github.com/acme/app.git".to_owned())
        );
        assert_eq!(
            clean_origin_url("https://user:token@github.com/acme/app.git?ref=main#top"),
            Some("https://github.com/acme/app.git".to_owned())
        );
        assert_eq!(clean_origin_url(""), None);
    }
}
