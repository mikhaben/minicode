mod gate;
mod others;
mod undo;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::CheckpointError;
use super::store::{Manifest, Source, State, Storage, repo_path, sha256, validate_id, worktree};
use crate::error::GitServiceError;
use crate::git::{ChangedPath, GitService, output_limit};
use minicode_harness::api::{CallEnd, EditReceipt, GateCall};
use minicode_kernel::error::BackendError;
use minicode_platform::fs::paths::{canonical_path, expand_home, resolve_abs, text};
use minicode_platform::process::command::{CommandError, CommandOutput, RunOptions};
use minicode_platform::process::within_deadline;
use minicode_protocol::checkpoints::{
    CaptureState, CheckpointFile, CheckpointFileDiff, CheckpointSegment, CheckpointStatus,
    FileSource, UndoBlock,
};
use minicode_protocol::git::GitFileStatus;
use minicode_sessions::ports::{CheckpointChanged, CheckpointHooks};
use others::foreign;
mod status_files;
use self::status_files::*;

pub(crate) const GIT_CEILING: Duration = Duration::from_secs(15);

const CHANGES: usize = 1024;

const MAX_PATHSPEC_BYTES: usize = 256 * 1024;

static GATES: LazyLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

fn folder_gates(folders: &[PathBuf]) -> Vec<Arc<tokio::sync::Mutex<()>>> {
    let folders: Vec<_> = folders.iter().map(|path| canonical_path(path)).collect();
    let mut gates = GATES.lock().unwrap_or_else(PoisonError::into_inner);
    gates.retain(|_, gate| gate.strong_count() > 0);
    let mut keys: BTreeSet<_> = folders.iter().cloned().collect();
    for path in gates.keys() {
        if folders
            .iter()
            .any(|folder| path.starts_with(folder) || folder.starts_with(path))
        {
            keys.insert(path.clone());
        }
    }
    keys.into_iter()
        .map(|key| {
            let gate = gates
                .get(&key)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())));
            gates.insert(key, Arc::downgrade(&gate));
            gate
        })
        .collect()
}

pub(crate) fn resolve_cwd(cwd: &str, home: &Path) -> Result<PathBuf, CheckpointError> {
    if cwd.is_empty() || cwd == "~" {
        return Err(CheckpointError::InvalidCwd("cwd is required".to_owned()));
    }
    let resolved = resolve_abs(cwd, home);
    if !resolved.is_absolute() {
        return Err(CheckpointError::InvalidCwd(format!(
            "{cwd} is not an absolute path"
        )));
    }
    Ok(resolved)
}

fn project_root(cwd: &str, home: &Path) -> Result<PathBuf, CheckpointError> {
    let root = resolve_cwd(cwd, home)?;
    match std::fs::metadata(&root) {
        Ok(meta) if meta.is_dir() => Ok(canonical_path(&root)),
        Ok(_) => Err(CheckpointError::InvalidCwd(format!(
            "{}: Not a directory",
            root.display()
        ))),
        Err(error) => Err(CheckpointError::InvalidCwd(format!(
            "{}: {error}",
            root.display()
        ))),
    }
}

fn relative_in(root: &Path, value: &str, home: &Path) -> Option<String> {
    let expanded = expand_home(value, home);
    let relative = if expanded.is_absolute() {
        let mut parent = expanded.parent()?;
        let mut missing = Vec::new();
        let resolved = loop {
            match std::fs::canonicalize(parent) {
                Ok(mut resolved) => {
                    for part in missing.into_iter().rev() {
                        resolved.push(part);
                    }
                    resolved.push(expanded.file_name()?);
                    break resolved;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(parent.file_name()?);
                    parent = parent.parent()?;
                }
                Err(_) => return None,
            }
        };
        let rest = resolved.strip_prefix(root).ok()?.to_owned();
        rest.to_str()?.to_owned()
    } else {
        expanded.to_str()?.to_owned()
    };
    repo_path(&relative).ok()
}

fn paths_in(root: &Path, input: &[String], home: &Path) -> Vec<String> {
    let mut seen = HashSet::new();
    input
        .iter()
        .filter_map(|value| relative_in(root, value, home))
        .filter(|relative| seen.insert(relative.clone()))
        .collect()
}

