use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use minicode_jobs::policy::JOB_BUNDLE_BYTES;
use minicode_jobs::snapshot::{bundle, is_secret_path, snapshot};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::{GitError, GitRunner};
use minicode_protocol::remote_agents::{RemoteAgentSnapshotResult, RemoteSnapshotStatus};
use uuid::Uuid;

use crate::checkouts::CheckoutManager;

#[allow(
    clippy::too_many_arguments,
    reason = "turn snapshot validates commit history, secrets, machine-local files and bundle size"
)]
pub async fn snapshot_and_validate_turn(
    git: &GitRunner,
    checkouts: &CheckoutManager,
    workspace_key: &str,
    worktree_path: &Path,
    child_id: &str,
    turn_id: &str,
    start_commit: &str,
    have: &[String],
) -> Result<RemoteAgentSnapshotResult, BackendError> {
    let wt_display = worktree_path.display().to_string();
    let tag = format!("agent-{child_id}-{turn_id}");
    let snap = match snapshot(git, worktree_path, &tag).await {
        Ok(snap) => snap,
        Err(error) => {
            return Ok(refused(
                error.reason.unwrap_or_else(|| "snapshot_failed".to_owned()),
                error.message,
                wt_display,
            ));
        }
    };

    let ancestor = git
        .output(
            worktree_path,
            &["merge-base", "--is-ancestor", start_commit, &snap.commit],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if ancestor.code != Some(0) {
        return Ok(refused(
            "history_diverged".to_owned(),
            format!(
                "child history does not descend from start commit {start_commit}; changes remain in {wt_display}"
            ),
            wt_display,
        ));
    }

    let local_files = checkouts.local_file_rel_paths(workspace_key);
    if let Some((reason, msg)) =
        scan_commits_since_start(git, worktree_path, start_commit, &snap.commit, &local_files)
            .await?
    {
        return Ok(refused(
            reason,
            format!("{msg}; changes remain in {wt_display}"),
            wt_display,
        ));
    }

    let diff_out = git
        .output(
            worktree_path,
            &["diff", "--name-only", "-z", start_commit, &snap.commit],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if diff_out.code != Some(0) {
        return Ok(refused(
            "diff_failed".to_owned(),
            format!(
                "cannot diff child changes: {}",
                String::from_utf8_lossy(&diff_out.stderr).trim()
            ),
            wt_display,
        ));
    }
    let changed_files = diff_out
        .stdout
        .split(|b| *b == 0)
        .filter(|entry| !entry.is_empty())
        .count() as u32;
    if changed_files == 0 {
        return Ok(RemoteAgentSnapshotResult {
            status: RemoteSnapshotStatus::NoChanges,
            commit: Some(snap.commit),
            dirty: snap.dirty,
            changed_files: 0,
            bundle_bytes: None,
            bundle_sha256: None,
            reason: None,
            message: None,
            worktree_path: Some(wt_display),
        });
    }

    let bundle_path = checkouts.return_bundle_path(child_id, turn_id);
    let bundle_dir = bundle_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut have_list = have.to_vec();
    if !have_list.iter().any(|c| c == start_commit) {
        have_list.push(start_commit.to_owned());
    }
    let bundled = match bundle(git, &snap, &tag, &have_list, &bundle_dir).await {
        Ok(Some(artifact)) => artifact,
        Ok(None) => {
            return Ok(RemoteAgentSnapshotResult {
                status: RemoteSnapshotStatus::NoChanges,
                commit: Some(snap.commit),
                dirty: snap.dirty,
                changed_files,
                bundle_bytes: None,
                bundle_sha256: None,
                reason: None,
                message: None,
                worktree_path: Some(wt_display),
            });
        }
        Err(error) => {
            return Ok(refused(
                error.reason.unwrap_or_else(|| "bundle_failed".to_owned()),
                format!("{}; changes remain in {wt_display}", error.message),
                wt_display,
            ));
        }
    };

    if bundled.bytes > JOB_BUNDLE_BYTES {
        let rm = bundled.path.clone();
        let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm)).await;
        return Ok(refused(
            "bundle_too_large".to_owned(),
            format!(
                "return bundle exceeds job_bundle_bytes={} ({} bytes); changes remain in {wt_display}",
                JOB_BUNDLE_BYTES, bundled.bytes
            ),
            wt_display,
        ));
    }

    let src = bundled.path.clone();
    let dst = bundle_path.clone();
    tokio::task::spawn_blocking(move || {
        if src != dst {
            fs::rename(&src, &dst)
        } else {
            Ok(())
        }
    })
    .await
    .map_err(|e| BackendError::new(ErrorCode::Internal, format!("bundle move task failed: {e}")))?
    .map_err(|e| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot save return bundle: {e}"),
        )
    })?;

    Ok(RemoteAgentSnapshotResult {
        status: RemoteSnapshotStatus::Ready,
        commit: Some(snap.commit),
        dirty: snap.dirty,
        changed_files,
        bundle_bytes: Some(bundled.bytes),
        bundle_sha256: Some(bundled.sha256),
        reason: None,
        message: None,
        worktree_path: Some(wt_display),
    })
}

