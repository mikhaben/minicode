use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::{GitError, GitRunner};
use tokio::sync::Mutex;

use crate::arguments::INCLUDES_DIR_NAME;
use crate::policy::{MIRROR_KEEP_COMMITS, REMOTE_DISK_MIN_FREE_BYTES, SOURCE_HAVE_LIMIT};
use crate::snapshot::job_ref_name;

#[derive(Clone)]
pub struct WorkspaceManager {
    jobs_dir: PathBuf,
    git: GitRunner,
    mirror_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl WorkspaceManager {
    pub fn new(data_dir: &Path, git: GitRunner) -> WorkspaceManager {
        WorkspaceManager {
            jobs_dir: data_dir.join("jobs"),
            git,
            mirror_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn jobs_dir(&self) -> &Path {
        &self.jobs_dir
    }

    pub fn mirror_dir(&self, workspace_key: &str) -> PathBuf {
        self.jobs_dir
            .join("repos")
            .join(format!("{workspace_key}.git"))
    }

    pub fn workspace_dir(&self, workspace_key: &str, slot: u32) -> PathBuf {
        self.jobs_dir
            .join("workspaces")
            .join(workspace_key)
            .join(slot.to_string())
    }

    pub fn local_files_dir(&self, workspace_key: &str) -> PathBuf {
        self.jobs_dir.join("local-files").join(workspace_key)
    }

    pub fn upload_dir(&self, job_id: &str) -> PathBuf {
        self.jobs_dir.join("uploads").join(job_id)
    }

    pub fn files_dir(&self, job_id: &str) -> PathBuf {
        self.jobs_dir.join("files").join(job_id)
    }

    pub fn log_dir(&self, job_id: &str) -> PathBuf {
        self.jobs_dir.join("logs").join(job_id)
    }

    pub fn tmp_dir(&self, job_id: &str) -> PathBuf {
        self.jobs_dir.join("tmp").join(job_id)
    }

    pub fn validate_key(workspace_key: &str) -> Result<(), BackendError> {
        let ok = !workspace_key.is_empty()
            && workspace_key.len() <= 64
            && workspace_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid workspaceKey {workspace_key:?}"),
            ));
        }
        Ok(())
    }