fn matching(
    storage: &Storage,
    id: &str,
    cwd: &str,
    home: &Path,
) -> Result<Option<Manifest>, CheckpointError> {
    let Some(manifest) = storage.read(id)? else {
        return Ok(None);
    };
    let same = match (project_root(&manifest.cwd, home), project_root(cwd, home)) {
        (Ok(recorded), Ok(asked)) => recorded == asked,
        _ => false,
    };
    Ok(same.then_some(manifest))
}

fn corrupt_original(relative: &str) -> CheckpointError {
    CheckpointError::Corrupt(format!(
        "Checkpoint holds no state before the session's edit of {relative}"
    ))
}

pub(crate) fn no_checkpoint() -> CheckpointError {
    refused("no_checkpoint", "Session changes are no longer available")
}

fn refused(reason: &'static str, message: impl Into<String>) -> CheckpointError {
    CheckpointError::Refused {
        reason,
        message: message.into(),
    }
}

struct GitView {
    dirty: HashMap<String, ChangedPath>,
    in_head: HashSet<String>,
    head_available: HashSet<String>,
}

struct RepositoryCandidate {
    project_relative: String,
    absolute: PathBuf,
    root: PathBuf,
}

struct GitPath {
    project_relative: String,
    repo_relative: String,
}

struct Inner {
    storage: Storage,
    git: GitService,
    home: PathBuf,
    user_umask: u32,
    changes: broadcast::Sender<CheckpointChanged>,
}

#[derive(Clone)]
pub struct CheckpointService {
    inner: Arc<Inner>,
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CheckpointError> + Send + 'static,
) -> Result<T, CheckpointError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| CheckpointError::Stopped(error.to_string()))?
}

pub fn expire_recovery(data_dir: &Path) {
    undo::expire(data_dir);
}

impl CheckpointService {
    pub fn new(data_dir: &Path, git: GitService, home: PathBuf) -> CheckpointService {
        undo::recover(data_dir);
        let storage = Storage::new(data_dir);
        let user_umask = git.runner.options().user_umask;
        let (changes, _) = broadcast::channel(CHANGES);
        CheckpointService {
            inner: Arc::new(Inner {
                storage,
                git,
                home,
                user_umask,
                changes,
            }),
        }
    }

    pub fn root(&self) -> &Path {
        self.inner.storage.root()
    }

    pub fn changes(&self) -> broadcast::Receiver<CheckpointChanged> {
        self.inner.changes.subscribe()
    }

    async fn run<T, F, Fut>(
        &self,
        id: &str,
        mut folders: Vec<PathBuf>,
        changed: Option<Option<PathBuf>>,
        operation: F,
    ) -> Result<T, CheckpointError>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Inner>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, CheckpointError>> + Send + 'static,
    {
        validate_id(id)?;
        folders.sort();
        folders.dedup();
        let inner = Arc::clone(&self.inner);
        let session_id = id.to_owned();
        tokio::spawn(async move {
            let gates = folder_gates(&folders);
            let result = {
                let mut held = Vec::with_capacity(gates.len());
                for gate in gates {
                    held.push(gate.lock_owned().await);
                }
                operation(Arc::clone(&inner)).await
            };
            if result.is_ok()
                && let Some(cwd) = changed
            {
                let _ = inner.changes.send(CheckpointChanged { session_id, cwd });
            }
            result
        })
        .await
        .map_err(|error| CheckpointError::Stopped(error.to_string()))?
    }

    fn resolved(&self, cwd: &str) -> Option<PathBuf> {
        resolve_cwd(cwd, &self.inner.home).ok()
    }

    fn folder(&self, cwd: &str) -> PathBuf {
        self.resolved(cwd)
            .unwrap_or_else(|| self.inner.storage.root().to_owned())
    }

    pub async fn ensure(&self, id: &str, cwd: &Path) -> Result<Option<String>, CheckpointError> {
        let cwd = cwd.to_string_lossy().into_owned();
        let id_owned = id.to_owned();
        self.run(id, vec![self.folder(&cwd)], None, move |inner| async move {
            inner.turn_start(&id_owned, &cwd).await
        })
        .await
    }