async fn scan_commits_since_start(
    git: &GitRunner,
    worktree_path: &Path,
    start_commit: &str,
    end_commit: &str,
    local_files: &BTreeSet<String>,
) -> Result<Option<(String, String)>, BackendError> {
    let range = format!("{start_commit}..{end_commit}");
    let rev_out = git
        .output(worktree_path, &["rev-list", &range], git.options())
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if rev_out.code != Some(0) {
        return Ok(Some((
            "rev_list_failed".to_owned(),
            format!(
                "cannot inspect commit range {range}: {}",
                String::from_utf8_lossy(&rev_out.stderr).trim()
            ),
        )));
    }
    let commits: Vec<String> = String::from_utf8_lossy(&rev_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();

    let mut refused_secrets = BTreeSet::new();
    let mut refused_local = BTreeSet::new();

    for sha in commits {
        let out = git
            .output(
                worktree_path,
                &[
                    "diff-tree",
                    "-m",
                    "--no-commit-id",
                    "--name-status",
                    "-r",
                    "-z",
                    &sha,
                ],
                git.options(),
            )
            .await
            .map_err(|e| git_err(GitError::Command(e)))?;
        if out.code != Some(0) {
            return Ok(Some((
                "diff_tree_failed".to_owned(),
                format!(
                    "cannot inspect commit {sha} for secrets: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            )));
        }
        let mut parts = out.stdout.split(|b| *b == 0);
        while let Some(status_bytes) = parts.next() {
            if status_bytes.is_empty() {
                continue;
            }
            let status = String::from_utf8_lossy(status_bytes);
            let Some(path_bytes) = parts.next() else {
                break;
            };
            let path = if status.starts_with('R') || status.starts_with('C') {
                let Some(dest_bytes) = parts.next() else {
                    break;
                };
                String::from_utf8_lossy(dest_bytes).into_owned()
            } else {
                if status.starts_with('D') {
                    continue;
                }
                String::from_utf8_lossy(path_bytes).into_owned()
            };
            if path.is_empty() {
                continue;
            }
            if is_secret_path(Path::new(&path)) {
                refused_secrets.insert(path.clone());
            }
            if local_files.contains(&path) {
                refused_local.insert(path);
            }
        }
    }

    if !refused_secrets.is_empty() {
        let list: Vec<String> = refused_secrets.into_iter().collect();
        return Ok(Some((
            "secret_file_refused".to_owned(),
            format!(
                "refusing to return changes because a commit since start contains secret file(s): {}",
                list.join(", ")
            ),
        )));
    }
    if !refused_local.is_empty() {
        let list: Vec<String> = refused_local.into_iter().collect();
        return Ok(Some((
            "local_file_refused".to_owned(),
            format!(
                "refusing to return changes because a commit since start contains machine-local file(s): {}",
                list.join(", ")
            ),
        )));
    }
    Ok(None)
}

pub async fn choose_return_branch(
    git: &GitRunner,
    repo_dir: &Path,
    machine_name: &str,
    child_id: &str,
    existing_branch: Option<&str>,
    existing_tip: Option<&str>,
    pending_branch: Option<&str>,
    target_commit: &str,
) -> Result<(String, Option<String>), BackendError> {
    let checked_out = checked_out_branches(git, repo_dir).await?;
    if let Some(pending) = pending_branch
        && !pending.is_empty()
        && !checked_out.contains(pending)
    {
        let current_tip = read_branch_tip(git, repo_dir, pending).await?;
        if current_tip.is_none()
            || current_tip.as_deref() == existing_tip
            || current_tip.as_deref() == Some(target_commit)
        {
            return Ok((pending.to_owned(), current_tip));
        }
    }
    let base = format!(
        "mc/{}/{}",
        sanitize_branch_segment(machine_name),
        short_id(child_id)
    );
    let candidate = existing_branch.unwrap_or(&base);
    if !checked_out.contains(candidate) {
        let current_tip = read_branch_tip(git, repo_dir, candidate).await?;
        if current_tip.is_none()
            || current_tip.as_deref() == existing_tip
            || current_tip.as_deref() == Some(target_commit)
        {
            return Ok((candidate.to_owned(), current_tip));
        }
    }
    for n in 2..=999_u32 {
        let numbered = format!("{base}-{n}");
        if checked_out.contains(&numbered) {
            continue;
        }
        if read_branch_tip(git, repo_dir, &numbered).await?.is_none() {
            return Ok((numbered, None));
        }
    }
    Err(BackendError::new(
        ErrorCode::Internal,
        format!("cannot allocate return branch name under {base}"),
    ))
}

pub async fn fetch_return_bundle_into_branch(
    git: &GitRunner,
    repo_dir: &Path,
    bundle_path: &Path,
    target_commit: &str,
    branch_name: &str,
    expected_old_tip: Option<&str>,
) -> Result<(), BackendError> {
    let tmp_ref = format!("refs/minicode/return-tmp/{}", Uuid::new_v4().simple());
    let bundle_str = bundle_path.to_string_lossy().into_owned();
    let fetch_spec = format!("+refs/*:{tmp_ref}/*");
    let fetch = git
        .output(
            repo_dir,
            &["fetch", "--no-tags", &bundle_str, &fetch_spec],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if fetch.code != Some(0) {
        cleanup_tmp_refs(git, repo_dir, &tmp_ref).await;
        return Err(BackendError::new(
            ErrorCode::Internal,
            format!(
                "git fetch return bundle failed: {}",
                String::from_utf8_lossy(&fetch.stderr).trim()
            ),
        ));
    }
    let check = git
        .output(repo_dir, &["cat-file", "-t", target_commit], git.options())
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if check.code != Some(0) || String::from_utf8_lossy(&check.stdout).trim() != "commit" {
        cleanup_tmp_refs(git, repo_dir, &tmp_ref).await;
        return Err(BackendError::new(
            ErrorCode::Internal,
            format!("return bundle did not contain expected commit {target_commit}"),
        ));
    }
    let checked_out = checked_out_branches(git, repo_dir).await?;
    if checked_out.contains(branch_name) {
        cleanup_tmp_refs(git, repo_dir, &tmp_ref).await;
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!("return branch {branch_name} is currently checked out"),
        )
        .with_reason("branch_cas_mismatch"));
    }
    let target_ref = format!("refs/heads/{branch_name}");
    let old_val = expected_old_tip.unwrap_or("0000000000000000000000000000000000000000");
    let update = git
        .output(
            repo_dir,
            &["update-ref", &target_ref, target_commit, old_val],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    cleanup_tmp_refs(git, repo_dir, &tmp_ref).await;
    if update.code != Some(0) {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "git update-ref {target_ref} failed: {}",
                String::from_utf8_lossy(&update.stderr).trim()
            ),
        )
        .with_reason("branch_cas_mismatch"));
    }
    Ok(())
}

pub async fn update_branch_to_commit(
    git: &GitRunner,
    repo_dir: &Path,
    branch_name: &str,
    target_commit: &str,
    expected_old_tip: Option<&str>,
) -> Result<(), BackendError> {
    let checked_out = checked_out_branches(git, repo_dir).await?;
    if checked_out.contains(branch_name) {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!("return branch {branch_name} is currently checked out"),
        )
        .with_reason("branch_cas_mismatch"));
    }
    let target_ref = format!("refs/heads/{branch_name}");
    let old_val = expected_old_tip.unwrap_or("0000000000000000000000000000000000000000");
    let update = git
        .output(
            repo_dir,
            &["update-ref", &target_ref, target_commit, old_val],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if update.code != Some(0) {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "git update-ref {target_ref} failed: {}",
                String::from_utf8_lossy(&update.stderr).trim()
            ),
        )
        .with_reason("branch_cas_mismatch"));
    }
    Ok(())
}

