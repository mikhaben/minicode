use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use minicode_harness::api::{CallEnd, EditReceipt, GateCall, Written};
use minicode_kernel::{LimitExceeded, testing};
use minicode_platform::fs::paths::{canonical_path, text};
use minicode_protocol::git::GitFileStatus;
use tokio::sync::Notify;

use super::super::CheckpointError;
use super::super::receipt;
use super::super::store::{
    MAX_FILE_SEGMENTS, MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_FILES, Manifest, Segment, Snap, Source,
    State, Stats, Storage, repo_path, worktree,
};
use super::{Inner, blocking, matching, paths_in, project_root, relative_in};
mod edits;
use self::edits::*;

const COUNT_TIMEOUT: Duration = Duration::from_millis(500);

const GATE_AFTER_BEFORE_MANIFEST: &str = "checkpoints.gate_after.before_manifest";

static LANES: LazyLock<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

pub(super) fn lane(id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut lanes = LANES.lock().unwrap_or_else(PoisonError::into_inner);
    lanes.retain(|_, lane| lane.strong_count() > 0);
    if let Some(lane) = lanes.get(id).and_then(Weak::upgrade) {
        return lane;
    }
    let lane = Arc::new(tokio::sync::Mutex::new(()));
    lanes.insert(id.to_owned(), Arc::downgrade(&lane));
    lane
}

#[derive(Default)]
struct Held {
    edits: usize,
    undo: bool,
}

struct Reservations {
    paths: HashMap<PathBuf, Held>,
    calls: HashMap<(String, String), Vec<PathBuf>>,
}

static RESERVED: LazyLock<Mutex<Reservations>> = LazyLock::new(|| {
    Mutex::new(Reservations {
        paths: HashMap::new(),
        calls: HashMap::new(),
    })
});

static RELEASED: LazyLock<Notify> = LazyLock::new(Notify::new);

fn reserved() -> std::sync::MutexGuard<'static, Reservations> {
    RESERVED.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn reserve_edit(id: &str, call: &str, paths: Vec<PathBuf>) {
    loop {
        let notified = RELEASED.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let mut table = reserved();
            let blocked = paths
                .iter()
                .any(|path| table.paths.get(path).is_some_and(|held| held.undo));
            if !blocked {
                for path in &paths {
                    table.paths.entry(path.clone()).or_default().edits += 1;
                }
                let key = (id.to_owned(), call.to_owned());
                if let Some(old) = table.calls.insert(key, paths) {
                    release_paths(&mut table, &old);
                }
                return;
            }
        }
        notified.await;
    }
}

fn release_paths(table: &mut Reservations, paths: &[PathBuf]) {
    for path in paths {
        if let Some(held) = table.paths.get_mut(path) {
            held.edits = held.edits.saturating_sub(1);
            if held.edits == 0 && !held.undo {
                table.paths.remove(path);
            }
        }
    }
}

fn release_call(id: &str, call: &str) {
    let mut table = reserved();
    if let Some(paths) = table.calls.remove(&(id.to_owned(), call.to_owned())) {
        release_paths(&mut table, &paths);
    }
}

fn release_session(id: &str) {
    let mut table = reserved();
    let calls: Vec<_> = table
        .calls
        .keys()
        .filter(|(session, _)| session == id)
        .cloned()
        .collect();
    for key in calls {
        if let Some(paths) = table.calls.remove(&key) {
            release_paths(&mut table, &paths);
        }
    }
}

pub(super) struct UndoHold {
    paths: Vec<PathBuf>,
}

impl UndoHold {
    pub(super) fn take(paths: Vec<PathBuf>) -> Option<UndoHold> {
        let mut table = reserved();
        let busy = paths.iter().any(|path| {
            table
                .paths
                .get(path)
                .is_some_and(|held| held.edits > 0 || held.undo)
        });
        if busy {
            return None;
        }
        for path in &paths {
            table.paths.entry(path.clone()).or_default().undo = true;
        }
        Some(UndoHold { paths })
    }
}