    pub async fn settle(
        &self,
        id: &str,
        cwd: &Path,
        edited: Vec<String>,
    ) -> Result<Option<String>, CheckpointError> {
        let cwd = cwd.to_string_lossy().into_owned();
        let resolved = self.resolved(&cwd);
        let id_owned = id.to_owned();
        self.run(
            id,
            vec![self.folder(&cwd)],
            Some(resolved),
            move |inner| async move { inner.settle(&id_owned, &cwd, edited).await },
        )
        .await
    }

    async fn gated<F, Fut>(
        &self,
        id: &str,
        cwd: &Path,
        changed: bool,
        operation: F,
    ) -> Result<(), CheckpointError>
    where
        F: FnOnce(Arc<Inner>, String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), CheckpointError>> + Send + 'static,
    {
        validate_id(id)?;
        let cwd = cwd.to_string_lossy().into_owned();
        let resolved = self.resolved(&cwd);
        let inner = Arc::clone(&self.inner);
        let session_id = id.to_owned();
        tokio::spawn(async move {
            let result = operation(Arc::clone(&inner), cwd).await;
            if result.is_ok() && changed {
                let _ = inner.changes.send(CheckpointChanged {
                    session_id,
                    cwd: resolved,
                });
            }
            result
        })
        .await
        .map_err(|error| CheckpointError::Stopped(error.to_string()))?
    }

    pub async fn gate_before(
        &self,
        id: &str,
        cwd: &Path,
        call: GateCall,
    ) -> Result<(), CheckpointError> {
        let id_owned = id.to_owned();
        self.gated(id, cwd, false, move |inner, cwd| async move {
            inner.gate_before(&id_owned, &cwd, call).await
        })
        .await
    }

    pub async fn gate_granted(
        &self,
        id: &str,
        cwd: &Path,
        call_id: &str,
    ) -> Result<(), CheckpointError> {
        let (id_owned, call_id) = (id.to_owned(), call_id.to_owned());
        self.gated(id, cwd, false, move |inner, cwd| async move {
            inner.gate_granted(&id_owned, &cwd, &call_id).await
        })
        .await
    }

    pub async fn gate_after(
        &self,
        id: &str,
        cwd: &Path,
        call_id: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), CheckpointError> {
        let (id_owned, call_id) = (id.to_owned(), call_id.to_owned());
        self.gated(id, cwd, true, move |inner, cwd| async move {
            inner.gate_after(&id_owned, &cwd, &call_id, receipts).await
        })
        .await
    }

    pub async fn gate_closed(
        &self,
        id: &str,
        cwd: &Path,
        call_id: &str,
        end: CallEnd,
    ) -> Result<(), CheckpointError> {
        let (id_owned, call_id) = (id.to_owned(), call_id.to_owned());
        self.gated(id, cwd, true, move |inner, cwd| async move {
            inner.gate_closed(&id_owned, &cwd, &call_id, end).await
        })
        .await
    }

    pub async fn gate_receipts(
        &self,
        id: &str,
        cwd: &Path,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), CheckpointError> {
        let id_owned = id.to_owned();
        self.gated(id, cwd, true, move |inner, cwd| async move {
            inner.gate_receipts(&id_owned, &cwd, receipts).await
        })
        .await
    }

    pub async fn ids(&self) -> Result<Vec<String>, CheckpointError> {
        let storage = self.inner.storage.clone();
        blocking(move || storage.ids()).await
    }

    pub async fn status(&self, id: &str, cwd: &str) -> Result<CheckpointStatus, CheckpointError> {
        let (cwd, id_owned) = (cwd.to_owned(), id.to_owned());
        self.run(id, vec![self.folder(&cwd)], None, move |inner| async move {
            inner.status(&id_owned, &cwd).await
        })
        .await
    }

    pub async fn file_diff(
        &self,
        id: &str,
        cwd: &str,
        relative: &str,
    ) -> Result<CheckpointFileDiff, CheckpointError> {
        let (cwd, relative, id_owned) = (cwd.to_owned(), relative.to_owned(), id.to_owned());
        self.run(id, vec![self.folder(&cwd)], None, move |inner| async move {
            inner.file_diff(&id_owned, &cwd, &relative).await
        })
        .await
    }

