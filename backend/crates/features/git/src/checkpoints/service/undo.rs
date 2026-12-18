use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use minicode_kernel::testing;
use minicode_platform::checkpoint_files::permission_bits;
use minicode_platform::fs::paths::{canonical_path, text};
use minicode_platform::fs::{ensure_private_dir, write_atomic};
use minicode_platform::user_files::{create_new_file, exchange, file_mode, rename_no_replace};
use minicode_protocol::checkpoints::{CheckpointFile, CheckpointStatus, UndoBlock};
use serde::{Deserialize, Serialize};
use std::io::Write;

use super::super::CheckpointError;
use super::super::store::{State, repo_path, sha256, worktree};
use super::gate::{UndoHold, lane};
use super::{Inner, blocking, refused, review_changed};

const RECOVERY_DAYS: u64 = 7;

const JOURNAL: &str = "undo-journal";
const RECOVERY: &str = "undo-recovery";

struct Restore {
    relative: String,
    path: PathBuf,
    restore: State,
    expected: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Swap,
    Move,
    Create,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    operation: Operation,
    relative: String,
    path: PathBuf,
    temp: PathBuf,
    applied: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    id: String,
    installed: BTreeMap<String, String>,
    displaced: BTreeMap<String, String>,
    steps: Vec<Step>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recovered {
    created_ms: u64,
    files: BTreeMap<String, String>,
    #[serde(default)]
    changed_logged: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn io_error(op: &'static str, path: &Path) -> impl FnOnce(io::Error) -> CheckpointError + use<> {
    let path = path.to_owned();
    move |source| CheckpointError::Io { op, path, source }
}

fn digest(state: &State) -> String {
    match state {
        State::Contents { bytes, .. } => sha256(bytes),
        State::Missing => "missing".to_owned(),
        State::Skipped => "skipped".to_owned(),
    }
}

fn read_at(path: &Path) -> Result<State, CheckpointError> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(State::Skipped);
    };
    worktree(parent, name)
}

fn sibling(path: &Path, undo: &str, index: usize) -> PathBuf {
    path.with_file_name(format!(".minicode-undo-{undo}-{index}"))
}

const SHORT_WRITE: &str = "checkpoints.write.short";

const BEFORE_SWAP: &str = "checkpoints.undo.before_swap";
const AFTER_SWAP: &str = "checkpoints.undo.after_swap";
const BEFORE_MOVE: &str = "checkpoints.undo.before_move";
const AFTER_MOVE: &str = "checkpoints.undo.after_move";
const BEFORE_CREATE: &str = "checkpoints.undo.before_create";
const AFTER_CREATE: &str = "checkpoints.undo.after_create";

const MARK_FAILS: &str = "checkpoints.undo.mark_fails";
const INTENT_FAILS: &str = "checkpoints.undo.intent_fails";
const REVERSE_SWAP_FAILS: &str = "checkpoints.undo.reverse_swap_fails";

fn stage(temp: &Path, state: &State, live_mode: Option<u32>, umask: u32) -> io::Result<()> {
    let State::Contents { bytes, mode } = state else {
        return Err(io::Error::other("nothing to stage"));
    };
    let mode = mode.or(live_mode).unwrap_or_else(|| file_mode(umask));
    let mut file = create_new_file(temp, mode)?;
    if testing::fault(SHORT_WRITE) {
        file.write_all(&bytes[..bytes.len() / 2])?;
        return Err(io::Error::other(format!("test fault {SHORT_WRITE}")));
    }
    file.write_all(bytes)?;
    file.sync_all()
}

fn save(path: &Path, journal: &Journal, fault: bool) -> Result<(), CheckpointError> {
    if fault {
        return Err(io_error("write", path)(io::Error::other("test fault")));
    }
    let bytes = serde_json::to_vec(journal).map_err(|error| {
        CheckpointError::Corrupt(format!("cannot encode an undo journal: {error}"))
    })?;
    write_atomic(path, &bytes).map_err(io_error("write", path))
}

enum Settled {
    Restored,
    Foreign,
    Failed,
}

fn reversed(result: io::Result<()>) -> Settled {
    match result {
        Ok(()) => Settled::Restored,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Settled::Foreign,
        Err(_) => Settled::Failed,
    }
}