impl Drop for UndoHold {
    fn drop(&mut self) {
        {
            let mut table = reserved();
            for path in &self.paths {
                if let Some(held) = table.paths.get_mut(path) {
                    held.undo = false;
                    if held.edits == 0 {
                        table.paths.remove(path);
                    }
                }
            }
        }
        RELEASED.notify_waiters();
    }
}

#[derive(Default)]
struct Turns {
    active: HashMap<String, PathBuf>,
    overlapped: HashSet<String>,
}

static TURNS: LazyLock<Mutex<Turns>> = LazyLock::new(Mutex::default);

fn turn_started(id: &str, root: &Path) {
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let shared: Vec<String> = turns
        .active
        .iter()
        .filter(|(other, folder)| {
            other.as_str() != id && (folder.starts_with(root) || root.starts_with(folder))
        })
        .map(|(other, _)| other.clone())
        .collect();
    if !shared.is_empty() {
        turns.overlapped.insert(id.to_owned());
        turns.overlapped.extend(shared);
    }
    turns.active.insert(id.to_owned(), root.to_owned());
}

fn turn_ended(id: &str) -> bool {
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    turns.active.remove(id);
    turns.overlapped.remove(id)
}

fn current(
    storage: &Storage,
    id: &str,
    cwd: &str,
    root: &Path,
    home: &Path,
) -> Result<Manifest, CheckpointError> {
    if let Some(manifest) = matching(storage, id, cwd, home)? {
        return Ok(manifest);
    }
    if storage.read(id)?.is_some() {
        storage.forget(id)?;
    }
    Ok(Manifest::new(text(root)))
}

struct TurnEnd {
    dirty: Vec<String>,
    head: HashMap<String, State>,
    tracked: HashSet<String>,
}

enum GitPrior {
    Tracked(State),
    Untracked,
}

fn git_blob_state(bytes: Vec<u8>) -> State {
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        State::Skipped
    } else {
        State::Contents { bytes, mode: None }
    }
}