    pub async fn keep(
        &self,
        id: &str,
        cwd: &str,
        relative: Option<&str>,
        expected: Option<&str>,
    ) -> Result<CheckpointStatus, CheckpointError> {
        let resolved = self.resolved(cwd);
        let (cwd, relative, id_owned, expected) = (
            cwd.to_owned(),
            relative.map(str::to_owned),
            id.to_owned(),
            expected.map(str::to_owned),
        );
        self.run(
            id,
            vec![self.folder(&cwd)],
            Some(resolved),
            move |inner| async move {
                inner
                    .keep(&id_owned, &cwd, relative.as_deref(), expected.as_deref())
                    .await
            },
        )
        .await
    }

    pub async fn undo(
        &self,
        id: &str,
        cwd: &str,
        relative: Option<&str>,
        expected: Option<&str>,
    ) -> Result<CheckpointStatus, CheckpointError> {
        let resolved = self.resolved(cwd);
        let (cwd, relative, id_owned, expected) = (
            cwd.to_owned(),
            relative.map(str::to_owned),
            id.to_owned(),
            expected.map(str::to_owned),
        );
        self.run(
            id,
            vec![self.folder(&cwd)],
            Some(resolved),
            move |inner| async move {
                inner
                    .undo(&id_owned, &cwd, relative.as_deref(), expected.as_deref())
                    .await
            },
        )
        .await
    }

    pub async fn forget(&self, id: &str) -> Result<(), CheckpointError> {
        validate_id(id)?;
        let (storage, id_owned) = (self.inner.storage.clone(), id.to_owned());
        let recorded = blocking(move || storage.read(&id_owned)).await;
        let folder = match recorded {
            Ok(Some(manifest)) => self.folder(&manifest.cwd),
            Ok(None) | Err(_) => self.inner.storage.root().to_owned(),
        };
        let id_owned = id.to_owned();
        self.run(id, vec![folder], Some(None), move |inner| async move {
            let lane = gate::lane(&id_owned);
            let _held = lane.lock().await;
            let storage = inner.storage.clone();
            blocking(move || storage.forget(&id_owned)).await
        })
        .await
    }
}

impl Inner {
    async fn git(
        &self,
        cwd: &Path,
        args: &[&str],
        input: Option<Vec<u8>>,
    ) -> Result<CommandOutput, CheckpointError> {
        let cancel = CancellationToken::new();
        let mut options: RunOptions = self.git.runner.options();
        options.input = input;
        options.cancel = cancel.clone();
        options
            .env
            .0
            .insert("GIT_LITERAL_PATHSPECS".into(), "1".into());
        let run = self.git.runner.output(cwd, args, options);
        match within_deadline(run, &cancel, GIT_CEILING).await {
            (Ok(output), _) if output.truncated => {
                Err(CheckpointError::Service(output_limit(output.stdout_bytes)))
            }
            (Ok(output), _) => Ok(output),
            (Err(CommandError::Cancelled), true) => Err(CheckpointError::GitTimeout {
                command: args.first().copied().unwrap_or("").to_owned(),
            }),
            (Err(error), _) => Err(CheckpointError::Service(error.into())),
        }
    }