pub async fn pin_origin_start_ref(
    git: &GitRunner,
    repo_root: &Path,
    child_id: &str,
    start_commit: &str,
) -> Result<(), BackendError> {
    let pin_ref = format!("refs/minicode/agents/{child_id}");
    git.checked(
        repo_root,
        &["update-ref", &pin_ref, start_commit],
        git.options(),
    )
    .await
    .map_err(git_err)?;
    Ok(())
}

pub async fn remove_origin_start_ref(git: &GitRunner, repo_root: &Path, child_id: &str) {
    let pin_ref = format!("refs/minicode/agents/{child_id}");
    let _ = git
        .output(repo_root, &["update-ref", "-d", &pin_ref], git.options())
        .await;
}

pub fn format_takeover_section(
    checkout_root: &str,
    start_commit: &str,
    dirty_start: bool,
    changed_files: u32,
    branch: Option<&str>,
    refused_reason: Option<&str>,
) -> String {
    if let Some(reason) = refused_reason {
        return format!("Changes not returned: {reason}");
    }
    if changed_files == 0 {
        return format!(
            "Changes: 0 files changed (start commit {start_commit}; no branch created)."
        );
    }
    let branch_name = branch.unwrap_or("unknown");
    let start_short = &start_commit[..start_commit.len().min(12)];
    let root_arg = shell_quote(checkout_root);
    if dirty_start {
        format!(
            "Changes: {changed_files} file(s) on branch `{branch_name}` (start commit {start_short}, dirty start).\n\
             Take over with: `git -C {root_arg} diff --binary {start_commit}..{branch_name} | git -C {root_arg} apply`"
        )
    } else {
        format!(
            "Changes: {changed_files} file(s) on branch `{branch_name}` (start commit {start_short}).\n\
             Take over with: `git -C {root_arg} merge {branch_name}` or `git -C {root_arg} cherry-pick {start_commit}..{branch_name}`"
        )
    }
}