fn settle(step: &Step, displaced: &str, installed: &str) -> Settled {
    let Ok(live) = read_at(&step.path) else {
        return Settled::Failed;
    };
    let live = digest(&live);
    if live == displaced {
        if step.applied {
            return Settled::Restored;
        }
        return match fs::remove_file(&step.temp) {
            Ok(()) => Settled::Restored,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Settled::Restored,
            Err(_) => Settled::Failed,
        };
    }
    if live != installed {
        return Settled::Foreign;
    }
    match step.operation {
        Operation::Swap => {
            if testing::fault(REVERSE_SWAP_FAILS) {
                return Settled::Failed;
            }
            let swapped = reversed(exchange(&step.temp, &step.path));
            if matches!(swapped, Settled::Restored) {
                let _ = fs::remove_file(&step.temp);
            }
            swapped
        }
        Operation::Move => reversed(rename_no_replace(&step.temp, &step.path)),
        Operation::Create if step.temp.exists() => Settled::Foreign,
        Operation::Create => match fs::remove_file(&step.path) {
            Ok(()) => Settled::Restored,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Settled::Restored,
            Err(_) => Settled::Failed,
        },
    }
}

#[derive(Default)]
struct RolledBack {
    foreign: Vec<String>,
    failed: Vec<String>,
}

fn roll_back(data: &Path, path: &Path, journal: &mut Journal) -> RolledBack {
    let mut outcome = RolledBack::default();
    let mut kept = Vec::new();
    let mut failed = Vec::new();
    for step in journal.steps.iter().rev() {
        let key = text(&step.path);
        let digest_of =
            |digests: &'_ BTreeMap<String, String>| digests.get(&key).cloned().unwrap_or_default();
        let settled = settle(
            step,
            &digest_of(&journal.displaced),
            &digest_of(&journal.installed),
        );
        match settled {
            Settled::Restored => {}
            Settled::Foreign => outcome.foreign.push(step.relative.clone()),
            Settled::Failed => {
                outcome.failed.push(step.relative.clone());
                failed.push(step.clone());
                continue;
            }
        }
        if step.temp.exists() {
            let content = fs::read(&step.temp).map(|bytes| sha256(&bytes));
            kept.push((
                step.relative.clone(),
                step.temp.clone(),
                content.unwrap_or_default(),
            ));
        }
    }
    keep_displaced(data, &journal.id, kept);
    failed.reverse();
    journal.steps = failed;
    if journal.steps.is_empty() {
        let _ = fs::remove_file(path);
    } else if let Err(error) = save(path, journal, false) {
        tracing::warn!(
            event = "checkpoints.undo_rollback",
            subsystem = "checkpoints",
            outcome = "error",
            "cannot update the undo journal {}: {error}",
            path.display()
        );
    }
    outcome
}

fn apply(
    operation: Operation,
    file: &Restore,
    temp: &Path,
    umask: u32,
) -> Result<(), CheckpointError> {
    match operation {
        Operation::Swap => {
            let live_mode = fs::symlink_metadata(&file.path)
                .ok()
                .map(|meta| permission_bits(&meta));
            stage(temp, &file.restore, live_mode, umask).map_err(io_error("write", temp))?;
            testing::pause(BEFORE_SWAP);
            exchange(temp, &file.path).map_err(|error| {
                if error.kind() == io::ErrorKind::Unsupported {
                    refused("unsupported_fs", error.to_string())
                } else {
                    io_error("swap", &file.path)(error)
                }
            })?;
            testing::pause(AFTER_SWAP);
        }
        Operation::Move => {
            testing::pause(BEFORE_MOVE);
            rename_no_replace(&file.path, temp).map_err(io_error("move", &file.path))?;
            testing::pause(AFTER_MOVE);
        }
        Operation::Create => {
            if let Some(parent) = file.path.parent() {
                minicode_platform::user_files::create_user_dirs(parent, umask)
                    .map_err(io_error("create", parent))?;
            }
            stage(temp, &file.restore, None, umask).map_err(io_error("write", temp))?;
            testing::pause(BEFORE_CREATE);
            rename_no_replace(temp, &file.path).map_err(|error| {
                refused(
                    "not_undoable",
                    format!(
                        "Cannot safely undo {}: something was created there meanwhile ({error})",
                        file.relative
                    ),
                )
            })?;
            testing::pause(AFTER_CREATE);
        }
    }
    Ok(())
}