    async fn repository_paths(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<BTreeMap<PathBuf, Vec<GitPath>>, CheckpointError> {
        let (root, paths, home) = (root.to_owned(), paths.to_vec(), self.home.clone());
        let candidates = blocking(move || {
            let mut roots = HashMap::<PathBuf, PathBuf>::new();
            let mut candidates = Vec::new();
            for project_relative in paths {
                let Some(relative) =
                    relative_in(&root, &text(&root.join(&project_relative)), &home)
                else {
                    continue;
                };
                let absolute = root.join(relative);
                let mut parent = absolute.parent().unwrap_or(&root).to_owned();
                let mut visited = Vec::new();
                let candidate = loop {
                    if let Some(candidate) = roots.get(&parent) {
                        break candidate.clone();
                    }
                    visited.push(parent.clone());
                    let marker = parent.join(".git");
                    let has_marker = match std::fs::symlink_metadata(&marker) {
                        Ok(_) => true,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                            ) =>
                        {
                            false
                        }
                        Err(source) => {
                            return Err(CheckpointError::Io {
                                op: "inspect",
                                path: marker,
                                source,
                            });
                        }
                    };
                    if has_marker || parent == root {
                        break parent;
                    }
                    parent.pop();
                };
                for parent in visited {
                    roots.insert(parent, candidate.clone());
                }
                candidates.push(RepositoryCandidate {
                    project_relative,
                    absolute,
                    root: candidate,
                });
            }
            Ok(candidates)
        })
        .await?;
        let mut owners = HashMap::new();
        let mut groups: BTreeMap<PathBuf, Vec<GitPath>> = BTreeMap::new();
        for candidate in candidates {
            let owner = if let Some(owner) = owners.get(&candidate.root) {
                owner
            } else {
                let output = self
                    .git(&candidate.root, &["rev-parse", "--show-toplevel"], None)
                    .await?;
                let owner = if output.code == Some(0) {
                    let printed = String::from_utf8_lossy(&output.stdout);
                    let path = PathBuf::from(printed.strip_suffix('\n').unwrap_or(&printed));
                    if !path.is_absolute() {
                        return Err(CheckpointError::Git(
                            "git returned an invalid worktree root".to_owned(),
                        ));
                    }
                    Some(path)
                } else {
                    None
                };
                owners.entry(candidate.root).or_insert(owner)
            };
            if let Some(owner) = owner {
                let repo_relative = candidate
                    .absolute
                    .strip_prefix(owner)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or(CheckpointError::InvalidPath)?;
                groups.entry(owner.clone()).or_default().push(GitPath {
                    project_relative: candidate.project_relative,
                    repo_relative: repo_path(repo_relative)?,
                });
            }
        }
        Ok(groups)
    }

