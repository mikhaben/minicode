//! The workspace's Git and GitHub methods (part 3 task 4.2; behavior `MC/host/modules/workspace/
//! git.ts`, `github.ts`).
//!
//! `cwd` is a folder inside a working copy, absolute or starting with `~`. A `relative` path is
//! the file's path from `cwd`, `/`-separated, never absolute and never holding `..`
//! (`bad_request`, reason `path_invalid`); Git reads it literally, so `*` or `?` name only that
//! file. Methods that need a repository fail `bad_request` with reason `not_a_repository` outside
//! one. A Git command that fails otherwise is `internal` with Git's message. Every method is
//! callable by the webview and forwarded to a remote environment; none is a command, since
//! repeating one changes nothing a first run didn't (D87).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::traits::{Attrs, Method};

/// One working copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCwdParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
}

/// One file of a working copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitFileParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub relative: String,
}

/// A change that Git made; the new state is what `git.diffIndex` reads next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitDone {}

/// `git.diffIndex`: the working copy's changes, staged and unstaged, with its branch and, unless
/// `sync` is false, how it stands against its remote. Each section, staged and unstaged, lists at
/// most 1,000 files (`git_changed_files`); past that `truncated` is set and the totals count
/// every changed file. Outside a repository the lists are empty.
pub struct GitDiffIndexMethod;

impl Method for GitDiffIndexMethod {
    const NAME: &'static str = "git.diffIndex";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitDiffIndexParams;
    type Result = GitDiffIndex;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffIndexParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    /// Reads the remote, upstream and ahead/behind counts too; true when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffIndex {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The HEAD commit; absent before the first commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub files: Vec<GitChangedFile>,
    pub additions: u64,
    pub deletions: u64,
    pub truncated: bool,
    /// Every changed file, listed or not.
    pub total: u64,
    pub staged_total: u64,
    pub unstaged_total: u64,
    #[serde(flatten)]
    pub sync: GitSync,
}

/// How a working copy stands against its remote; zero and absent without `sync`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitSync {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The branch's upstream, as `remote/branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    /// Commits HEAD has that its upstream, or else the remote's default branch, lacks.
    pub ahead: u64,
    pub behind: u64,
    pub ahead_of_default: u64,
    /// Some remote branch contains HEAD.
    pub head_pushed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitChangedFile {
    pub path: String,
    pub relative: String,
    pub status: GitFileStatus,
    pub additions: u64,
    pub deletions: u64,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GitFileStatus {
    Modified,
    Added,
    Deleted,
    Untracked,
    #[serde(other)]
    Unknown,
}

/// `git.diffStats`: how many files differ from HEAD, untracked ones included, and their lines.
pub struct GitDiffStatsMethod;

impl Method for GitDiffStatsMethod {
    const NAME: &'static str = "git.diffStats";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDiffStats;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffStats {
    pub files: u64,
    pub additions: u64,
    pub deletions: u64,
}

/// `git.fileDiff`: a file's two sides: HEAD and the index when `staged`, else the index and the
/// working tree. A side holding NUL or over 8 MiB is sent empty, with `binary` or `tooLarge` set.
pub struct GitFileDiffMethod;

impl Method for GitFileDiffMethod {
    const NAME: &'static str = "git.fileDiff";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitFileDiffParams;
    type Result = GitFileDiff;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitFileDiffParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub relative: String,
    pub staged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitFileDiff {
    pub path: String,
    pub relative: String,
    pub status: GitFileStatus,
    pub original: String,
    pub current: String,
    pub binary: bool,
    pub too_large: bool,
}

/// `git.history`: up to `limit` commits (200 when absent, at most 500, `git_history_commits`)
/// reachable from HEAD, its upstream and the remote's default branch, newest first in
/// topological order. Outside a repository the list is empty. The answer's `next` is present
/// while more commits follow; `after` set to it lists the next page, walked from the same tips
/// as the first page, so commits made between the calls neither shift nor repeat a page.
pub struct GitHistoryMethod;

impl Method for GitHistoryMethod {
    const NAME: &'static str = "git.history";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitHistoryParams;
    type Result = GitHistory;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHistoryParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 500))]
    pub limit: Option<u32>,
    /// The `next` of an earlier answer: list the commits after the ones it covered. A tip that
    /// is not a full commit id fails `bad_request` with `commit_invalid`; one the repository no
    /// longer has fails `not_found` with `commit_not_found`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<GitHistoryCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHistory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    pub commits: Vec<GitCommit>,
    /// Where the next page starts; absent when the history ends with these commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<GitHistoryCursor>,
}

