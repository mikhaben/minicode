//! The worktree methods (part 3 task 4.4a; behavior `MC/host/modules/workspace/worktrees.ts`,
//! `git-worktrees.ts`, `worktree-paths.ts`).
//!
//! A project's working copies are its repository's registered worktrees: the main checkout first,
//! then every linked one. New worktrees go under `~/.minicode/worktrees/<project>/<branch slug>`,
//! where `<project>` is the main checkout's path byte-escaped (`/` as `-`, `A-Z a-z 0-9 _ .`
//! kept, every other byte `~HH`), or its SHA-256 in hex when that is longer than the volume's
//! `NAME_MAX`. Every method is callable by the webview and forwarded to a remote environment; none
//! is a command, since a repeated create or rename finds its first result's branch or path taken
//! and refuses, and a repeated removal finds the worktree gone (D87).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, ClientRequestKind, Method, Topic, TopicKind};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanupParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CleanupEntry {
    pub at: i64,
    pub path: String,
    pub branch: Option<String>,
    pub outcome: String,
    pub reason: String,
    pub trigger: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCleanup {
    pub entries: Vec<CleanupEntry>,
}

pub struct WorktreesCleanup;
impl Method for WorktreesCleanup {
    const NAME: &'static str = "worktrees.cleanup";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CleanupParams;
    type Result = WorktreeCleanup;
}

/// One registered worktree of a project's repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    /// Its real path when the folder exists, as Git lists it otherwise.
    pub path: String,
    /// The branch it has checked out; `null` when its HEAD is detached.
    pub branch: Option<String>,
    /// The commit its HEAD names.
    pub head: String,
    /// The repository's main checkout, listed first.
    pub is_main: bool,
    pub locked: bool,
    /// Git would prune it: its folder is gone.
    pub prunable: bool,
    /// Its folder is gone or isn't a folder.
    pub missing: bool,
    /// Whether `git status` shows changes; `null` when Git couldn't tell.
    pub dirty: Option<bool>,
    /// Commits on HEAD that no remote branch has; `null` when Git couldn't tell.
    pub unpushed: Option<u64>,
    /// Whether its work already reached the main checkout's branch or that branch's upstream, as
    /// the local refs know them: HEAD is an ancestor of one, or every file HEAD changed since
    /// their merge base is the same in that one, as after a squash or rebase merge. `null` for the main checkout, a detached or
    /// missing worktree, or when Git couldn't tell.
    #[serde(default)]
    pub landed: Option<bool>,
    /// When the daemon created this worktree, in Unix milliseconds; absent for other worktrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Opaque identity of an existing linked checkout for a reviewed removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_identity: Option<String>,
    /// The sessions working inside it.
    pub session_ids: Vec<String>,
}

/// `worktrees.project` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesProjectParams {
    /// An absolute folder in the main checkout or in one of its linked worktrees.
    #[schemars(length(min = 1))]
    pub cwd: String,
}

/// The project of a repository's main checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeProject {
    pub project_id: String,
}

/// `worktrees.project`: opens the project of the repository's main checkout, also when `cwd` is
/// one of its linked worktrees, or of `cwd` itself when the main checkout's folder is gone. Fails
/// `bad_request` with reason `path_not_absolute` for a relative path or one holding NUL, and
/// `internal` with Git's message when Git can't list the worktrees, as outside a repository.
pub struct WorktreesProject;

impl Method for WorktreesProject {
    const NAME: &'static str = "worktrees.project";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesProjectParams;
    type Result = WorktreeProject;
}

/// `worktrees.list` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesListParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A project's worktrees and where new ones go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeList {
    pub worktrees: Vec<Worktree>,
    /// The folder new worktrees go in; `null` without a home folder or when the main checkout is
    /// missing.
    pub default_root: Option<String>,
    /// The main checkout's path, whenever `defaultRoot` is set.
    pub project_path: Option<String>,
}

/// `worktrees.list`: the project's repository's worktrees, the main checkout first. Fails
/// `not_found` for an unknown project and `internal` with Git's message when Git can't list them.
pub struct WorktreesList;