    async fn in_head_at(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<HashSet<String>, CheckpointError> {
        let mut held = HashSet::new();
        if paths.is_empty() {
            return Ok(held);
        }
        let spec = |path: &str| format!("HEAD:{path}");
        let (lined, odd): (Vec<&String>, Vec<&String>) =
            paths.iter().partition(|path| !path.contains('\n'));
        if !lined.is_empty() {
            let mut input = Vec::new();
            for path in &lined {
                input.extend_from_slice(spec(path).as_bytes());
                input.push(b'\n');
            }
            let output = self
                .git(root, &["cat-file", "--batch-check"], Some(input))
                .await?;
            if output.truncated {
                return Err(CheckpointError::Git(
                    "git cat-file --batch-check printed more than it may".to_owned(),
                ));
            }
            if output.code == Some(0) {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let answers: Vec<&str> = stdout.lines().collect();
                if answers.len() != lined.len() {
                    return Err(CheckpointError::Git(format!(
                        "git cat-file --batch-check answered {} of {} paths",
                        answers.len(),
                        lined.len()
                    )));
                }
                for (path, answer) in lined.into_iter().zip(answers) {
                    if batch_answer(&spec(path), answer)? {
                        held.insert(path.clone());
                    }
                }
            }
        }
        for path in odd {
            let output = self
                .git(root, &["cat-file", "-e", &spec(path)], None)
                .await?;
            if output.code == Some(0) {
                held.insert(path.clone());
            }
        }
        Ok(held)
    }

    async fn changed_files(
        &self,
        root: &Path,
        paths: Option<&[String]>,
    ) -> Result<(Vec<ChangedPath>, bool, bool), CheckpointError> {
        let cancel = CancellationToken::new();
        let read = self.git.changed_paths(root, paths, &cancel);
        match within_deadline(read, &cancel, GIT_CEILING).await {
            (Ok(changed), _) => Ok(changed),
            (Err(GitServiceError::Command(CommandError::Cancelled)), true) => {
                Err(CheckpointError::GitTimeout {
                    command: "diff".to_owned(),
                })
            }
            (Err(error), _) => Err(CheckpointError::Service(error)),
        }
    }

    async fn matching(&self, id: &str, cwd: &str) -> Result<Option<Manifest>, CheckpointError> {
        let (storage, home) = (self.storage.clone(), self.home.clone());
        let (id, cwd) = (id.to_owned(), cwd.to_owned());
        blocking(move || matching(&storage, &id, &cwd, &home)).await
    }

    async fn project_root(&self, cwd: &str) -> Result<PathBuf, CheckpointError> {
        let (home, cwd) = (self.home.clone(), cwd.to_owned());
        blocking(move || project_root(&cwd, &home)).await
    }

    async fn write(&self, id: &str, manifest: Manifest) -> Result<Manifest, CheckpointError> {
        let (storage, id) = (self.storage.clone(), id.to_owned());
        blocking(move || storage.write(&id, &manifest).map(|()| manifest)).await
    }

    async fn status(&self, id: &str, cwd: &str) -> Result<CheckpointStatus, CheckpointError> {
        let Some(manifest) = self.matching(id, cwd).await? else {
            return Ok(CheckpointStatus::default());
        };
        self.status_of(id, cwd, &manifest).await
    }

    async fn status_of(
        &self,
        id: &str,
        cwd: &str,
        manifest: &Manifest,
    ) -> Result<CheckpointStatus, CheckpointError> {
        let root = self.project_root(cwd).await?;
        let reviewed: Vec<String> = manifest
            .touched
            .intersection(&manifest.prepared)
            .cloned()
            .collect();
        let mut view = GitView {
            dirty: HashMap::new(),
            in_head: HashSet::new(),
            head_available: HashSet::new(),
        };
        for (owner, paths) in self.repository_paths(&root, &reviewed).await? {
            let relative: Vec<_> = paths
                .iter()
                .map(|path| path.repo_relative.clone())
                .collect();
            let spec_bytes: usize = relative.iter().map(|path| path.len() + 1).sum();
            let spec = (spec_bytes <= MAX_PATHSPEC_BYTES).then_some(relative.as_slice());
            let (files, has_head, _) = self.changed_files(&owner, spec).await?;
            let files: HashMap<_, _> = files
                .into_iter()
                .map(|file| (file.relative.clone(), file))
                .collect();
            let unknown: Vec<_> = paths
                .iter()
                .filter(|path| {
                    !files.contains_key(&path.repo_relative)
                        && !manifest.tracked.contains(&path.project_relative)
                })
                .map(|path| path.repo_relative.clone())
                .collect();
            let held = self.in_head_at(&owner, &unknown).await?;
            for path in paths {
                if has_head {
                    view.head_available.insert(path.project_relative.clone());
                }
                if let Some(file) = files.get(&path.repo_relative) {
                    let mut file = file.clone();
                    file.relative = path.project_relative.clone();
                    view.dirty.insert(path.project_relative.clone(), file);
                }
                if held.contains(&path.repo_relative) {
                    view.in_head.insert(path.project_relative);
                }
            }
        }
        let (storage, home, id, cwd, manifest) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
            manifest.clone(),
        );
        blocking(move || status_files(&storage, &id, &cwd, &home, &root, &manifest, &view)).await
    }

    async fn file_diff(
        &self,
        id: &str,
        cwd: &str,
        input: &str,
    ) -> Result<CheckpointFileDiff, CheckpointError> {
        let Some(manifest) = self.matching(id, cwd).await? else {
            return Err(no_checkpoint());
        };
        let relative = repo_path(input)?;
        self.project_root(cwd).await?;
        if !manifest.touched.contains(&relative) || !manifest.prepared.contains(&relative) {
            return Err(refused(
                "not_changed",
                "This file was not changed by the session",
            ));
        }
        let (Some(before), Some(after)) = (
            manifest.before.get(&relative).cloned(),
            manifest.after.get(&relative).cloned(),
        ) else {
            return Err(refused(
                "snapshot_missing",
                "Session snapshots are unavailable",
            ));
        };
        let status = manifest
            .stats
            .get(&relative)
            .map_or(GitFileStatus::Modified, |stats| stats.status);
        let display_root = resolve_cwd(cwd, &self.home)?;
        let segments = manifest
            .segments
            .get(&relative)
            .filter(|segments| segments.len() > 1)
            .cloned();
        let (storage, id) = (self.storage.clone(), id.to_owned());
        blocking(move || {
            let before = storage.stored(&id, &relative, &before)?;
            let after = storage.stored(&id, &relative, &after)?;
            let segments = match segments {
                None => None,
                Some(segments) => {
                    let mut shown = Vec::with_capacity(segments.len());
                    for segment in &segments {
                        let original = storage.stored_cas(&id, &segment.before)?;
                        let current = storage.stored_cas(&id, &segment.after)?;
                        shown.push(CheckpointSegment {
                            original: String::from_utf8_lossy(original.bytes()).into_owned(),
                            current: String::from_utf8_lossy(current.bytes()).into_owned(),
                        });
                    }
                    Some(shown)
                }
            };
            let too_large = before.is_skipped() || after.is_skipped();
            let binary = before.bytes().contains(&0) || after.bytes().contains(&0);
            let shown = |state: &State| {
                if too_large || binary {
                    String::new()
                } else {
                    String::from_utf8_lossy(state.bytes()).into_owned()
                }
            };
            Ok(CheckpointFileDiff {
                path: text(&display_root.join(&relative)),
                original: shown(&before),
                current: shown(&after),
                relative,
                status,
                binary,
                too_large,
                segments: if binary || too_large { None } else { segments },
            })
        })
        .await
    }

