//! Checkpoints: the review of the files a session's edit tools changed (part 3 task 4.5; behavior
//! `MC/host/modules/checkpoints/service.ts`).
//!
//! Before each turn the daemon records the changes already in its folder. Each harness holds its
//! edit tools at gates around the write: the daemon snapshots the files a call names before it
//! runs, and afterwards records what the tool's own receipt says it wrote, comparing that with
//! the disk only to notice other writers. Files the turn changed with no gate are listed as
//! review-only. These methods read and act on that record. `sessionId` matches `[A-Za-z0-9_-]+` and `cwd` is the session's folder, absolute
//! or starting with `~`; a checkpoint recorded for another folder reads as no checkpoint. A
//! `relative` path is `/`-separated, never absolute, empty or holding `.` or `..`. An invalid
//! session id, folder or path is `bad_request` (reasons `invalid_session_id`, `invalid_cwd`,
//! `invalid_path`); a refusal is `conflict` with the reason its method names; a storage record
//! that is corrupt, escapes its folder or holds a symbolic link is `internal` with reason
//! `checkpoint_corrupt` and changes nothing. A Git command past the 15 s checkpoint ceiling is
//! `timeout`. Every method is callable by the webview and forwarded to a remote environment.
//! The `session` topic carries the session's current review as `checkpoint`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::git::GitFileStatus;
use super::traits::{Attrs, Method};

/// A session's checkpoint in the folder it was recorded for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointLocation {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub session_id: String,
    #[schemars(length(min = 1))]
    pub cwd: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// One file of a session's checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileParams {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub session_id: String,
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub relative: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// One file of a session's checkpoint, or every file when `relative` is absent or null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointSelection {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub session_id: String,
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<String>,
    /// The `revision` of the review the user acted on; a review that changed since is refused
    /// `conflict` with reason `review_changed`, so a click never acts on files it didn't show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// The files a session changed that still differ from their state before its edits, sorted by
/// `relative`. Empty when the session has no checkpoint for the folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointStatus {
    pub files: Vec<CheckpointFile>,
    /// Changes whenever any listed file, its states or its flags change; keep and undo pass it
    /// back as `expectedRevision`. Empty for an empty review.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revision: String,
    /// Whether every edit of the running or last turn was recorded at its gates.
    #[serde(default)]
    pub capture_state: CaptureState,
    /// The last turn ran while another session's turn ran in the same folder, so the files it
    /// changed without an edit tool aren't listed: they can't be told apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_turn: bool,
}

/// How completely the session's edits were recorded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureState {
    /// A turn runs and its edits are still arriving.
    Recording,
    /// Every edit was recorded at its gates.
    #[default]
    Complete,
    /// An edit ran without its gates or receipt; such a file is `unwatched`.
    Incomplete,
    #[serde(other)]
    Unknown,
}

/// Where a reviewed file's change comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileSource {
    /// The session's edit tools, recorded at their gates.
    #[default]
    Edit,
    /// Changed during the session's turn with no edit tool, as a shell command does: listed for
    /// review, never undone.
    Turn,
    /// An edit tool changed it but no gate or receipt observed the write.
    Unwatched,
    #[serde(other)]
    Unknown,
}

/// Why Undo can't restore a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UndoBlock {
    /// Another writer changed the file before or between the session's edits.
    EditedOutside,
    /// The file changed after the session's last edit, or differs from what the tool wrote.
    ChangedOutside,
    /// Another session's review holds the file.
    OtherSession,
    /// An edit of the file is in progress.
    InProgress,
    /// Changed during the turn without an edit tool.
    ReviewOnly,
    /// Reserved for a turn shared with another session in the same folder.
    SharedWindow,
    /// No gate observed the edit.
    Unwatched,
    /// The edit has no receipt of what the tool wrote.
    NoReceipt,
    /// A side of the file was not snapshotted, such as a file over 8 MiB.
    NotSnapshotted,
    /// The file system can't swap files atomically.
    UnsupportedFs,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFile {
    /// The absolute path.
    pub path: String,
    pub relative: String,
    pub status: GitFileStatus,
    /// The session's own lines: from its snapshots when `exact`, else 0.
    pub additions: u64,
    pub deletions: u64,
    /// The file didn't change between the session's edits, so its snapshots show exactly what
    /// the session did.
    pub exact: bool,
    /// Undo can restore the file: `exact`, no other session's checkpoint holds it, and it is
    /// still as the session left it.
    pub undoable: bool,
    #[serde(default)]
    pub source: FileSource,
    /// Another writer changed the file before or between the session's edits; the counts and
    /// diffs are still the session's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited_outside: bool,
    /// The file changed after the session's last edit, or differs from what the tool wrote.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_outside: bool,
    /// Why `undoable` is false; absent when it is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_block: Option<UndoBlock>,
}

/// One file before and after a session's edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileDiff {
    pub path: String,
    pub relative: String,
    pub status: GitFileStatus,
    /// The text before the session's first edit; empty for a binary or too large file.
    pub original: String,
    /// The text after the session's last edit; empty for a binary or too large file.
    pub current: String,
    /// A side holds a NUL byte.
    pub binary: bool,
    /// A side was over 8 MiB (`max_snapshot_bytes`), so no snapshot holds it.
    pub too_large: bool,
    /// The session's own stretches of edits in time order, when another writer changed the file
    /// between them: each is the text before and after one stretch, outside changes excluded.
    /// Absent when the session's edits are one stretch, which `original` and `current` show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<CheckpointSegment>>,
}

/// One stretch of the session's consecutive edits to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointSegment {
    pub original: String,
    pub current: String,
}

/// `checkpoints.status`: the session's review.
pub struct CheckpointsStatus;

impl Method for CheckpointsStatus {
    const NAME: &'static str = "checkpoints.status";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CheckpointLocation;
    type Result = CheckpointStatus;
}

/// `checkpoints.fileDiff`: one reviewed file before and after the session's edits. Refused
/// `conflict` with reason `no_checkpoint` when the session has no checkpoint for the folder,
/// `not_changed` for a file the session didn't change, and `snapshot_missing` when a side wasn't
/// snapshotted.
pub struct CheckpointsFileDiff;

impl Method for CheckpointsFileDiff {
    const NAME: &'static str = "checkpoints.fileDiff";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CheckpointFileParams;
    type Result = CheckpointFileDiff;
}

/// `checkpoints.keep`: drops one file from the review and leaves it as it is; without `relative`,
/// drops the whole checkpoint. Answers with the review that remains.
pub struct CheckpointsKeep;

impl Method for CheckpointsKeep {
    const NAME: &'static str = "checkpoints.keep";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CheckpointSelection;
    type Result = CheckpointStatus;
}

/// `checkpoints.undo`: restores one file, or without `relative` every reviewed file, to its state
/// before the session's edits, with its recorded mode; Git's index is left alone. The whole
/// selection is checked first and refused `conflict` with reason `not_undoable` when a file isn't
/// `undoable`, before anything is written. Each file is swapped atomically with its restored
/// content; a file that changes mid-way rolls the others back and is refused `not_undoable`.
/// Every displaced file is kept under the daemon's `undo-recovery` folder. Answers with the
/// review that remains; undoing everything drops the checkpoint.
pub struct CheckpointsUndo;

impl Method for CheckpointsUndo {
    const NAME: &'static str = "checkpoints.undo";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CheckpointSelection;
    type Result = CheckpointStatus;
}