impl Method for WorktreesList {
    const NAME: &'static str = "worktrees.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesListParams;
    type Result = WorktreeList;
}

/// `worktrees.create` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesCreateParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    /// The branch to create, or with `existing` the local branch to check out; trimmed.
    pub branch: String,
    /// The commit-ish a new branch starts at; `HEAD` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Check out the existing local branch `branch` instead of creating it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<bool>,
    /// The checkout `base` resolves in; the project's main checkout when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// The created worktree, with its project's list's `defaultRoot` and `projectPath`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatedWorktree {
    #[serde(flatten)]
    pub worktree: Worktree,
    pub default_root: Option<String>,
    pub project_path: Option<String>,
}

/// `worktrees.create`: a worktree on a new branch from `base`, or on the existing branch, at
/// `<defaultRoot>/<slug>`, where the slug is the branch with every character but letters, digits,
/// `_` and `-` replaced by `-`. Fails `bad_request` with reason `branch_name_invalid` for a branch
/// Git refuses, empty or starting with `-` or `@`, and `worktree_base_invalid` when `base` (or the
/// existing branch) names no commit; `conflict` with reason `branch_has_worktree` when the branch
/// already has a worktree (pick that one instead) and `worktree_path_exists` when the folder
/// exists; `unavailable` with reason `home_missing` without a home folder or a main checkout;
/// `limit_exceeded` with reason `worktree_path_too_long`, naming the path's bytes, its longest
/// component and the volume's `name_max` and `path_max`, when the folder can't be created for its
/// length; `cancelled` when the request is cancelled before the worktree is added. Once Git adds
/// the worktree the creation finishes; a failure after that names the created path and branch.
pub struct WorktreesCreate;

impl Method for WorktreesCreate {
    const NAME: &'static str = "worktrees.create";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesCreateParams;
    type Result = CreatedWorktree;
}

/// `worktrees.checkRemove` and `worktrees.remove` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesRemoveParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    /// The worktree's path.
    #[schemars(length(min = 1))]
    pub path: String,
    /// Remove it with uncommitted or untracked changes, and, when its folder is gone, its
    /// registration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Keep its sessions: they move to the main checkout, marked as having lost their worktree,
    /// with their transcripts; their idle harness processes stop first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_sessions: Option<bool>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// Why a worktree isn't removed (`MW/worktrees.ts:42-56`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemovalReason {
    /// The path isn't a registered worktree of the project's repository.
    NotWorktree,
    /// The path is the repository's main checkout.
    MainCheckout,
    /// Another worktree of the repository, the main checkout included, lies inside it, or it is
    /// `/` or the home folder.
    ContainsWorktree,
    /// Git locks the worktree.
    Locked,
    /// The worktree's HEAD is detached.
    Detached,
    /// Another removal holds the path, or a process is starting in it.
    Busy,
    /// The worktree's folder is gone.
    Missing,
    /// Terminals run in it.
    Terminals,
    /// Sessions have a harness process running, warm or stopping in it.
    LiveProvider,
    /// Sessions, archived ones included, work in it.
    Sessions,
    /// It has uncommitted or untracked changes.
    Dirty,
    /// A desktop's editor check failed, didn't answer, or the attached desktops changed while it
    /// ran.
    PreflightTimeout,
    /// Desktops have editors open in it.
    OpenEditors,
    /// Processes other than the daemon's run with their working folder in it.
    Processes,
    /// Cleanup keeps it: its HEAD moved since cleanup checked it, or Git couldn't read it.
    NotLanded,
    /// Git refused the removal, or saving the sessions it moves failed.
    GitRefused,
    #[serde(other)]
    Unknown,
}

/// `worktrees.checkRemove`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemovalCheck {
    /// Nothing the check reads keeps the removal from going ahead.
    pub removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RemovalReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `worktrees.remove`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoval {
    pub removed: bool,
    /// Without `removed`, why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RemovalReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// With `removed`, the sessions that worked in it, now in the main checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ids: Option<Vec<String>>,
    /// With `removed`, the main checkout's path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_cwd: Option<String>,
}