fn shell_quote(path: &str) -> String {
    if !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':'))
    {
        return path.to_owned();
    }
    format!("'{}'", path.replace('\'', "'\\''"))
}

pub fn format_no_change_section(
    start_commit: &str,
    existing_branch: Option<&str>,
    reverted_to_start: bool,
) -> String {
    let start_short = &start_commit[..start_commit.len().min(12)];
    match (existing_branch, reverted_to_start) {
        (Some(branch), true) => format!(
            "Changes: all earlier changes were reverted; branch `{branch}` updated to start commit {start_short}."
        ),
        (Some(branch), false) => {
            format!("Changes: no new changes; branch `{branch}` is unchanged.")
        }
        (None, _) => {
            format!("Changes: 0 files changed (start commit {start_commit}; no branch created).")
        }
    }
}

pub fn sanitize_branch_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "remote".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn short_id(id: &str) -> String {
    let alnum: Vec<char> = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let start = alnum.len().saturating_sub(12);
    alnum[start..].iter().collect()
}

async fn checked_out_branches(
    git: &GitRunner,
    repo_root: &Path,
) -> Result<BTreeSet<String>, BackendError> {
    let out = git
        .output(
            repo_root,
            &["worktree", "list", "--porcelain"],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    let mut set = BTreeSet::new();
    if out.code != Some(0) {
        return Ok(set);
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            set.insert(branch.trim().to_owned());
        }
    }
    Ok(set)
}

async fn read_branch_tip(
    git: &GitRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<Option<String>, BackendError> {
    let ref_name = format!("refs/heads/{branch}");
    let out = git
        .output(
            repo_root,
            &["rev-parse", "--verify", "--quiet", &ref_name],
            git.options(),
        )
        .await
        .map_err(|e| git_err(GitError::Command(e)))?;
    if out.code == Some(0) {
        let tip = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !tip.is_empty() {
            return Ok(Some(tip));
        }
    }
    Ok(None)
}

async fn cleanup_tmp_refs(git: &GitRunner, repo_root: &Path, prefix: &str) {
    let out = git
        .output(
            repo_root,
            &["for-each-ref", "--format=%(refname)", prefix],
            git.options(),
        )
        .await;
    if let Ok(out) = out
        && out.code == Some(0)
    {
        for ref_name in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = ref_name.trim();
            if !trimmed.is_empty() {
                let _ = git
                    .output(repo_root, &["update-ref", "-d", trimmed], git.options())
                    .await;
            }
        }
    }
}

fn refused(reason: String, message: String, worktree_path: String) -> RemoteAgentSnapshotResult {
    RemoteAgentSnapshotResult {
        status: RemoteSnapshotStatus::Refused,
        commit: None,
        dirty: false,
        changed_files: 0,
        bundle_bytes: None,
        bundle_sha256: None,
        reason: Some(reason),
        message: Some(message),
        worktree_path: Some(worktree_path),
    }
}