    async fn mirror_lock(&self, workspace_key: &str) -> Arc<Mutex<()>> {
        let mut map = self.mirror_locks.lock().await;
        Arc::clone(
            map.entry(workspace_key.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    async fn ensure_mirror(&self, workspace_key: &str) -> Result<PathBuf, BackendError> {
        Self::validate_key(workspace_key)?;
        let mirror = self.mirror_dir(workspace_key);
        let valid_repo = mirror.join("HEAD").is_file() && mirror.join("objects").is_dir();
        if mirror.exists() && !valid_repo {
            let _ = fs::remove_dir_all(&mirror);
        }
        if !mirror.exists() {
            fs::create_dir_all(&mirror).map_err(io_failed)?;
            self.git
                .checked(&mirror, &["init", "--bare", "-q"], self.git.options())
                .await
                .map_err(git_failed)?;
        }
        Ok(mirror)
    }

    pub async fn source_have(&self, workspace_key: &str) -> Result<Vec<String>, BackendError> {
        Self::validate_key(workspace_key)?;
        let mirror = self.mirror_dir(workspace_key);
        if !mirror.exists() {
            return Ok(Vec::new());
        }
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let output = self
            .git
            .checked(
                &mirror,
                &[
                    "for-each-ref",
                    "--sort=-committerdate",
                    "--format=%(objectname)",
                    &format!("--count={SOURCE_HAVE_LIMIT}"),
                    "refs/minicode/jobs",
                    "refs/minicode/keep",
                ],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?;
        let mut seen = HashSet::new();
        let mut commits = Vec::new();
        for line in output.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(line.to_owned()) {
                commits.push(line.to_owned());
            }
        }
        Ok(commits)
    }

    pub async fn has_commit(
        &self,
        workspace_key: &str,
        commit: &str,
    ) -> Result<bool, BackendError> {
        Self::validate_key(workspace_key)?;
        let mirror = self.mirror_dir(workspace_key);
        if !mirror.exists() {
            return Ok(false);
        }
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let out = self
            .git
            .output(
                &mirror,
                &["cat-file", "-e", &format!("{commit}^{{commit}}")],
                self.git.options(),
            )
            .await
            .map_err(|error| git_failed(GitError::Command(error)))?;
        Ok(out.code == Some(0))
    }

    pub async fn import_bundle(
        &self,
        workspace_key: &str,
        job_id: &str,
        bundle_path: &Path,
        expected_commit: Option<&str>,
    ) -> Result<String, BackendError> {
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let mirror = self.ensure_mirror(workspace_key).await?;
        let ref_name = job_ref_name(job_id);
        let refspec = format!("{ref_name}:{ref_name}");
        let bundle_arg = bundle_path.to_string_lossy().into_owned();
        self.git
            .checked(
                &mirror,
                &["fetch", "-q", "--force", &bundle_arg, &refspec],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?;
        let resolved = self
            .git
            .checked(
                &mirror,
                &["rev-parse", "--verify", &ref_name],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?
            .trim()
            .to_owned();
        if let Some(expected) = expected_commit
            && resolved != expected
        {
            let _ = self
                .git
                .output(
                    &mirror,
                    &["update-ref", "-d", &ref_name],
                    self.git.options(),
                )
                .await;
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("bundle commit {resolved} does not match declared commit {expected}"),
            )
            .with_reason("bundle_commit_mismatch"));
        }
        Ok(resolved)
    }

    pub async fn pin_existing_commit(
        &self,
        workspace_key: &str,
        job_id: &str,
        commit: &str,
    ) -> Result<(), BackendError> {
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let mirror = self.ensure_mirror(workspace_key).await?;
        let ref_name = job_ref_name(job_id);
        self.git
            .checked(
                &mirror,
                &["update-ref", &ref_name, commit],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?;
        Ok(())
    }

    pub async fn unpin_and_prune(&self, workspace_key: &str, job_id: &str, commit: Option<&str>) {
        let Ok(()) = Self::validate_key(workspace_key) else {
            return;
        };
        let mirror = self.mirror_dir(workspace_key);
        if !mirror.exists() {
            return;
        }
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let job_ref = job_ref_name(job_id);
        if let Some(sha) = commit {
            let keep_ref = format!("refs/minicode/keep/{job_id}");
            let _ = self
                .git
                .output(&mirror, &["update-ref", &keep_ref, sha], self.git.options())
                .await;
        }
        let _ = self
            .git
            .output(&mirror, &["update-ref", "-d", &job_ref], self.git.options())
            .await;
        if let Ok(output) = self
            .git
            .checked(
                &mirror,
                &[
                    "for-each-ref",
                    "--sort=-committerdate",
                    "--format=%(refname)",
                    "refs/minicode/keep",
                ],
                self.git.options(),
            )
            .await
        {
            for old_ref in output
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .skip(MIRROR_KEEP_COMMITS)
            {
                let _ = self
                    .git
                    .output(&mirror, &["update-ref", "-d", old_ref], self.git.options())
                    .await;
            }
        }
    }

    pub async fn prepare_workspace(
        &self,
        workspace_key: &str,
        slot: u32,
        commit: &str,
        fresh: bool,
        include_archives: &[(String, PathBuf)],
    ) -> Result<PathBuf, BackendError> {
        let lock = self.mirror_lock(workspace_key).await;
        let _guard = lock.lock().await;
        let mirror = self.ensure_mirror(workspace_key).await?;
        let ws = self.workspace_dir(workspace_key, slot);
        let prepared = self
            .prepare_workspace_once(&mirror, &ws, workspace_key, commit, fresh, include_archives)
            .await;
        match prepared {
            Ok(path) => Ok(path),
            Err(first_err) => {
                let ws_rm = ws.clone();
                let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(ws_rm)).await;
                self.prepare_workspace_once(
                    &mirror,
                    &ws,
                    workspace_key,
                    commit,
                    fresh,
                    include_archives,
                )
                .await
                .map_err(|_| first_err)
            }
        }
    }

    async fn prepare_workspace_once(
        &self,
        mirror: &Path,
        ws: &Path,
        workspace_key: &str,
        commit: &str,
        fresh: bool,
        include_archives: &[(String, PathBuf)],
    ) -> Result<PathBuf, BackendError> {
        if !ws.join(".git").exists() {
            fs::create_dir_all(ws).map_err(io_failed)?;
            self.git
                .checked(ws, &["init", "-q"], self.git.options())
                .await
                .map_err(git_failed)?;
        }
        let mirror_arg = mirror.to_string_lossy().into_owned();
        self.git
            .checked(
                ws,
                &["fetch", "-q", "--force", &mirror_arg, commit],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?;
        self.git
            .checked(
                ws,
                &["checkout", "--force", "--detach", commit],
                self.git.options(),
            )
            .await
            .map_err(git_failed)?;
        let clean_flag = if fresh { "-ffdx" } else { "-fd" };
        self.git
            .checked(ws, &["clean", clean_flag], self.git.options())
            .await
            .map_err(git_failed)?;

        let ws_owned = ws.to_path_buf();
        let local_files = self.local_files_dir(workspace_key);
        let archives = include_archives.to_vec();
        tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
            ensure_exclude_entry(&ws_owned, &format!("{INCLUDES_DIR_NAME}/"))?;
            let includes_root = ws_owned.join(INCLUDES_DIR_NAME);
            if includes_root.exists() {
                let _ = fs::remove_dir_all(&includes_root);
            }
            for (name, archive_path) in &archives {
                let target = includes_root.join(name);
                fs::create_dir_all(&target).map_err(io_failed)?;
                extract_tar_safely(archive_path, &target)?;
            }
            if local_files.is_dir() {
                copy_dir_contents(&local_files, &ws_owned)?;
            }
            touch_marker(&ws_owned);
            Ok(())
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("workspace setup task failed: {error}"),
            )
        })??;
        Ok(ws.to_path_buf())
    }

    pub fn ensure_disk_space(
        &self,
        free_bytes: Option<u64>,
        already_reserved: u64,
        incoming_bytes: u64,
        busy_workspaces: &HashSet<PathBuf>,
        read_free: impl Fn() -> Option<u64>,
    ) -> Result<(), BackendError> {
        let needed = incoming_bytes
            .saturating_add(already_reserved)
            .saturating_add(REMOTE_DISK_MIN_FREE_BYTES);
        let Some(mut free) = free_bytes else {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "cannot read runner free disk space; refusing upload needing {needed} bytes"
                ),
            )
            .with_reason("runner_disk_low"));
        };
        if free >= needed {
            return Ok(());
        }
        let mut idle = self.list_idle_workspaces(busy_workspaces);
        idle.sort_by_key(|(_, mtime)| *mtime);
        for (path, _) in idle {
            let _ = fs::remove_dir_all(&path);
            if let Some(updated) = read_free() {
                free = updated;
                if free >= needed {
                    return Ok(());
                }
            }
        }
        Err(BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "runner disk space too low: {free} bytes free, need {needed} bytes (including reserve)"
            ),
        )
        .with_reason("runner_disk_low"))
    }

    fn list_idle_workspaces(&self, busy: &HashSet<PathBuf>) -> Vec<(PathBuf, SystemTime)> {
        let root = self.jobs_dir.join("workspaces");
        let Ok(keys) = fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut idle = Vec::new();
        for key_entry in keys.flatten() {
            let Ok(slots) = fs::read_dir(key_entry.path()) else {
                continue;
            };
            for slot_entry in slots.flatten() {
                let path = slot_entry.path();
                if !path.is_dir() || busy.contains(&path) {
                    continue;
                }
                let mtime = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                idle.push((path, mtime));
            }
        }
        idle
    }
}