/// A page boundary of `git.history`: the commit ids the first page was walked from, and how many
/// commits of that walk the pages so far listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHistoryCursor {
    #[schemars(length(max = 3))]
    pub tips: Vec<String>,
    pub skip: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommit {
    pub sha: String,
    pub short_sha: String,
    pub parents: Vec<String>,
    pub author: String,
    /// The author's email as Git recorded it; empty when Git has none.
    #[serde(default)]
    pub author_email: String,
    /// Seconds since the Unix epoch.
    pub timestamp: i64,
    pub subject: String,
    pub refs: Vec<GitRef>,
    /// HEAD points at this commit.
    pub head: bool,
}

/// `git.commitAuthors`: the code-host accounts of commit authors, by email, for the working copy
/// at `cwd`. Emails are matched case-insensitively and returned lower-cased; at most 500
/// (`emails`). Only resolved emails are listed. Answers come from a cache per requested folder,
/// kept until the daemon restarts, that asks the code host at most once per 10 minutes and
/// refreshes after 24 hours or when a requested email is not yet known. A checkout whose remote
/// is not on GitHub, or any code-host failure with nothing cached, fails with that host's error:
/// `internal` with `gh`'s message when it cannot name the repository, `unavailable` when `gh` is
/// missing or its API read fails, with reason `rate_limited` for a rate limit. More than 500
/// emails fail `limit_exceeded`.
pub struct GitCommitAuthorsMethod;