/// `worktrees.checkRemove`: what the removal dialog shows before asking (`MW/worktrees.ts:431-450`):
/// the worktree checks, a missing folder, terminals, and uncommitted changes unless `force`.
/// Sessions and their harness processes are left to `worktrees.remove`. Answers `removed: true`
/// when none of these stops it. Fails `not_found` for an unknown project, and as Git does.
pub struct WorktreesCheckRemove;

impl Method for WorktreesCheckRemove {
    const NAME: &'static str = "worktrees.checkRemove";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesRemoveParams;
    type Result = RemovalCheck;
}

/// `worktrees.remove` (`MW/worktrees.ts:504-573`): removes a worktree, never its branch, in this
/// order. The worktree checks (`not_worktree`, `main_checkout`, `locked`, `detached`); a removal
/// reservation of its folder (`busy`); with `keepSessions`, its sessions' idle harness processes
/// stop; the blockers (`missing` unless `force` with a gone folder, `terminals`, `live_provider`,
/// `sessions` unless `keepSessions`, `processes` while another process works in it, `dirty`
/// unless `force`); every attached desktop's editor check, or the first bridge's without one
/// (`preflight_timeout`, `open_editors`; `force` never skips it); the blockers again; a branch switch of the worktree's checkout (`busy`); then its
/// sessions move to the main checkout in one save and `git worktree remove` runs. When Git
/// refuses, the sessions come back as they were (`git_refused`). A refusal answers
/// `removed: false` with its reason and detail. While it runs, the folder appears in
/// `worktrees.reservations`, and sessions there can't start a turn.
pub struct WorktreesRemove;

impl Method for WorktreesRemove {
    const NAME: &'static str = "worktrees.remove";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesRemoveParams;
    type Result = WorktreeRemoval;
}

/// The checkout state shown in a removal confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeRemovalReview {
    /// An existing checkout whose local files and commits were checked.
    Clean {
        identity: String,
        branch: String,
        head: String,
    },
    /// A registration whose working folder was already missing.
    Missing { branch: String, head: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesRemoveReviewedParams {
    pub project_id: String,
    pub path: String,
    pub review: WorktreeRemovalReview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `worktrees.removeReviewed`: removes one confirmed worktree without forcing Git, retaining
/// its branch and sessions. Checks the reviewed registration and, for an existing checkout, its
/// filesystem identity, branch, HEAD, local changes and unpushed commits. A missing registration
/// is cleared only while its working folder stays absent.
pub struct WorktreesRemoveReviewed;

impl Method for WorktreesRemoveReviewed {
    const NAME: &'static str = "worktrees.removeReviewed";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreesRemoveReviewedParams;
    type Result = WorktreeRemoval;
}

/// One running removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeReservation {
    pub reservation_id: String,
    /// The path the removal names.
    pub path: String,
}

/// `worktrees.reservations` params: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeReservationsParams {}

/// `worktrees.reservations`: the running removals, oldest first, the whole list again on each
/// change. Cursors are counts within this boot.
pub struct WorktreesReservations;

impl Topic for WorktreesReservations {
    const NAME: &'static str = "worktrees.reservations";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WorktreeReservationsParams;
    type Snapshot = Vec<WorktreeReservation>;
    type Event = Vec<WorktreeReservation>;
}

/// The `editorPreflight` client request (`MC/src/shared/contracts/backend/index.ts:139-142`): a
/// desktop names its open editors and terminals inside `paths` before a removal deletes them.
pub struct EditorPreflight;

impl ClientRequestKind for EditorPreflight {
    const NAME: &'static str = "editorPreflight";
    type Params = EditorPreflightParams;
    type Result = EditorPreflightResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EditorPreflightParams {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EditorPreflightResult {
    pub blockers: Vec<EditorBlocker>,
}

/// Something open in a desktop that a removal would pull the folder from under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EditorBlocker {
    pub kind: EditorBlockerKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EditorBlockerKind {
    Editor,
    Terminal,
    #[serde(other)]
    Unknown,
}
