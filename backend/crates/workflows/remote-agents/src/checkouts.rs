use std::collections::{BTreeSet, HashSet};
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
        let import_prefix = format!("refs/minicode/import/{child_id}");
        let res = self
            .git
            .output(
                &repo,
                &["fetch", "--no-tags", &bundle_str, &ref_spec],
                self.git.options(),
            )
            .await
            .map_err(|e| git_err(GitError::Command(e)))?;
        let used_import_prefix = res.code != Some(0);
        if used_import_prefix {
            let _ = self
                .git
                .checked(
                    &repo,
                    &[
                        "fetch",
                        "--no-tags",
                        &bundle_str,
                        &format!("+refs/*:{import_prefix}/*"),
                    ],
                    self.git.options(),
                )
                .await
                .map_err(git_err)?;
        }
        let pin_result = self
            .pin_commit(workspace_key, child_id, expected_commit)
            .await;
        if used_import_prefix {
            self.delete_refs_with_prefix(&repo, &import_prefix).await;
        }
        pin_result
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
                .checked(&wt, &["clean", "-ffd"], self.git.options())
                .await
                .map_err(git_err)?;
        }

        let local_files = self.local_files_dir(workspace_key);
        let wt_copy = wt.clone();
        let exclude_out = self
            .git
            .checked(
                &wt,
                &["rev-parse", "--git-path", "info/exclude"],
                self.git.options(),
            )
            .await
            .map_err(git_err)?;
        let exclude_raw = PathBuf::from(exclude_out.trim());
        let exclude_path = if exclude_raw.is_absolute() {
            exclude_raw
        } else {
            wt.join(exclude_raw)
        };
        tokio::task::spawn_blocking(move || {
            copy_local_files_and_exclude(&local_files, &wt_copy, &exclude_path)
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

    pub async fn delete_branch(&self, workspace_key: &str, branch_name: &str) {
        let repo = self.repo_dir(workspace_key);
        if !repo.join(".git").exists() || branch_name.is_empty() {
            return;
        }
        let _ = self
            .git
            .output(&repo, &["branch", "-D", branch_name], self.git.options())
            .await;
    }

    pub async fn worktree_has_unreturned_changes(
        &self,
        worktree_path: &Path,
        baseline_commit: Option<&str>,
    ) -> bool {
        let Some(baseline) = baseline_commit else {
            return true;
        };
        if !worktree_path.exists() {
            return true;
        }
        let Ok(snap) =
            minicode_jobs::snapshot::snapshot(&self.git, worktree_path, "check-unreturned").await
        else {
            return true;
        };
        let tree_spec = format!("{baseline}^{{tree}}");
        let Ok(out) = self
            .git
            .output(
                worktree_path,
                &["rev-parse", &tree_spec],
                self.git.options(),
            )
            .await
        else {
            return true;
        };
        if out.code != Some(0) {
            return true;
        }
        let baseline_tree = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if baseline_tree.is_empty() {
            return true;
        }
        snap.tree != baseline_tree
    }

    pub async fn cleanup_released_checkout(
        &self,
        workspace_key: &str,
        child_id: &str,
        branch_name: &str,
        worktree_path: &Path,
        discard_to_commit: Option<&str>,
    ) {
        self.remove_pin_ref(workspace_key, child_id).await;
        if worktree_path.exists() {
            if let Some(target) = discard_to_commit {
                let _ = self
                    .git
                    .output(
                        worktree_path,
                        &["checkout", "--detach", "-f", target],
                        self.git.options(),
                    )
                    .await;
                let _ = self
                    .git
                    .output(
                        worktree_path,
                        &["reset", "--hard", target],
                        self.git.options(),
                    )
                    .await;
                let _ = self
                    .git
                    .output(worktree_path, &["clean", "-ffd"], self.git.options())
                    .await;
            } else {
                let _ = self
                    .git
                    .output(
                        worktree_path,
                        &["checkout", "--detach", "HEAD"],
                        self.git.options(),
                    )
                    .await;
            }
        }
        self.delete_branch(workspace_key, branch_name).await;
        let upload_dir = self.upload_dir(child_id);
        let bundles_dir = self.data_dir.join("agents").join("bundles");
        let bundle_prefix = format!("{child_id}-");
        let _ = tokio::task::spawn_blocking(move || {
            let _ = fs::remove_dir_all(upload_dir);
            if let Ok(entries) = fs::read_dir(&bundles_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    if name.to_string_lossy().starts_with(&bundle_prefix) {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        })
        .await;
    }

    pub async fn cleanup_stale_uploads(&self, keep: &HashSet<String>) {
        let uploads_root = self.data_dir.join("agents").join("uploads");
        let keep = keep.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let Ok(entries) = fs::read_dir(&uploads_root) else {
                return;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !keep.contains(name_str.as_ref()) {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        })
        .await;
    }

    async fn delete_refs_with_prefix(&self, repo: &Path, prefix: &str) {
        let out = self
            .git
            .output(
                repo,
                &["for-each-ref", "--format=%(refname)", prefix],
                self.git.options(),
            )
            .await;
        if let Ok(out) = out
            && out.code == Some(0)
        {
            for ref_name in String::from_utf8_lossy(&out.stdout).lines() {
                let trimmed = ref_name.trim();
                if !trimmed.is_empty() {
                    let _ = self
                        .git
                        .output(repo, &["update-ref", "-d", trimmed], self.git.options())
                        .await;
                }
            }
        }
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
    exclude_path: &Path,
) -> Result<(), BackendError> {
    if !local_dir.is_dir() {
        return Ok(());
    }
    let mut copied = BTreeSet::new();
    copy_dir_recursive(local_dir, local_dir, worktree, &mut copied).map_err(io_err)?;
    if copied.is_empty() {
        return Ok(());
    }
    if let Some(parent) = exclude_path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let existing = fs::read_to_string(exclude_path).unwrap_or_default();
    let existing_lines: BTreeSet<&str> = existing.lines().collect();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(exclude_path)
        .map_err(io_err)?;
    for rel in copied {
        let pattern = format_exclude_pattern(&rel);
        if !existing_lines.contains(pattern.as_str()) {
            writeln!(file, "{pattern}").map_err(io_err)?;
        }
    }
    Ok(())
}

fn format_exclude_pattern(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len() + 2);
    out.push('/');
    for ch in rel.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '#' | '!') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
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
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    use minicode_kernel::{EnvMap, GuardConfig};
    use minicode_platform::process::LoginEnvironment;
    use minicode_platform::process::git::GitRunner;
    use minicode_protocol::remote_agents::RemoteSnapshotStatus;

    use super::{CheckoutManager, clean_origin_url};
    use crate::changes::snapshot_and_validate_turn;

    fn test_git() -> GitRunner {
        let mut env = EnvMap::default();
        if let Some(path) = std::env::var_os("PATH") {
            env.0.insert("PATH".into(), path);
        }
        let login = Arc::new(LoginEnvironment::inherited_only(env));
        let guard = GuardConfig {
            guard_exe: std::env::current_exe().unwrap(),
            admission: None,
        };
        GitRunner::with_user_umask(login, guard, 0o022)
            .unwrap()
            .without_path_refresh()
    }

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@localhost")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@localhost")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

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

    #[tokio::test]
    async fn linked_worktree_excludes_machine_local_env_file_during_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let git = test_git();
        let mgr = CheckoutManager::new(tmp.path().to_path_buf(), git.clone());
        let ws_key = "ws-local-exclude";
        let repo = mgr.ensure_repo(ws_key, None).await.unwrap();
        fs::write(repo.join("app.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "app.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "init"]);
        let start = run_git(&repo, &["rev-parse", "HEAD"]);

        let local_dir = mgr.local_files_dir(ws_key);
        fs::create_dir_all(&local_dir).unwrap();
        fs::write(local_dir.join(".env"), "TOKEN=machine-local\n").unwrap();

        let (_repo, wt) = mgr
            .prepare_worktree(ws_key, None, 0, "mc/child-env", &start)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(wt.join(".env")).unwrap(),
            "TOKEN=machine-local\n"
        );
        let status = run_git(&wt, &["status", "--porcelain"]);
        assert!(
            status.is_empty(),
            ".env must be excluded from git status in linked worktree: {status}"
        );

        fs::write(wt.join("app.txt"), "v2\n").unwrap();
        let snap = snapshot_and_validate_turn(
            &git,
            &mgr,
            ws_key,
            &wt,
            "child-env",
            "turn-1",
            &start,
            std::slice::from_ref(&start),
        )
        .await
        .unwrap();
        assert_eq!(snap.status, RemoteSnapshotStatus::Ready);
        assert_eq!(snap.changed_files, 1);
    }
}