impl Method for GitCommitAuthorsMethod {
    const NAME: &'static str = "git.commitAuthors";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCommitAuthorsParams;
    type Result = GitCommitAuthors;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitAuthorsParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(max = 500))]
    pub emails: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitAuthors {
    pub authors: Vec<GitCommitAuthor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitAuthor {
    /// Lower-cased.
    pub email: String,
    /// The account name on the code host, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    pub avatar_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitRef {
    pub name: String,
    pub kind: GitRefKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GitRefKind {
    Local,
    Remote,
    Tag,
    #[serde(other)]
    Unknown,
}

/// `git.commitFiles`: the files a commit changed against its first parent. `sha` is 4 to 40 hex
/// digits (`bad_request`, reason `commit_invalid`); an unknown commit fails `not_found`, reason
/// `commit_not_found`.
pub struct GitCommitFilesMethod;

impl Method for GitCommitFilesMethod {
    const NAME: &'static str = "git.commitFiles";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCommitParams;
    type Result = GitCommitFiles;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitFiles {
    pub files: Vec<GitChangedFile>,
}

/// `git.commitDetails`: a commit's message body and its committer. `sha` is 4 to 40 or 64 hex
/// digits (`bad_request`, reason `commit_invalid`); an unknown commit fails `not_found`, reason
/// `commit_not_found`.
pub struct GitCommitDetailsMethod;

impl Method for GitCommitDetailsMethod {
    const NAME: &'static str = "git.commitDetails";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCommitParams;
    type Result = GitCommitDetails;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDetails {
    /// The message after its title, line breaks kept; empty when the message is only a title.
    /// At most 19,000 bytes.
    pub body: String,
    /// The body was cut at 19,000 bytes.
    #[serde(default)]
    pub truncated: bool,
    pub committer: GitCommitter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitter {
    pub name: String,
    /// As Git recorded it; empty when Git has none.
    #[serde(default)]
    pub email: String,
    /// Seconds since the Unix epoch.
    pub timestamp: i64,
}

/// `git.commitFileDiff`: a file before and after a commit, as `git.fileDiff` shows it.
pub struct GitCommitFileDiffMethod;

impl Method for GitCommitFileDiffMethod {
    const NAME: &'static str = "git.commitFileDiff";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCommitFileParams;
    type Result = GitFileDiff;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitFileParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub sha: String,
    #[schemars(length(min = 1))]
    pub relative: String,
}

/// `git.stageFile`: stages one file, a deletion included.
pub struct GitStageFileMethod;

impl Method for GitStageFileMethod {
    const NAME: &'static str = "git.stageFile";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitFileParams;
    type Result = GitDone;
}

/// `git.stageContents`: stages `contents` as the file's new version, keeping its mode, without
/// touching the working tree (a partial stage). At most 8 MiB (`max_text_file_bytes`).
pub struct GitStageContentsMethod;

impl Method for GitStageContentsMethod {
    const NAME: &'static str = "git.stageContents";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitStageContentsParams;
    type Result = GitDone;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitStageContentsParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub relative: String,
    pub contents: String,
}

/// `git.stageAll`: stages every change under `cwd`, untracked files included.
pub struct GitStageAllMethod;

impl Method for GitStageAllMethod {
    const NAME: &'static str = "git.stageAll";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.unstageFile`: takes one file out of the index, keeping the working tree.
pub struct GitUnstageFileMethod;

impl Method for GitUnstageFileMethod {
    const NAME: &'static str = "git.unstageFile";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitFileParams;
    type Result = GitDone;
}

/// `git.unstageAll`: takes everything under `cwd` out of the index.
pub struct GitUnstageAllMethod;

impl Method for GitUnstageAllMethod {
    const NAME: &'static str = "git.unstageAll";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.discardFile`: restores a tracked file's working copy from the index, so a staged version
/// stays; removes an untracked file or folder.
pub struct GitDiscardFileMethod;

impl Method for GitDiscardFileMethod {
    const NAME: &'static str = "git.discardFile";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitFileParams;
    type Result = GitDone;
}

/// `git.discardAll`: restores every tracked file's working copy from the index and removes the
/// untracked files Git lists, with the folders they leave empty. Staged contents, ignored files
/// and nested repositories stay.
pub struct GitDiscardAllMethod;

impl Method for GitDiscardAllMethod {
    const NAME: &'static str = "git.discardAll";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.commit`: commits the index with `message`, or amends HEAD. An empty message fails
/// `bad_request`, reason `message_empty`; a failed signature says how to make signing work
/// without a terminal.
pub struct GitCommitMethod;

impl Method for GitCommitMethod {
    const NAME: &'static str = "git.commit";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCommitMessageParams;
    type Result = GitDone;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitMessageParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    pub message: String,
    pub amend: bool,
}

/// `git.headMessage`: HEAD's full message. Fails `bad_request`, reason `no_commits`, before the
/// first commit.
pub struct GitHeadMessageMethod;

impl Method for GitHeadMessageMethod {
    const NAME: &'static str = "git.headMessage";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitHeadMessage;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHeadMessage {
    pub message: String,
}

/// `git.stagedContext`: what a commit message is written from: the staged changes, or with none
/// staged every change against HEAD with the untracked files named. Fails `bad_request`, reason
/// `nothing_to_summarize`, when nothing changed.
pub struct GitStagedContextMethod;

impl Method for GitStagedContextMethod {
    const NAME: &'static str = "git.stagedContext";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitStagedContext;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitStagedContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub summary: String,
    pub patch: String,
}

/// `git.rangeContext`: what a pull request is written from: the branch's commits and diff against
/// the default branch. Fails `bad_request` with reason `detached_head`, `no_default_branch` or
/// `nothing_to_summarize`.
pub struct GitRangeContextMethod;

impl Method for GitRangeContextMethod {
    const NAME: &'static str = "git.rangeContext";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitRangeContext;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitRangeContext {
    pub base: String,
    pub head: String,
    pub commit_summary: String,
    pub diff_summary: String,
    pub diff_patch: String,
}

/// `git.push`: pushes the current branch to the one branch Git's configuration names. The remote
/// is `branch.<b>.pushRemote`, else `remote.pushDefault`, else `branch.<b>.remote`, else
/// `origin` or the first remote; `push.default` (unset: `simple`) picks the branch there, and
/// `matching` pushes only the current branch. A branch without an upstream pushes to its own name
/// and sets it as the upstream. It runs `git push [-u] -- <remote> HEAD:refs/heads/<branch>`, so
/// neither `push.default` nor a remote's push refspecs can add branches. Refusals are
/// `bad_request` before anything is pushed: `push_disabled` for `nothing`,
/// `upstream_name_mismatch` for `simple` and a differently named upstream on the same remote,
/// `upstream_remote_mismatch`, `ambiguous_upstream`, `invalid_push_default`,
/// `invalid_push_remote`, `local_push_remote`, `mirror_remote`, `no_upstream`, `no_remote`,
/// `detached_head` and `not_a_repository`. Nothing is ever forced or deleted.
pub struct GitPushMethod;

impl Method for GitPushMethod {
    const NAME: &'static str = "git.push";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.pull`: fast-forwards the branch from its upstream. Fails `bad_request`, reason
/// `no_upstream`, without one.
pub struct GitPullMethod;

impl Method for GitPullMethod {
    const NAME: &'static str = "git.pull";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.sync`: with an upstream, pulls (merging when the histories diverged), then pushes as
/// `git.push` does. Validates the push target before pulling, so a refused push changes nothing.
pub struct GitSyncMethod;

impl Method for GitSyncMethod {
    const NAME: &'static str = "git.sync";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitDone;
}

/// `git.prStatus`: the GitHub pull request of the current branch, an open one first; absent when
/// there is none or `gh` can't tell. A detached HEAD, which no pull request heads, fails
/// `bad_request` with reason `detached_head`.
pub struct GitPrStatusMethod;

impl Method for GitPrStatusMethod {
    const NAME: &'static str = "git.prStatus";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitPrStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<GitPr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `open`, `closed` or `merged`, lowercase.
    pub state: String,
}

/// `git.prCreate`: opens a GitHub pull request through `gh` and returns its URL. An empty title
/// fails `bad_request`, reason `title_empty`; without `gh` it fails `unavailable`, reason
/// `gh_not_installed`.
pub struct GitPrCreateMethod;

impl Method for GitPrCreateMethod {
    const NAME: &'static str = "git.prCreate";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitPrCreateParams;
    type Result = GitPrCreated;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPrCreateParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    pub title: String,
    pub body: String,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPrCreated {
    pub url: String,
}

/// `git.branches`: the local branches, then remote branches with no local one, the current branch
/// first. Outside a repository the list is empty.
pub struct GitBranchesMethod;

impl Method for GitBranchesMethod {
    const NAME: &'static str = "git.branches";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCwdParams;
    type Result = GitBranches;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranches {
    /// The current branch, or HEAD's short commit when detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub detached: bool,
    pub branches: Vec<GitBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranch {
    pub name: String,
    pub current: bool,
    /// The remote of a branch only the remote has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The other worktree this branch is checked out in, which Git won't check it out beside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

/// `git.checkout`: switches to branch `name`, tracking `remote`'s branch, or the remote branch of
/// that name when no local one exists. Fails `bad_request` with reason `branch_name_empty` or
/// `branch_name_invalid`, `not_found` with reason `branch_not_found`, and `conflict` with reason
/// `local_changes` when uncommitted changes would be overwritten. While it runs, the checkout `cwd`
/// lies in is held, without the repository's other worktrees: it fails `busy` with reason
/// `sessions_running`, a message naming them, while sessions working in that checkout run a turn,
/// and `branch_switch_in_progress` while another switch holds it, and with the listing's error,
/// switching nothing, when Git can't list the repository's worktrees.
pub struct GitCheckoutMethod;

impl Method for GitCheckoutMethod {
    const NAME: &'static str = "git.checkout";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitCheckoutParams;
    type Result = GitBranchName;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchName {
    /// The branch now checked out, as Git normalized its name.
    pub branch: String,
}

/// `git.createBranch`: creates branch `name` at HEAD and switches to it. Fails as `git.checkout`
/// does, and `conflict` with reason `branch_exists`.
pub struct GitCreateBranchMethod;

impl Method for GitCreateBranchMethod {
    const NAME: &'static str = "git.createBranch";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitBranchParams;
    type Result = GitBranchName;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    pub name: String,
}

/// `git.stash`: stashes every change, untracked files included, under `message` when given.
pub struct GitStashMethod;

impl Method for GitStashMethod {
    const NAME: &'static str = "git.stash";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = GitStashParams;
    type Result = GitDone;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitStashParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