impl Inner {
    pub(super) async fn gate_before(
        &self,
        id: &str,
        cwd: &str,
        call: GateCall,
    ) -> Result<(), CheckpointError> {
        let (home, cwd_owned, call_paths) = (self.home.clone(), cwd.to_owned(), call.paths);
        let (root, paths) = blocking(move || {
            let root = project_root(&cwd_owned, &home)?;
            let paths = paths_in(&root, &call_paths, &home);
            Ok((root, paths))
        })
        .await?;
        let canonical = paths
            .iter()
            .map(|relative| canonical_path(&root.join(relative)))
            .collect();
        reserve_edit(id, &call.call_id, canonical).await;
        let lane = lane(id);
        let _held = lane.lock().await;
        let (storage, home, id, cwd, call_id) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
            call.call_id,
        );
        blocking(move || {
            let mut manifest = current(&storage, &id, &cwd, &root, &home)?;
            let mut states = BTreeMap::new();
            for relative in paths {
                let snap = storage.save_cas(&id, &worktree(&root, &relative)?)?;
                manifest
                    .turn
                    .base
                    .entry(relative.clone())
                    .or_insert_with(|| snap.clone());
                states.insert(relative, snap);
            }
            manifest.open.insert(call_id, states);
            manifest.seq += 1;
            storage.write(&id, &manifest)
        })
        .await
    }

    pub(super) async fn gate_granted(
        &self,
        id: &str,
        cwd: &str,
        call_id: &str,
    ) -> Result<(), CheckpointError> {
        let lane = lane(id);
        let _held = lane.lock().await;
        let (storage, home, id, cwd, call_id) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
            call_id.to_owned(),
        );
        blocking(move || {
            let Some(mut manifest) = matching(&storage, &id, &cwd, &home)? else {
                return Ok(());
            };
            let root = project_root(&cwd, &home)?;
            let Some(states) = manifest.open.get(&call_id).cloned() else {
                return Ok(());
            };
            let mut next = BTreeMap::new();
            for (relative, snap) in states {
                let live = worktree(&root, &relative)?;
                let snap = if storage.stored_cas(&id, &snap)?.same(&live) {
                    snap
                } else {
                    storage.save_cas(&id, &live)?
                };
                next.insert(relative, snap);
            }
            manifest.open.insert(call_id, next);
            manifest.seq += 1;
            storage.write(&id, &manifest)
        })
        .await
    }

    async fn acp_git_priors(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<HashMap<String, GitPrior>, CheckpointError> {
        let mut priors = HashMap::new();
        if paths.is_empty() {
            return Ok(priors);
        }
        let top = self
            .git(root, &["rev-parse", "--show-toplevel"], None)
            .await?;
        if top.code != Some(0) {
            return Ok(priors);
        }
        let printed = String::from_utf8_lossy(&top.stdout);
        let root_owner = PathBuf::from(printed.strip_suffix('\n').unwrap_or(&printed));
        if !root_owner.is_absolute() {
            return Ok(priors);
        }
        for (owner, group) in self.repository_paths(root, paths).await? {
            if owner != root_owner {
                continue;
            }
            for path in group {
                let head_spec = format!("HEAD:{}", path.repo_relative);
                let head = self
                    .git(&owner, &["cat-file", "blob", &head_spec], None)
                    .await?;
                if head.code == Some(0) {
                    priors.insert(
                        path.project_relative,
                        GitPrior::Tracked(git_blob_state(head.stdout)),
                    );
                    continue;
                }
                let index_spec = format!(":{}", path.repo_relative);
                let index = self
                    .git(&owner, &["cat-file", "blob", &index_spec], None)
                    .await?;
                if index.code == Some(0) {
                    priors.insert(
                        path.project_relative,
                        GitPrior::Tracked(git_blob_state(index.stdout)),
                    );
                    continue;
                }
                let untracked = self
                    .git(
                        &owner,
                        &[
                            "ls-files",
                            "--others",
                            "--exclude-standard",
                            "-z",
                            "--",
                            &path.repo_relative,
                        ],
                        None,
                    )
                    .await?;
                if untracked.code == Some(0) && !untracked.stdout.is_empty() {
                    priors.insert(path.project_relative, GitPrior::Untracked);
                }
            }
        }
        Ok(priors)
    }

    pub(super) async fn gate_after(
        &self,
        id: &str,
        cwd: &str,
        call_id: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), CheckpointError> {
        let lane = lane(id);
        let held = lane.lock().await;
        let git_priors = match self.project_root(cwd).await {
            Ok(root_for_git) => {
                let no_old_paths: Vec<String> = receipts
                    .iter()
                    .filter_map(|receipt| match &receipt.written {
                        Written::AcpDiff { diffs }
                            if diffs.first().is_some_and(|d| d.old.is_none()) =>
                        {
                            relative_in(&root_for_git, &receipt.path, &self.home)
                        }
                        _ => None,
                    })
                    .collect();
                self.acp_git_priors(&root_for_git, &no_old_paths)
                    .await
                    .unwrap_or_default()
            }
            Err(_) => HashMap::new(),
        };
        let (storage, home, id_owned, cwd_owned, call) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
            call_id.to_owned(),
        );
        let result = blocking(move || {
            let (id, cwd) = (id_owned, cwd_owned);
            let root = project_root(&cwd, &home)?;
            let mut manifest = current(&storage, &id, &cwd, &root, &home)?;
            let open = manifest.open.remove(&call).unwrap_or_default();
            let mut by_path: BTreeMap<String, &EditReceipt> = BTreeMap::new();
            for receipt in &receipts {
                if let Some(relative) = relative_in(&root, &receipt.path, &home) {
                    by_path.insert(relative, receipt);
                }
            }
            let paths: BTreeSet<String> = open.keys().chain(by_path.keys()).cloned().collect();
            for relative in paths {
                let live = worktree(&root, &relative)?;
                let Some(pre_snap) = open.get(&relative) else {
                    record_unwatched(&storage, &id, &mut manifest, &relative, None, &live)?;
                    continue;
                };
                let pre = storage.stored_cas(&id, pre_snap)?;
                let Some(receipt) = by_path.get(&relative) else {
                    if !live.same(&pre) {
                        let seen = Observed {
                            before: pre,
                            after: live,
                            changed_outside: false,
                            no_receipt: true,
                        };
                        record_edit(&storage, &id, &mut manifest, &relative, seen)?;
                    }
                    continue;
                };
                let before = receipt::original(receipt, &pre).unwrap_or(pre);
                let seen = match &receipt.written {
                    Written::Nothing => continue,
                    Written::TurnDiff { diff } if diff.is_empty() => {
                        manifest.turn.pending.insert(relative.clone());
                        Observed {
                            before,
                            after: live,
                            changed_outside: false,
                            no_receipt: false,
                        }
                    }
                    Written::DisplayDiff { diff } => {
                        let matches = receipt::display_diff_matches(diff, &before, &live);
                        Observed {
                            before,
                            after: live,
                            changed_outside: false,
                            no_receipt: !matches,
                        }
                    }
                    Written::AcpDiff { diffs } => {
                        let proven_prior = if let Some(snap) = manifest.after.get(&relative) {
                            Some(storage.stored(&id, &relative, snap)?)
                        } else if let Some(snap) = manifest.turn.start.get(&relative) {
                            Some(storage.stored_cas(&id, snap)?)
                        } else if manifest.turn.started
                            && !manifest.turn.truncated
                            && !manifest.turn.gated.contains(&relative)
                        {
                            match git_priors.get(&relative) {
                                Some(GitPrior::Tracked(state)) => Some(state.clone()),
                                Some(GitPrior::Untracked) => Some(State::Missing),
                                None => None,
                            }
                        } else {
                            None
                        };
                        let resolved =
                            receipt::resolve_acp_diff(diffs, &before, &live, proven_prior.as_ref());
                        if resolved.no_receipt && resolved.before.is_skipped() {
                            record_unwatched(
                                &storage,
                                &id,
                                &mut manifest,
                                &relative,
                                Some(State::Skipped),
                                &live,
                            )?;
                            manifest.turn.gated.insert(relative.clone());
                            continue;
                        }
                        Observed {
                            before: resolved.before,
                            after: resolved.after,
                            changed_outside: resolved.changed_outside,
                            no_receipt: resolved.no_receipt,
                        }
                    }
                    _ => match receipt::expected(receipt, &before) {
                        Some(expected) => Observed {
                            changed_outside: !expected.same(&live),
                            before,
                            after: expected,
                            no_receipt: false,
                        },
                        None => Observed {
                            before,
                            after: live,
                            changed_outside: false,
                            no_receipt: true,
                        },
                    },
                };
                record_edit(&storage, &id, &mut manifest, &relative, seen)?;
            }
            manifest.seq += 1;
            testing::pause(GATE_AFTER_BEFORE_MANIFEST);
            storage.write(&id, &manifest)
        })
        .await;
        drop(held);
        release_call(id, call_id);
        result
    }

    pub(super) async fn gate_closed(
        &self,
        id: &str,
        cwd: &str,
        call_id: &str,
        end: CallEnd,
    ) -> Result<(), CheckpointError> {
        let lane = lane(id);
        let held = lane.lock().await;
        let (storage, home, id_owned, cwd_owned, call) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
            call_id.to_owned(),
        );
        let result = blocking(move || {
            let (id, cwd) = (id_owned, cwd_owned);
            let Some(mut manifest) = matching(&storage, &id, &cwd, &home)? else {
                return Ok(());
            };
            let root = project_root(&cwd, &home)?;
            let Some(open) = manifest.open.remove(&call) else {
                return Ok(());
            };
            if end == CallEnd::Failed {
                for (relative, snap) in open {
                    let live = worktree(&root, &relative)?;
                    let pre = storage.stored_cas(&id, &snap)?;
                    if !live.same(&pre) {
                        record_unwatched(
                            &storage,
                            &id,
                            &mut manifest,
                            &relative,
                            Some(pre),
                            &live,
                        )?;
                    }
                }
            }
            manifest.seq += 1;
            storage.write(&id, &manifest)
        })
        .await;
        drop(held);
        release_call(id, call_id);
        result
    }

    pub(super) async fn gate_receipts(
        &self,
        id: &str,
        cwd: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), CheckpointError> {
        let lane = lane(id);
        let _held = lane.lock().await;
        let (storage, home, id, cwd) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
        );
        blocking(move || {
            let Some(mut manifest) = matching(&storage, &id, &cwd, &home)? else {
                return Ok(());
            };
            let root = project_root(&cwd, &home)?;
            let mut changed = false;
            for receipt in &receipts {
                let Some(relative) = relative_in(&root, &receipt.path, &home) else {
                    continue;
                };
                if !manifest.turn.pending.remove(&relative) {
                    continue;
                }
                changed = true;
                let (Some(base), Some(after)) = (
                    manifest.turn.base.get(&relative),
                    manifest.after.get(&relative),
                ) else {
                    manifest.no_receipt.insert(relative);
                    continue;
                };
                let base = storage.stored_cas(&id, base)?;
                let after = storage.stored(&id, &relative, after)?;
                match receipt::expected(receipt, &base) {
                    Some(expected) if expected.same(&after) => {}
                    Some(_) => {
                        manifest.changed_outside.insert(relative);
                    }
                    None => {
                        manifest.no_receipt.insert(relative);
                    }
                }
            }
            if !changed {
                return Ok(());
            }
            manifest.seq += 1;
            storage.write(&id, &manifest)
        })
        .await
    }

    pub(super) async fn turn_start(
        &self,
        id: &str,
        cwd: &str,
    ) -> Result<Option<String>, CheckpointError> {
        let root = self.project_root(cwd).await?;
        let (mut files, _, scan_complete) = self.changed_files(&root, None).await?;
        files.retain(|file| {
            file.status != GitFileStatus::Untracked || !file.relative.ends_with('/')
        });
        let found = files.len();
        let dirty: Vec<String> = files
            .into_iter()
            .take(MAX_SNAPSHOT_FILES)
            .map(|file| repo_path(&file.relative))
            .collect::<Result<_, _>>()?;
        turn_started(id, &root);
        release_session(id);
        let lane = lane(id);
        let _held = lane.lock().await;
        let (storage, home, id_owned, cwd_owned) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
        );
        let touched = blocking(move || {
            let (id, cwd) = (id_owned, cwd_owned);
            let mut manifest = current(&storage, &id, &cwd, &root, &home)?;
            for (_, open) in std::mem::take(&mut manifest.open) {
                for (relative, snap) in open {
                    let live = worktree(&root, &relative)?;
                    let pre = storage.stored_cas(&id, &snap)?;
                    if !live.same(&pre) {
                        record_unwatched(
                            &storage,
                            &id,
                            &mut manifest,
                            &relative,
                            Some(pre),
                            &live,
                        )?;
                    }
                }
            }
            let mut start = BTreeMap::new();
            for relative in dirty {
                let snap = storage.save_cas(&id, &worktree(&root, &relative)?)?;
                start.insert(relative, snap);
            }
            manifest.turn.start = start;
            manifest.turn.base.clear();
            manifest.turn.gated.clear();
            manifest.turn.pending.clear();
            manifest.turn.shared = false;
            manifest.turn.started = true;
            manifest.turn.truncated = found > MAX_SNAPSHOT_FILES || !scan_complete;
            manifest.seq += 1;
            storage.write(&id, &manifest)?;
            Ok(manifest.touched.len())
        })
        .await?;
        let notices: Vec<String> = [
            (touched >= MAX_SNAPSHOT_FILES).then(|| {
                format!(
                    "Checkpoint max_snapshot_files={MAX_SNAPSHOT_FILES} reached; later edits \
                     are not tracked for review or undo"
                )
            }),
            (found > MAX_SNAPSHOT_FILES).then(|| {
                format!(
                    "Checkpoint: files this turn changes without an edit tool aren't listed \
                     past max_snapshot_files={MAX_SNAPSHOT_FILES}, asked for {found}"
                )
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok((!notices.is_empty()).then(|| notices.join("\n")))
    }

    async fn turn_end(&self, id: &str, cwd: &str) -> Result<TurnEnd, CheckpointError> {
        let root = self.project_root(cwd).await?;
        let (files, has_head, _) = self.changed_files(&root, None).await?;
        let dirty: Vec<String> = files
            .into_iter()
            .filter(|file| file.status != GitFileStatus::Untracked || !file.relative.ends_with('/'))
            .take(MAX_SNAPSHOT_FILES)
            .map(|file| repo_path(&file.relative))
            .collect::<Result<_, _>>()?;
        let manifest = self.matching(id, cwd).await?;
        let recorded: HashSet<String> = manifest
            .as_ref()
            .map(|manifest| manifest.turn.start.keys().cloned().collect())
            .unwrap_or_default();
        let fresh: Vec<String> = dirty
            .iter()
            .filter(|relative| !recorded.contains(*relative))
            .cloned()
            .collect();
        let mut head = HashMap::new();
        if has_head && !fresh.is_empty() {
            for (owner, paths) in self.repository_paths(&root, &fresh).await? {
                for path in paths {
                    let spec = format!("HEAD:{}", path.repo_relative);
                    let output = self.git(&owner, &["cat-file", "blob", &spec], None).await?;
                    let state = if output.code == Some(0) {
                        State::Contents {
                            bytes: output.stdout,
                            mode: None,
                        }
                    } else {
                        State::Missing
                    };
                    head.insert(path.project_relative, state);
                }
            }
        }
        for relative in &fresh {
            head.entry(relative.clone()).or_insert(State::Missing);
        }
        let unclassified: Vec<String> = manifest
            .iter()
            .flat_map(|manifest| {
                manifest
                    .turn
                    .gated
                    .iter()
                    .chain(manifest.turn.start.keys())
                    .chain(&dirty)
                    .filter(|relative| !manifest.tracked.contains(*relative))
            })
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut tracked = HashSet::new();
        for (owner, paths) in self.repository_paths(&root, &unclassified).await? {
            let relative: Vec<String> = paths
                .iter()
                .map(|path| path.repo_relative.clone())
                .collect();
            let held = self.in_head_at(&owner, &relative).await?;
            tracked.extend(
                paths
                    .into_iter()
                    .filter(|path| held.contains(&path.repo_relative))
                    .map(|path| path.project_relative),
            );
        }
        Ok(TurnEnd {
            dirty,
            head,
            tracked,
        })
    }

    pub(super) async fn settle(
        &self,
        id: &str,
        cwd: &str,
        edited: Vec<String>,
    ) -> Result<Option<String>, CheckpointError> {
        let end = self.turn_end(id, cwd).await;
        let shared = turn_ended(id);
        release_session(id);
        let end = end?;
        let lane = lane(id);
        let _held = lane.lock().await;
        let (storage, home, id_owned, cwd_owned) = (
            self.storage.clone(),
            self.home.clone(),
            id.to_owned(),
            cwd.to_owned(),
        );
        let unwatched = blocking(move || {
            let (id, cwd) = (id_owned, cwd_owned);
            let Some(mut manifest) = matching(&storage, &id, &cwd, &home)? else {
                return Ok(Vec::new());
            };
            let root = project_root(&cwd, &home)?;
            let mut unwatched = Vec::new();
            for (_, open) in std::mem::take(&mut manifest.open) {
                for (relative, snap) in open {
                    let live = worktree(&root, &relative)?;
                    let pre = storage.stored_cas(&id, &snap)?;
                    if !live.same(&pre) {
                        record_unwatched(
                            &storage,
                            &id,
                            &mut manifest,
                            &relative,
                            Some(pre),
                            &live,
                        )?;
                        unwatched.push(relative);
                    }
                }
            }
            for relative in std::mem::take(&mut manifest.turn.pending) {
                manifest.no_receipt.insert(relative);
                manifest.turn.incomplete = true;
            }
            for relative in paths_in(&root, &edited, &home) {
                if manifest.turn.gated.contains(&relative) {
                    continue;
                }
                let live = worktree(&root, &relative)?;
                let known = match manifest.after.get(&relative) {
                    Some(after) => Some(storage.stored(&id, &relative, after)?),
                    None => match manifest.turn.start.get(&relative) {
                        Some(snap) => Some(storage.stored_cas(&id, snap)?),
                        None => end.head.get(&relative).cloned(),
                    },
                };
                if known.as_ref().is_some_and(|known| known.same(&live)) {
                    continue;
                }
                let before = end.head.get(&relative).cloned();
                record_unwatched(&storage, &id, &mut manifest, &relative, before, &live)?;
                unwatched.push(relative);
            }
            manifest.turn.shared = shared;
            if !shared {
                let mut window: BTreeSet<String> = end.dirty.iter().cloned().collect();
                window.extend(manifest.turn.start.keys().cloned());
                for relative in window {
                    if manifest.turn.gated.contains(&relative) {
                        continue;
                    }
                    let start = match manifest.turn.start.get(&relative) {
                        Some(snap) => storage.stored_cas(&id, snap)?,
                        None => match end.head.get(&relative) {
                            Some(state) => state.clone(),
                            None => continue,
                        },
                    };
                    let live = worktree(&root, &relative)?;
                    if start.same(&live) {
                        continue;
                    }
                    match manifest.source.get(&relative) {
                        None if manifest.touched.contains(&relative) => continue,
                        Some(Source::Unwatched) => continue,
                        _ => {}
                    }
                    if !manifest.touched.contains(&relative)
                        && manifest.touched.len() >= MAX_SNAPSHOT_FILES
                    {
                        continue;
                    }
                    if !manifest.before.contains_key(&relative) {
                        manifest
                            .before
                            .insert(relative.clone(), storage.save_cas(&id, &start)?);
                    }
                    manifest
                        .after
                        .insert(relative.clone(), storage.save_cas(&id, &live)?);
                    manifest.source.insert(relative.clone(), Source::Turn);
                    manifest.touched.insert(relative.clone());
                    manifest.prepared.insert(relative.clone());
                    count(&storage, &id, &mut manifest, &relative)?;
                }
            }
            let touched = &manifest.touched;
            let tracked: Vec<String> = end
                .tracked
                .into_iter()
                .filter(|relative| touched.contains(relative))
                .collect();
            manifest.tracked.extend(tracked);
            manifest.turn.incomplete |= !unwatched.is_empty();
            manifest.turn.start.clear();
            manifest.turn.base.clear();
            manifest.turn.gated.clear();
            manifest.turn.started = false;
            manifest.turn.truncated = false;
            manifest.seq += 1;
            storage.write(&id, &manifest)?;
            Ok(unwatched)
        })
        .await?;
        if unwatched.is_empty() {
            return Ok(None);
        }
        tracing::warn!(
            event = "checkpoints.gate_missing",
            subsystem = "checkpoints",
            outcome = "unwatched",
            session = %id,
            files = unwatched.len() as u64,
            "edits ran without their gate; their files are listed but can't be undone"
        );
        Ok(Some(format!(
            "Checkpoint: {} edited without its gate, so it can't be undone",
            unwatched.join(", ")
        )))
    }
}

#[cfg(test)]
#[path = "gate_tests.rs"]
mod tests;