fn git_err(error: GitError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("git return error: {error}"))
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

    use super::{
        format_no_change_section, format_takeover_section, short_id, snapshot_and_validate_turn,
    };
    use crate::checkouts::CheckoutManager;

    fn test_git() -> GitRunner {
        let mut env = EnvMap::default();
        if let Some(path) = std::env::var_os("PATH") {
            env.0.insert("PATH".into(), path);
        }
        let login = Arc::new(LoginEnvironment::fixed(env, true));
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
    fn takeover_command_uses_git_c_root_for_dirty_and_clean_starts() {
        let dirty = format_takeover_section(
            "/work/my repo",
            "abcdef1234567890",
            true,
            3,
            Some("mc/box/12345678"),
            None,
        );
        assert!(dirty.contains(
            "git -C '/work/my repo' diff --binary abcdef1234567890..mc/box/12345678 | git -C '/work/my repo' apply"
        ));
        assert!(!dirty.contains("git -C '/work/my repo' merge"));

        let clean = format_takeover_section(
            "/work/repo",
            "abcdef1234567890",
            false,
            2,
            Some("mc/box/12345678"),
            None,
        );
        assert!(clean.contains("git -C /work/repo merge mc/box/12345678"));
        assert!(clean.contains("git -C /work/repo cherry-pick abcdef1234567890..mc/box/12345678"));

        let none = format_takeover_section("/work/repo", "abcdef1234567890", true, 0, None, None);
        assert!(none.contains("0 files changed"));
        assert!(!none.contains("mc/"));

        let unchanged =
            format_no_change_section("abcdef1234567890", Some("mc/box/12345678"), false);
        assert!(unchanged.contains("unchanged"));
        assert!(unchanged.contains("mc/box/12345678"));

        let reverted = format_no_change_section("abcdef1234567890", Some("mc/box/12345678"), true);
        assert!(reverted.contains("reverted"));
        assert!(reverted.contains("mc/box/12345678"));
    }

    #[test]
    fn short_id_uses_random_tail_so_same_millisecond_uuids_differ() {
        let a = "0195a0bc-def0-7000-8000-111122223333";
        let b = "0195a0bc-def0-7000-8000-aaaabbbbcccc";
        assert_ne!(short_id(a), short_id(b));
        assert_eq!(short_id(a), "111122223333");
        assert_eq!(short_id(b), "aaaabbbbcccc");

        let live_a = uuid::Uuid::now_v7().to_string();
        let live_b = uuid::Uuid::now_v7().to_string();
        assert_ne!(short_id(&live_a), short_id(&live_b));
    }

    #[tokio::test]
    async fn snapshot_refuses_secret_introduced_in_merge_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let git = test_git();
        let mgr = CheckoutManager::new(tmp.path().to_path_buf(), git.clone());
        let repo = mgr.ensure_repo("ws-merge", None).await.unwrap();
        fs::write(repo.join("a.txt"), "base\n").unwrap();
        run_git(&repo, &["add", "a.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "base"]);
        let start = run_git(&repo, &["rev-parse", "HEAD"]);

        let (_repo, wt) = mgr
            .prepare_worktree("ws-merge", None, 0, "mc/merge-test", &start)
            .await
            .unwrap();
        run_git(&wt, &["checkout", "-q", "-b", "side"]);
        fs::write(wt.join("side.txt"), "side\n").unwrap();
        run_git(&wt, &["add", "side.txt"]);
        run_git(&wt, &["commit", "-q", "-m", "side"]);

        run_git(&wt, &["checkout", "-q", "mc/merge-test"]);
        fs::write(wt.join("main.txt"), "main\n").unwrap();
        run_git(&wt, &["add", "main.txt"]);
        run_git(&wt, &["commit", "-q", "-m", "main"]);

        run_git(&wt, &["merge", "--no-ff", "--no-commit", "side"]);
        fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
        run_git(&wt, &["add", ".env"]);
        run_git(&wt, &["commit", "-q", "-m", "merge with secret"]);

        let res = snapshot_and_validate_turn(
            &git,
            &mgr,
            "ws-merge",
            &wt,
            "child-merge",
            "t1",
            &start,
            std::slice::from_ref(&start),
        )
        .await
        .unwrap();
        assert_eq!(res.status, RemoteSnapshotStatus::Refused);
        assert_eq!(res.reason.as_deref(), Some("secret_file_refused"));
    }
}