fn transact(
    data: &Path,
    undo: &str,
    files: &[Restore],
    umask: u32,
) -> Result<Vec<(String, PathBuf, String)>, CheckpointError> {
    let journal_dir = data.join(JOURNAL);
    ensure_private_dir(&journal_dir).map_err(io_error("create", &journal_dir))?;
    let journal_path = journal_dir.join(format!("{undo}.json"));
    let mut journal = Journal {
        id: undo.to_owned(),
        installed: files
            .iter()
            .map(|file| (text(&file.path), digest(&file.restore)))
            .collect(),
        displaced: files
            .iter()
            .map(|file| (text(&file.path), digest(&file.expected)))
            .collect(),
        steps: Vec::new(),
    };
    let mut displaced = Vec::new();
    let mut failure: Option<CheckpointError> = None;
    for (index, file) in files.iter().enumerate() {
        let operation = match (&file.restore, &file.expected) {
            (State::Contents { .. }, State::Contents { .. }) => Operation::Swap,
            (State::Missing, State::Contents { .. }) => Operation::Move,
            (State::Contents { .. }, State::Missing) => Operation::Create,
            _ => continue,
        };
        let temp = sibling(&file.path, undo, index);
        let changed = !journal.steps.is_empty();
        journal.steps.push(Step {
            operation,
            relative: file.relative.clone(),
            path: file.path.clone(),
            temp: temp.clone(),
            applied: false,
        });
        let fault = changed && testing::fault(INTENT_FAILS);
        let ready = save(&journal_path, &journal, fault);
        if let Err(error) = ready.and_then(|()| apply(operation, file, &temp, umask)) {
            let _ = fs::remove_file(&temp);
            journal.steps.pop();
            failure = Some(error);
            break;
        }
        if let Some(step) = journal.steps.last_mut() {
            step.applied = true;
        }
        if let Err(error) = save(&journal_path, &journal, testing::fault(MARK_FAILS)) {
            failure = Some(error);
            break;
        }
        let ok = operation == Operation::Create
            || read_at(&temp).is_ok_and(|state| state.same(&file.expected));
        if !ok {
            failure = Some(refused(
                "not_undoable",
                format!(
                    "Cannot safely undo {}: it changed while Undo ran",
                    file.relative
                ),
            ));
            break;
        }
        if operation != Operation::Create {
            displaced.push((file.relative.clone(), temp, digest(&file.expected)));
        }
    }
    if let Some(error) = failure {
        let files = journal.steps.len() as u64;
        let RolledBack { foreign, failed } = roll_back(data, &journal_path, &mut journal);
        tracing::warn!(
            event = "checkpoints.undo_rollback",
            subsystem = "checkpoints",
            outcome = "rolled_back",
            files,
            left = (foreign.len() + failed.len()) as u64,
            "an undo stopped and rolled back the files it had restored"
        );
        let mut message = error.to_string();
        if !foreign.is_empty() {
            message.push_str(&format!(
                ". These files changed after Undo restored them and were left as they are: {}",
                foreign.join(", ")
            ));
        }
        if !failed.is_empty() {
            message.push_str(&format!(
                ". These files could not be put back, and the next start tries again: {}",
                failed.join(", ")
            ));
        }
        if foreign.is_empty() && failed.is_empty() {
            return Err(error);
        }
        return Err(refused("not_undoable", message));
    }
    let _ = fs::remove_file(&journal_path);
    Ok(displaced)
}

fn keep_displaced(data: &Path, undo: &str, displaced: Vec<(String, PathBuf, String)>) {
    if displaced.is_empty() {
        return;
    }
    let folder = data.join(RECOVERY).join(undo);
    let path = folder.join("recovered.json");
    let mut recorded = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Recovered>(&bytes).ok())
        .unwrap_or_else(|| Recovered {
            created_ms: now_ms(),
            files: BTreeMap::new(),
            changed_logged: false,
        });
    for (relative, temp, digest) in displaced {
        let target = folder.join(&relative);
        let moved = target
            .parent()
            .map_or(Ok(()), ensure_private_dir)
            .and_then(|()| rename_no_replace(&temp, &target));
        match moved {
            Ok(()) => {
                recorded.files.insert(relative, digest);
            }
            Err(_) => {
                let name = temp
                    .file_name()
                    .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
                    .unwrap_or_default();
                let visible = temp.with_file_name(name);
                let kept = if rename_no_replace(&temp, &visible).is_ok() {
                    visible
                } else {
                    temp
                };
                tracing::warn!(
                    event = "checkpoints.undo",
                    subsystem = "checkpoints",
                    outcome = "kept_beside",
                    "undo kept the replaced file beside it at {}",
                    kept.display()
                );
            }
        }
    }
    if recorded.files.is_empty() {
        return;
    }
    let written = serde_json::to_vec(&recorded)
        .map_err(io::Error::other)
        .and_then(|bytes| write_atomic(&path, &bytes));
    if let Err(error) = written {
        tracing::warn!(
            event = "checkpoints.undo",
            subsystem = "checkpoints",
            outcome = "error",
            "cannot record the undo recovery folder {}: {error}",
            folder.display()
        );
    }
}