fn touch_marker(ws: &Path) {
    let marker = ws.join(".git/minicode-last-used");
    let _ = fs::write(&marker, b"1");
}

fn ensure_exclude_entry(ws: &Path, entry: &str) -> Result<(), BackendError> {
    let info_dir = ws.join(".git").join("info");
    fs::create_dir_all(&info_dir).map_err(io_failed)?;
    let exclude_path = info_dir.join("exclude");
    let existing = fs::read_to_string(&exclude_path).unwrap_or_default();
    if existing.lines().any(|line| line.trim() == entry) {
        return Ok(());
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(entry);
    updated.push('\n');
    fs::write(&exclude_path, updated).map_err(io_failed)
}

fn extract_tar_safely(archive_path: &Path, dest: &Path) -> Result<(), BackendError> {
    let file = File::open(archive_path).map_err(io_failed)?;
    let mut archive = tar::Archive::new(file);
    let entries = archive.entries().map_err(io_failed)?;
    for entry in entries {
        let mut entry = entry.map_err(io_failed)?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "refusing link inside included archive",
            )
            .with_reason("include_symlink_refused"));
        }
        let rel = entry.path().map_err(io_failed)?.into_owned();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "refusing path escape inside included archive",
            ));
        }
        let out_path = dest.join(&rel);
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path).map_err(io_failed)?;
        } else if entry_type.is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(io_failed)?;
            }
            entry.unpack(&out_path).map_err(io_failed)?;
        }
    }
    Ok(())
}

fn copy_dir_contents(src: &Path, dst: &Path) -> Result<(), BackendError> {
    let entries = fs::read_dir(src).map_err(io_failed)?;
    for entry in entries {
        let entry = entry.map_err(io_failed)?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(io_failed)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            fs::create_dir_all(&target).map_err(io_failed)?;
            copy_dir_contents(&path, &target)?;
        } else if meta.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(io_failed)?;
            }
            fs::copy(&path, &target).map_err(io_failed)?;
        }
    }
    Ok(())
}

fn git_failed(error: GitError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner git error: {error}"))
}

fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("workspace I/O error: {error}"))
}