    async fn keep(
        &self,
        id: &str,
        cwd: &str,
        relative: Option<&str>,
        expected: Option<&str>,
    ) -> Result<CheckpointStatus, CheckpointError> {
        if minicode_kernel::testing::pause_armed("checkpoints.keep.before_lane") {
            blocking(|| {
                minicode_kernel::testing::pause("checkpoints.keep.before_lane");
                Ok(())
            })
            .await?;
        }
        let lane = gate::lane(id);
        let _held = lane.lock().await;
        let Some(mut manifest) = self.matching(id, cwd).await? else {
            return Ok(CheckpointStatus::default());
        };
        if let Some(expected) = expected {
            let status = self.status_of(id, cwd, &manifest).await?;
            if status.revision != expected {
                return Err(review_changed());
            }
        }
        let Some(relative) = relative else {
            let (storage, id) = (self.storage.clone(), id.to_owned());
            blocking(move || storage.forget(&id)).await?;
            return Ok(CheckpointStatus::default());
        };
        let relative = repo_path(relative)?;
        manifest.release(&relative);
        manifest.seq += 1;
        let manifest = self.write(id, manifest).await?;
        self.status_of(id, cwd, &manifest).await
    }
}

#[async_trait]
impl CheckpointHooks for CheckpointService {
    async fn ensure(&self, session_id: &str, cwd: &Path) -> Result<Option<String>, BackendError> {
        Ok(CheckpointService::ensure(self, session_id, cwd).await?)
    }

    async fn gate_before(
        &self,
        session_id: &str,
        cwd: &Path,
        call: GateCall,
    ) -> Result<(), BackendError> {
        Ok(CheckpointService::gate_before(self, session_id, cwd, call).await?)
    }

    async fn gate_granted(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
    ) -> Result<(), BackendError> {
        Ok(CheckpointService::gate_granted(self, session_id, cwd, call_id).await?)
    }

    async fn gate_after(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(CheckpointService::gate_after(self, session_id, cwd, call_id, receipts).await?)
    }

    async fn gate_closed(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        end: CallEnd,
    ) -> Result<(), BackendError> {
        Ok(CheckpointService::gate_closed(self, session_id, cwd, call_id, end).await?)
    }

    async fn gate_receipts(
        &self,
        session_id: &str,
        cwd: &Path,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(CheckpointService::gate_receipts(self, session_id, cwd, receipts).await?)
    }

    async fn settle(
        &self,
        session_id: &str,
        cwd: &Path,
        edited: Vec<String>,
    ) -> Result<Option<String>, BackendError> {
        Ok(CheckpointService::settle(self, session_id, cwd, edited).await?)
    }

    async fn status(&self, session_id: &str, cwd: &str) -> Result<CheckpointStatus, BackendError> {
        Ok(CheckpointService::status(self, session_id, cwd).await?)
    }

    fn changes(&self) -> broadcast::Receiver<CheckpointChanged> {
        CheckpointService::changes(self)
    }

    async fn ids(&self) -> Result<Vec<String>, BackendError> {
        Ok(CheckpointService::ids(self).await?)
    }

    async fn forget(&self, session_id: &str) -> Result<(), BackendError> {
        Ok(CheckpointService::forget(self, session_id).await?)
    }
}