pub(super) fn recover(data: &Path) {
    let dir = data.join(JOURNAL);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let journal: Option<Journal> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let Some(mut journal) = journal else {
            tracing::warn!(
                event = "checkpoints.undo_rollback",
                subsystem = "checkpoints",
                outcome = "error",
                "cannot read the undo journal {}; it is left for the user",
                path.display()
            );
            continue;
        };
        let files = journal.steps.len() as u64;
        let RolledBack { foreign, failed } = roll_back(data, &path, &mut journal);
        tracing::warn!(
            event = "checkpoints.undo_rollback",
            subsystem = "checkpoints",
            outcome = "recovered",
            files,
            left = (foreign.len() + failed.len()) as u64,
            "rolled back an undo a stop cut short; another writer's change stayed at [{}], and \
             the next start retries [{}]",
            foreign.join(", "),
            failed.join(", ")
        );
    }
}

pub(super) fn expire(data: &Path) {
    let root = data.join(RECOVERY);
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let cutoff = now_ms()
        .saturating_sub(Duration::from_secs(RECOVERY_DAYS * 24 * 60 * 60).as_millis() as u64);
    for entry in entries.flatten() {
        let folder = entry.path();
        let record = folder.join("recovered.json");
        let Some(mut recorded) = fs::read(&record)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Recovered>(&bytes).ok())
        else {
            continue;
        };
        if recorded.created_ms > cutoff {
            continue;
        }
        let unchanged = (|| {
            let mut pending = vec![folder.clone()];
            let mut found = 0;
            while let Some(dir) = pending.pop() {
                for entry in fs::read_dir(dir).ok()? {
                    let entry = entry.ok()?;
                    let path = entry.path();
                    let relative = path.strip_prefix(&folder).ok()?;
                    if relative == Path::new("recovered.json") {
                        continue;
                    }
                    let kind = entry.file_type().ok()?;
                    if kind.is_dir() {
                        if !recorded
                            .files
                            .keys()
                            .any(|file| Path::new(file).starts_with(relative))
                        {
                            return None;
                        }
                        pending.push(path);
                    } else if kind.is_file() {
                        let expected = recorded.files.get(relative.to_str()?)?;
                        if sha256(&fs::read(&path).ok()?) != *expected {
                            return None;
                        }
                        found += 1;
                    } else {
                        return None;
                    }
                }
            }
            (found == recorded.files.len()).then_some(())
        })()
        .is_some();
        if unchanged {
            let _ = fs::remove_dir_all(&folder);
            continue;
        }
        if !recorded.changed_logged {
            tracing::warn!(
                event = "checkpoints.undo_recovery_changed",
                subsystem = "checkpoints",
                outcome = "kept",
                "a file undo kept was written to after it was replaced; {} stays until you \
                 delete it",
                folder.display()
            );
            recorded.changed_logged = true;
            if let Ok(bytes) = serde_json::to_vec(&recorded) {
                let _ = write_atomic(&record, &bytes);
            }
        }
    }
}

fn folders_of(relative: &str) -> impl Iterator<Item = &str> {
    relative.match_indices('/').map(|(end, _)| &relative[..end])
}

fn across_a_folder(relative: &str, folder: &str) -> CheckpointError {
    refused(
        "not_undoable",
        format!(
            "Cannot safely undo {relative}: the session changed {folder} between a file and a \
             folder, and Undo restores only files"
        ),
    )
}

fn block_text(block: Option<UndoBlock>) -> &'static str {
    match block {
        Some(UndoBlock::EditedOutside) => "another writer changed it between the session's edits",
        Some(UndoBlock::ChangedOutside) => "it changed after the session's last edit",
        Some(UndoBlock::OtherSession) => "another session's review holds it",
        Some(UndoBlock::InProgress) => "an edit of it is running",
        Some(UndoBlock::ReviewOnly | UndoBlock::SharedWindow) => {
            "it changed during the turn without an edit tool"
        }
        Some(UndoBlock::Unwatched) => "no gate observed the edit",
        Some(UndoBlock::NoReceipt) => "the edit left no record of what it wrote",
        Some(UndoBlock::NotSnapshotted) => "it wasn't snapshotted",
        Some(UndoBlock::UnsupportedFs) => "its file system can't swap files",
        Some(UndoBlock::Unknown) | None => "it changed outside this session",
    }
}

