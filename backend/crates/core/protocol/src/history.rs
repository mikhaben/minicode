//! Session history and folders: listing, linked sessions and search over saved transcripts,
//! session folders, and browsing project folders (`MC/src/shared/contracts/backend/
//! sessions.ts:187-215`, `MC/host/modules/workspace/browse.ts:7-34`).
//!
//! None of these is a `command`: folder writes are idempotent by folder id (D87). Fields follow [`super::sessions`]: camelCase, absent
//! optionals, `false` flags and empty lists omitted.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use std::sync::Arc;

use super::common::{AppId, HarnessId};
use super::sessions::{Block, HostSessionSummary, LinkedWorkItem, SessionView, SessionsListParams};
use super::traits::{Attrs, Method, Topic, TopicKind};

fn is_false(value: &bool) -> bool {
    !*value
}

/// `sessions.list`: a project's sessions that have a user message, newest first then by id, inbox
/// asks left out; with `filter`, the sessions holding that attribute, blank ones included. For
/// callers that don't follow the `sessions.list` topic. Fails `not_found` for an unknown project.
pub struct SessionsList;

/// Offset paging over one app's archived session roots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionsArchiveParams {
    /// The owning app; required for Bridge callers, otherwise the hello's app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// Number of roots to skip in newest-first, then id order.
    #[serde(default)]
    pub offset: u32,
    /// Maximum roots returned, from 1 through 500; larger requests fail with limit_exceeded.
    pub limit: u32,
}

/// A page of archived roots and the total before offset and limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionsArchivePage {
    /// Archived sessions with user messages and no listed archived ancestor.
    pub sessions: Vec<HostSessionSummary>,
    /// Total archived roots belonging to the resolved app.
    pub total: u64,
}

/// `sessions.archive`: archived roots of the caller's app, newest first then by id.
/// Refuses a zero limit with bad_request and limits above 500 with limit_exceeded.
pub struct SessionsArchive;

impl Method for SessionsArchive {
    const NAME: &'static str = "sessions.archive";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionsArchiveParams;
    type Result = SessionsArchivePage;
}

impl Method for SessionsList {
    const NAME: &'static str = "sessions.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionsListParams;
    type Result = Vec<HostSessionSummary>;
}

/// `sessions.history`: the blocks of session `sessionId` just before block `before`, at most
/// `limit`, oldest first, in `view` (D335). It pages back from a windowed `session` snapshot's
/// first block: the result's `before` is its first block, present while older ones exist, to ask
/// for next. Fails `not_found` with `history_anchor_gone` once block `before` is gone, as after a
/// rewind, when the client opens its window again; another app's session is `not_found`;
/// `bad_request` for a zero `limit`, and `limit_exceeded` (`session_history_blocks`) past
/// [`SESSION_HISTORY_BLOCKS`].
pub struct SessionsHistory;

impl Method for SessionsHistory {
    const NAME: &'static str = "sessions.history";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionsHistoryParams;
    type Result = SessionsHistoryResult;
}

