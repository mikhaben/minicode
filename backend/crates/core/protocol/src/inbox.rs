//! The Inbox's data and GitHub operations (task 7.3a), and its polled topic,
//! seen state, media and link previews (task 7.3b) (`MC/src/shared/contracts/backend/inbox.ts:
//! 1-138`). One provider-parameterized method replaces each of MC's per-provider methods
//! (D68); an operation a provider doesn't offer fails
//! `unsupported`, naming both. Everything here is local to this machine and callable by the
//! webview; `inbox.comment` is the command. Every enum that can grow
//! decodes an unknown value as `unknown`.

use std::collections::BTreeMap;
use std::fmt;

use minicode_kernel::error::BackendError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::ForgeId;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// An issue or a pull (merge) request, on GitHub or GitLab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WorkItemKind {
    Issue,
    Pr,
    #[serde(other)]
    Unknown,
}

impl WorkItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkItemKind::Issue => "issue",
            WorkItemKind::Pr => "pr",
            WorkItemKind::Unknown => "unknown",
        }
    }
}

/// What an inbox item is: a repository's issue or pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InboxKind {
    Issue,
    Pr,
    #[serde(other)]
    Unknown,
}

impl InboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InboxKind::Issue => "issue",
            InboxKind::Pr => "pr",
            InboxKind::Unknown => "unknown",
        }
    }
}

impl From<WorkItemKind> for InboxKind {
    fn from(kind: WorkItemKind) -> InboxKind {
        match kind {
            WorkItemKind::Issue => InboxKind::Issue,
            WorkItemKind::Pr => InboxKind::Pr,
            WorkItemKind::Unknown => InboxKind::Unknown,
        }
    }
}

/// Open items only, or closed ones too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StateFilter {
    Open,
    All,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxLabel {
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxAssignee {
    pub login: String,
    pub avatar_url: String,
}

/// One work item, as every provider lists it. `projectPath` is the local project it was found
/// for; the optional fields belong to some providers only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    pub provider: ForgeId,
    pub kind: InboxKind,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub updated_at: String,
    pub labels: Vec<InboxLabel>,
    pub assignees: Vec<InboxAssignee>,
    pub draft: bool,
    pub repo: String,
    pub project_path: String,
    /// Why a GitHub issue closed, such as `completed` or `not_planned`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// The GitLab to-do action that put the item in front of the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_reason: Option<String>,
    /// Whether the signed-in account's notifications hold the item's thread unread; absent when
    /// the provider has no notifications or they couldn't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<bool>,
    /// The unread notification thread `inbox.markRead` takes for the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_id: Option<String>,
    /// Who wrote the item, as the forge names them; absent when the list didn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Whether the forge calls the author a bot; absent when it didn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_bot: Option<bool>,
}

/// An item's description. The branch and review fields are a pull request's, empty otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemDetails {
    pub body: String,
    pub author: String,
    pub author_avatar_url: String,
    #[serde(default)]
    pub base_ref_name: String,
    #[serde(default)]
    pub head_ref_name: String,
    #[serde(default)]
    pub review_decision: String,
}

/// A comment, review or review-thread comment; a thread's first comment carries its replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxComment {
    pub id: String,
    pub kind: String,
    pub author: String,
    pub author_avatar_url: String,
    pub body: String,
    pub created_at: String,
    pub url: String,
    pub state: String,
    pub path: String,
    pub line: Option<i64>,
    pub resolved: bool,
    pub thread_id: String,
    pub replies: Vec<InboxComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxCommit {
    pub oid: String,
    pub message_headline: String,
    pub author: String,
    pub committed_date: String,
    pub url: String,
}

/// An item's conversation, oldest first; `truncated` when the provider had more than it sent.
/// `commits` are a GitHub pull request's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxThread {
    pub comments: Vec<InboxComment>,
    pub truncated: bool,
    pub review_decision: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
    #[serde(default)]
    pub commits: Vec<InboxCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffFile {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
}

/// A pull request's change: per-file counts and the patch, empty and `truncated` when it was too
/// long to send.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxDiff {
    pub additions: i64,
    pub deletions: i64,
    pub files: Vec<DiffFile>,
    pub patch: String,
    pub truncated: bool,
}