impl Inner {
    pub(super) async fn undo(
        &self,
        id: &str,
        cwd: &str,
        relative: Option<&str>,
        expected: Option<&str>,
    ) -> Result<CheckpointStatus, CheckpointError> {
        let Some(manifest) = self.matching(id, cwd).await? else {
            return Ok(CheckpointStatus::default());
        };
        let selected_path = relative.map(repo_path).transpose()?;
        let status = self.status_of(id, cwd, &manifest).await?;
        if expected.is_some_and(|expected| expected != status.revision) {
            return Err(review_changed());
        }
        let root = self.project_root(cwd).await?;
        let selected: Vec<CheckpointFile> = status
            .files
            .into_iter()
            .filter(|file| {
                selected_path
                    .as_ref()
                    .is_none_or(|path| file.relative == *path)
            })
            .collect();
        if let Some(file) = selected.iter().find(|file| !file.undoable) {
            let message = match relative {
                None => format!(
                    "Cannot safely undo all: {} can't be undone because {}",
                    file.relative,
                    block_text(file.undo_block)
                ),
                Some(_) => format!(
                    "Cannot safely undo {}: {}",
                    file.relative,
                    block_text(file.undo_block)
                ),
            };
            return Err(refused("not_undoable", message));
        }
        if selected.is_empty() {
            return self.status_of(id, cwd, &manifest).await;
        }
        let canonical = selected
            .iter()
            .map(|file| canonical_path(&root.join(&file.relative)))
            .collect();
        let Some(hold) = UndoHold::take(canonical) else {
            return Err(refused(
                "in_progress",
                "An edit of a selected file is running; undo once it finished",
            ));
        };
        let lane = lane(id);
        let held = lane.lock().await;
        let Some(fresh) = self.matching(id, cwd).await? else {
            return Ok(CheckpointStatus::default());
        };
        if fresh.seq != manifest.seq {
            return Err(review_changed());
        }
        let data = self
            .storage
            .root()
            .parent()
            .unwrap_or(self.storage.root())
            .to_owned();
        let undo_id = uuid::Uuid::new_v4().simple().to_string();
        let (storage, id_owned, umask) = (self.storage.clone(), id.to_owned(), self.user_umask);
        let restored: Vec<String> = selected.iter().map(|file| file.relative.clone()).collect();
        let plan_manifest = fresh.clone();
        blocking(move || {
            let mut files = Vec::with_capacity(restored.len());
            for relative in &restored {
                let selected = |folder: &str| restored.iter().any(|path| path == folder);
                if let Some(folder) = folders_of(relative).find(|folder| selected(folder)) {
                    return Err(across_a_folder(relative, folder));
                }
                let (Some(before), Some(after)) = (
                    plan_manifest.before.get(relative),
                    plan_manifest.after.get(relative),
                ) else {
                    return Err(CheckpointError::Corrupt(format!(
                        "Checkpoint holds no state before the session's edit of {relative}"
                    )));
                };
                let restore = storage.stored(&id_owned, relative, before)?;
                let expected = storage.stored(&id_owned, relative, after)?;
                if !worktree(&root, relative)?.same(&expected) {
                    return Err(refused(
                        "not_undoable",
                        format!("Cannot safely undo {relative}: it changed outside this session"),
                    ));
                }
                if matches!(restore, State::Contents { .. })
                    && let Some(folder) = folders_of(relative).find(|folder| {
                        fs::symlink_metadata(root.join(folder)).is_ok_and(|meta| !meta.is_dir())
                    })
                {
                    return Err(across_a_folder(relative, folder));
                }
                files.push(Restore {
                    relative: relative.clone(),
                    path: root.join(relative),
                    restore,
                    expected,
                });
            }
            let displaced = transact(&data, &undo_id, &files, umask)?;
            keep_displaced(&data, &undo_id, displaced);
            Ok(())
        })
        .await?;
        drop(hold);
        let mut manifest = fresh;
        for file in &selected {
            manifest.release(&file.relative);
        }
        manifest.seq += 1;
        if selected_path.is_none() && manifest.touched.is_empty() {
            let (storage, id) = (self.storage.clone(), id.to_owned());
            blocking(move || storage.forget(&id)).await?;
            drop(held);
            return Ok(CheckpointStatus::default());
        }
        let manifest = self.write(id, manifest).await?;
        drop(held);
        self.status_of(id, cwd, &manifest).await
    }
}