/// The most blocks a `sessions.history` page holds (D335). Policy on the 8.1 measurements
/// (`minicode-sessions perf::tests::history_sizes`): at J2's density a block is about 2,994 bytes
/// in the full view, so a page of 1,000 is about 3 MB, within one 4 MiB frame part
/// (`MAX_FRAME_BYTES`).
pub const SESSION_HISTORY_BLOCKS: u32 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionsHistoryParams {
    pub session_id: String,
    pub before: String,
    pub limit: u32,
    #[serde(default, skip_serializing_if = "SessionView::is_full")]
    pub view: SessionView,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionsHistoryResult {
    pub blocks: Vec<Arc<Block>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

/// `sessions.listLinked`: the sessions of every project linked to a work item, or only those
/// linked to `workItem` (the same kind, repo and number), newest first then by id. Blank sessions
/// count; inbox asks don't. Fails `bad_request` for a kind this daemon doesn't know.
pub struct SessionsListLinked;

impl Method for SessionsListLinked {
    const NAME: &'static str = "sessions.listLinked";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionsListLinkedParams;
    type Result = Vec<HostSessionSummary>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionsListLinkedParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_item: Option<LinkedWorkItem>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.search`: finds `query` in session titles and in the text of saved user, assistant,
/// tool, task list and image blocks, ignoring case. Searches the sessions that have a user
/// message, newest first, in one project or all, archived ones only with `includeArchived`; inbox
/// asks never. Title hits come first, then message hits in session and block order, one per block;
/// a blank query finds nothing.
///
/// A search tests at most 400 sessions that may match and collects at most 40 title and 40
/// message hits (the product's caps, `MC/host/modules/sessions/history.ts:117-136`), then returns
/// the first `limit`; `truncated` says a cap or the limit cut the result. The `cancel` frame stops
/// it. Fails `not_found` for an unknown project, `bad_request` for a zero `limit` and
/// `limit_exceeded` (`search_hits`) past 80.
pub struct SessionsSearch;

impl Method for SessionsSearch {
    const NAME: &'static str = "sessions.search";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionSearchParams;
    type Result = SessionSearchResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchParams {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub include_archived: bool,
    /// When true, returns at most one best message hit per session, ranked by match tier
    /// (exact phrase, nearby words, all words) and recency.
    #[serde(default, skip_serializing_if = "is_false")]
    pub per_session: bool,
    /// The most hits returned; 80 when absent.
    #[serde(default = "default_search_limit")]
    #[schemars(range(min = 1, max = 80))]
    pub limit: u32,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

fn default_search_limit() -> u32 {
    80
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<SessionSearchHit>,
    /// A cap or the limit left hits out.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

/// One place the query was found: a session's title, or a block of its transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchHit {
    pub kind: SearchHitKind,
    pub session_id: String,
    /// The session's project folder.
    pub cwd: String,
    pub harness: HarnessId,
    pub title: String,
    /// In ms since the Unix epoch.
    pub updated_at: i64,
    /// The block of a message hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_id: Option<String>,
    /// The block's role, for a message hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// For a message hit, the matching text with whitespace collapsed: about 42 bytes either side
    /// of the first match, `…` marking a cut. Empty for a title hit.
    pub preview: String,
    /// True when the matching session is archived.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Match quality tier when `perSession` search ran (0 = title phrase, 1 = message phrase,
    /// 2 = nearby words in a message, 3 = all words in one block/title, 4 = all words in session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_tier: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchHitKind {
    /// The title matched.
    Conversation,
    /// A block's text matched.
    Message,
    #[serde(other)]
    Unknown,
}

/// A project's named group of sessions in the sidebar. Within a project a session is in one folder
/// at most; a member may be a session not saved yet (a blank tab).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionFolder {
    #[schemars(length(min = 1))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub project_id: String,
    /// Not blank; stored trimmed.
    pub name: String,
    pub collapsed: bool,
    /// Folders list by `sort`, then id. A JavaScript-safe integer.
    #[schemars(range(min = -9_007_199_254_740_991_i64, max = 9_007_199_254_740_991_i64))]
    pub sort: i64,
    /// A palette color, 1 to 8. `customColor` wins when both are given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 8))]
    pub color_index: Option<u32>,
    /// `#rrggbb`, stored lowercase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^#[0-9a-fA-F]{6}$"))]
    pub custom_color: Option<String>,
    /// The members in order; a repeated id counts once, at its first place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_ids: Vec<String>,
}

/// A project's folders in order, and the revision of that list. The revision grows with every
/// change, survives restarts, and orders a method's result against the `folders` topic's items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersState {
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<SessionFolder>,
}

/// `folders.upsert`: creates or replaces a folder, sets its members (moving each out of any other
/// folder of the project), then drops the project's folders left without members, this one
/// included when it has none. Returns the project's folders. Fails `not_found` for an unknown
/// project, and `bad_request` for a blank name, a color out of range, a folder of another project
/// (`folder_in_other_project`) or a saved session of another project (`session_in_other_project`).
pub struct FoldersUpsert;

impl Method for FoldersUpsert {
    const NAME: &'static str = "folders.upsert";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FoldersUpsertParams;
    type Result = FoldersState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersUpsertParams {
    pub folder: SessionFolder,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `folders.assign`: puts one session of the project into a folder without touching the folder's
/// other members, or with no `folderId` takes it out of its folder. The session goes after the
/// folder's last member, or at `sort`; naming the folder it is already in without a `sort`
/// changes nothing. Folders left without members are dropped. Fails `not_found` for an unknown
/// project or folder, and `bad_request` for a folder (`folder_in_other_project`) or a saved
/// session (`session_in_other_project`) of another project, an empty `sessionId` or a `sort`
/// outside the JavaScript-safe integers (`invalid_params`); and `limit_exceeded`
/// (`folder_member_sort`) when appending would pass the largest safe `sort`. Nothing changes then.
pub struct FoldersAssign;

impl Method for FoldersAssign {
    const NAME: &'static str = "folders.assign";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FoldersAssignParams;
    type Result = FoldersAssignResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersAssignParams {
    pub project_id: String,
    pub session_id: String,
    /// The folder to join; absent or null takes the session out of its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// The session's place among the folder's members. A JavaScript-safe integer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = -9_007_199_254_740_991_i64, max = 9_007_199_254_740_991_i64))]
    pub sort: Option<i64>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `{ok: true}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FoldersAssignResult {
    pub ok: bool,
}

pub struct FoldersReorder;

impl Method for FoldersReorder {
    const NAME: &'static str = "folders.reorder";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FoldersReorderParams;
    type Result = FoldersState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersReorderParams {
    pub project_id: String,
    pub folder_id: String,
    #[schemars(
        description = "The full permutation of the folder's existing members, including hidden rows."
    )]
    pub session_ids: Vec<String>,
    pub expected_revision: u64,
    #[schemars(description = "The app the call acts for; absent, the connection's own (D323).")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `folders.delete`: deletes a folder, keeping its sessions, and returns the project's folders. A
/// folder that doesn't exist is already gone. Fails `not_found` for an unknown project and
/// `bad_request` (`folder_in_other_project`) for a folder of another project.
pub struct FoldersDelete;

impl Method for FoldersDelete {
    const NAME: &'static str = "folders.delete";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FoldersDeleteParams;
    type Result = FoldersState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersDeleteParams {
    pub project_id: String,
    pub folder_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `folders`: a project's folders, then the whole list again after each change, including those a
/// session delete makes. Cursors carry the list's revision. An unknown project ends the
/// subscription `not_found`.
pub struct FoldersTopic;

impl Topic for FoldersTopic {
    const NAME: &'static str = "folders";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FoldersTopicParams;
    type Snapshot = FoldersState;
    type Event = FoldersState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldersTopicParams {
    pub project_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `projects.browse`: the folders inside a folder of this machine, for picking a project; the
/// home folder when `path` is absent or blank. Lists child folders only (a symbolic link is not
/// one, nor a name that isn't UTF-8), sorted ignoring case then byte by byte, at most 500 (the
/// product's cap) with `truncated` past it. Fails `limit_exceeded` (`browse_path_chars`) past
/// 4,096 characters, `bad_request` for a path with NUL (`path_invalid`), a relative path
/// (`path_not_absolute`) or a file (`not_a_directory`), and `not_found` for a missing path.
pub struct ProjectsBrowse;

impl Method for ProjectsBrowse {
    const NAME: &'static str = "projects.browse";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectsBrowseParams;
    type Result = HostDirectory;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsBrowseParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 4096))]
    pub path: Option<String>,
}

/// A folder and the folders inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostDirectory {
    /// Absolute, with `.` and `..` resolved by name; symbolic links are kept.
    pub path: String,
    /// Absent at the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<DirectoryEntry>,
    /// More than 500 folders; the first 500 in order are listed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
}