/// Whether a provider is usable, with what identifies its account; never a credential. GitHub
/// reports `installed` and `authenticated`, GitLab `url`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authenticated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The item an operation is about, named by `repo`, `kind` and `number` (GitHub also by the local
/// `cwd` its CLI runs in).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<WorkItemKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

/// Where a provider lists items from: one repository or the user's to-dos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ItemScope {
    Repository {
        cwd: String,
        repo: String,
    },
    Todos,
    #[serde(other)]
    Unknown,
}

/// How a provider's list is filtered. `limit` is the page size, 40 when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<WorkItemKind>,
    pub assigned_to_me: bool,
    pub state: StateFilter,
    #[serde(default)]
    pub search: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxForgeParams {
    pub provider: ForgeId,
}

/// A provider's credentials. Its `Debug` never prints the token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxConfigureParams {
    pub provider: ForgeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// An empty token deletes the provider's credentials.
    pub token: String,
}

impl fmt::Debug for InboxConfigureParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InboxConfigureParams")
            .field("provider", &self.provider)
            .field("url", &self.url)
            .field("token", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxItemParams {
    pub provider: ForgeId,
    #[serde(rename = "ref")]
    pub item: ItemRef,
    /// Asks the provider again instead of answering from the cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxDetailsParams {
    pub provider: ForgeId,
    #[serde(rename = "ref")]
    pub item: ItemRef,
    /// A cached answer at most this old is reused; without it the provider is asked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxThreadParams {
    pub provider: ForgeId,
    #[serde(rename = "ref")]
    pub item: ItemRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxCommentParams {
    pub provider: ForgeId,
    #[serde(rename = "ref")]
    pub item: ItemRef,
    pub body: String,
    /// The GitHub review thread this answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxDiffParams {
    pub provider: ForgeId,
    #[serde(rename = "ref")]
    pub item: ItemRef,
    /// The whole files around each change, from local Git, instead of the provider's patch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_context: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PrAction {
    Merge,
    Squash,
    Rebase,
    Draft,
    Ready,
    Close,
    Reopen,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GithubPrActionParams {
    pub cwd: String,
    pub repo: String,
    pub number: u64,
    pub action: PrAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GithubPrChecksParams {
    pub cwd: String,
    pub repo: String,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubCheckDetailsParams {
    pub cwd: String,
    pub repo: String,
    pub job_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pass,
    Fail,
    Pending,
    Skipping,
    Cancel,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubCheck {
    pub name: String,
    pub workflow: String,
    pub state: CheckState,
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubChecks {
    pub head_oid: String,
    pub checks: Vec<GithubCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubCheckStep {
    pub name: String,
    pub state: CheckState,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GithubAnnotation {
    pub path: String,
    pub line: i64,
    pub message: String,
    pub level: String,
}

/// A job's steps and error annotations; `notice` says when annotations are missing or cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GithubCheckDetails {
    pub steps: Vec<GithubCheckStep>,
    pub annotations: Vec<GithubAnnotation>,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxProject {
    pub path: String,
}

/// `inbox.list`'s filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxQuery {
    pub assigned_to_me: bool,
    pub state: StateFilter,
    #[serde(default)]
    pub search: String,
    /// Only pull requests whose review is requested from the signed-in account itself. GitHub
    /// only: GitLab lists nothing for it.
    #[serde(default)]
    pub review_requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxListParams {
    /// The local projects, whose repositories every provider lists.
    pub projects: Vec<InboxProject>,
    pub query: InboxQuery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Each provider's `next` from an earlier answer to the same projects and query: the list
    /// then holds those providers' next pages only, read without the cache.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cursors: BTreeMap<String, String>,
}

/// Every provider's items, newest first, and each failing provider's error, keyed by its wire
/// name; one provider's failure leaves the others' items. `next` holds, per provider, the cursor
/// of its next page, absent when it listed everything it can; `capped` names, per provider, the
/// searches whose matches pass what the provider can page through.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxList {
    pub items: Vec<InboxItem>,
    pub errors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capped: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub next: BTreeMap<String, String>,
}

/// `inbox.status {provider}`.
pub struct InboxStatus;

impl Method for InboxStatus {
    const NAME: &'static str = "inbox.status";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxForgeParams;
    type Result = ProviderStatus;
}

/// `inbox.configure {provider, url?, token}`: checks and stores a provider's
/// credentials, or deletes them for an empty token.
pub struct InboxConfigure;

impl Method for InboxConfigure {
    const NAME: &'static str = "inbox.configure";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxConfigureParams;
    type Result = ProviderStatus;
}

/// `inbox.item {provider: github, ref, force?}`: one item, from the cache unless forced.
pub struct InboxItemGet;

impl Method for InboxItemGet {
    const NAME: &'static str = "inbox.item";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxItemParams;
    type Result = InboxItem;
}

/// `inbox.details {provider, ref, maxAgeMs?}`.
pub struct InboxDetails;

impl Method for InboxDetails {
    const NAME: &'static str = "inbox.details";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxDetailsParams;
    type Result = ItemDetails;
}

/// `inbox.thread {provider, ref, force?, maxAgeMs?}`.
pub struct InboxThreadGet;

impl Method for InboxThreadGet {
    const NAME: &'static str = "inbox.thread";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxThreadParams;
    type Result = InboxThread;
}

/// `inbox.comment {provider, ref, body, replyTo?}`: posts a comment and returns its URL. A
/// repeated `commandId` joins the post still running, then replays its URL or its `uncertain`
/// failure, for the daemon's lifetime (D87, D97).
pub struct InboxCommentPost;

impl Method for InboxCommentPost {
    const NAME: &'static str = "inbox.comment";
    const ATTRS: Attrs = Attrs::LOCAL_COMMAND;
    type Params = InboxCommentParams;
    type Result = String;
}

/// `inbox.diff {provider, ref, fullContext?, maxAgeMs?}`: a pull request's change.
pub struct InboxDiffGet;

impl Method for InboxDiffGet {
    const NAME: &'static str = "inbox.diff";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxDiffParams;
    type Result = InboxDiff;
}

/// `inbox.github.prAction {cwd, repo, number, action}`: merges, changes or closes a pull request
/// and returns its new state.
pub struct InboxGithubPrAction;

impl Method for InboxGithubPrAction {
    const NAME: &'static str = "inbox.github.prAction";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = GithubPrActionParams;
    type Result = InboxItem;
}

/// `inbox.github.prChecks {cwd, repo, number}`.
pub struct InboxGithubPrChecks;

impl Method for InboxGithubPrChecks {
    const NAME: &'static str = "inbox.github.prChecks";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = GithubPrChecksParams;
    type Result = GithubChecks;
}

/// `inbox.github.checkDetails {cwd, repo, jobId}`.
pub struct InboxGithubCheckDetails;

impl Method for InboxGithubCheckDetails {
    const NAME: &'static str = "inbox.github.checkDetails";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = GithubCheckDetailsParams;
    type Result = GithubCheckDetails;
}

/// `inbox.list {projects, query, force?}`: every provider's items for the projects.
pub struct InboxListGet;

impl Method for InboxListGet {
    const NAME: &'static str = "inbox.list";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxListParams;
    type Result = InboxList;
}

/// What the user has seen (`InboxSeenSchema`, `inbox.ts:67`): whether the first non-empty list
/// seeded it, and each item key's latest seen update, in milliseconds since the Unix epoch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxSeen {
    pub seeded: bool,
    pub items: BTreeMap<String, i64>,
}

/// An item seen at its update `updatedAt` (`InboxSeenEntrySchema`, `inbox.ts:68`). A time that
/// doesn't parse counts as 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxSeenEntry {
    /// The item's key, `<provider>:<identity>`; never empty.
    #[schemars(length(min = 1))]
    pub key: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxSeenMarkParams {
    pub entries: Vec<InboxSeenEntry>,
}

/// An item with whether it is unseen: shown under the saved filters, and, from a provider with
/// notifications, `unread`; from any other, updated after the user last saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxSnapshotItem {
    #[serde(flatten)]
    pub item: InboxItem,
    pub unseen: bool,
}

/// The `inbox` topic's value (`InboxSnapshotSchema`, `inbox.ts:69-72`): the latest poll's items
/// and per-provider errors, the seen state, and the linked sessions' items the list missed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxSnapshot {
    pub items: Vec<InboxSnapshotItem>,
    pub seen: InboxSeen,
    pub errors: BTreeMap<String, String>,
    pub linked_items: Vec<InboxItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxTopicParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxMarkReadParams {
    pub provider: ForgeId,
    /// Items' `notificationId`s, at most 100 (`max_inbox_mark_read`).
    pub notification_ids: Vec<String>,
}

/// What `inbox.markRead` marked: every thread but the ones in `failed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxMarkedRead {
    /// The threads the provider didn't mark read, each with why; they stay unread.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<InboxMarkReadFailure>,
}

/// A notification thread `inbox.markRead` couldn't mark read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxMarkReadFailure {
    pub notification_id: String,
    pub error: BackendError,
}

/// `inbox.markRead {provider, notificationIds}`: marks the account's notification threads read
/// at the provider, as opening them there would. The items read as read from the moment the call
/// arrives, in the `inbox` topic and every list, until the provider's answers agree; a thread
/// whose mark fails reads as unread again. A call that marked none fails with the first thread's
/// error; one that marked some answers the others in `failed`.
pub struct InboxMarkRead;

impl Method for InboxMarkRead {
    const NAME: &'static str = "inbox.markRead";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxMarkReadParams;
    type Result = InboxMarkedRead;
}

/// `inbox.seen.mark {entries}`: moves each key's seen time forward, never back, and answers the
/// resulting seen state (D203).
pub struct InboxSeenMark;

impl Method for InboxSeenMark {
    const NAME: &'static str = "inbox.seen.mark";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxSeenMarkParams;
    type Result = InboxSeen;
}

/// `inbox`: the polled items with their unseen flags, again after each poll and seen change.
/// Opening it starts the daemon's poll.
pub struct InboxTopic;

impl Topic for InboxTopic {
    const NAME: &'static str = "inbox";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxTopicParams;
    type Snapshot = InboxSnapshot;
    type Event = InboxSnapshot;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxMediaFetchParams {
    /// An HTTPS GitHub attachment, GitHub user content or GitHub S3 URL, at most 8,192 bytes
    /// (`max_url_bytes`).
    pub url: String,
}

/// A fetched media file, held as a blob this client reads with `blobs.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxMedia {
    pub blob_id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxMediaReleaseParams {
    pub blob_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxMediaReleased {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LinksPreviewParams {
    /// A public `http` or `https` page, at most 8,192 bytes (`max_url_bytes`).
    pub url: String,
}

/// A page's title and icon; either is `null` when the page has none the preview could read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreview {
    pub title: Option<String>,
    /// A `data:` URL of a PNG, JPEG, GIF, WebP or ICO icon.
    pub favicon_data_url: Option<String>,
}

/// `inbox.media.fetch {url}`: downloads an image or other file an inbox item links to into a
/// blob this client may read with `blobs.read` for two minutes, or until it releases it. At most
/// eight such blobs, fetching or held, exist at once (`inbox_media_blobs`); a ninth is refused
/// before anything is fetched.
pub struct InboxMediaFetch;

impl Method for InboxMediaFetch {
    const NAME: &'static str = "inbox.media.fetch";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxMediaFetchParams;
    type Result = InboxMedia;
}

/// `inbox.media.release {blobId}`: drops a fetched blob this client holds; any other id changes
/// nothing.
pub struct InboxMediaRelease;

impl Method for InboxMediaRelease {
    const NAME: &'static str = "inbox.media.release";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = InboxMediaReleaseParams;
    type Result = InboxMediaReleased;
}

/// `links.preview {url}`: a public page's title and icon, read without sending any credential.
pub struct LinksPreview;

impl Method for LinksPreview {
    const NAME: &'static str = "links.preview";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = LinksPreviewParams;
    type Result = LinkPreview;
}
