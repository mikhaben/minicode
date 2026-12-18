//! Project search (part 3 task 4.3; behavior `MC/host/modules/workspace/search.ts`).
//!
//! `search.project` runs one search and answers with its final state; the `search` topic follows
//! the state of the search registered under a `searchId` as it grows. Cancel a search with the
//! protocol's `cancel` frame on its `search.project` request (D86).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::traits::{Attrs, Method, Topic, TopicKind};

fn is_false(value: &bool) -> bool {
    !*value
}

/// `search.project`: searches the files of `root` for `query` and answers once the search ends,
/// with its final state. The search is registered under `searchId`: a running search with the
/// same id ends `cancelled` with no matches and this one takes its place, its subscribers
/// included. A `cancel` frame on this request ends the search `cancelled` with no matches; the
/// request itself is answered `cancelled` at once.
///
/// Inside a Git repository the search is `git grep` over tracked and untracked files that aren't
/// ignored, skipping binary files; `regex` is an extended regular expression. When Git fails (not
/// a repository, a bad pathspec), the files `files.listProjectFiles` lists are scanned instead:
/// plain text only (a `regex` search finds nothing), UTF-8 files of at most 512 KiB without a
/// NUL byte. At most 500 matches, and at most 4 MiB of Git output, are read; past either,
/// `truncated` is set. A blank query ends `done` with no matches. A `root` that isn't a directory,
/// or any other failure, ends `error` with the failure's message. Fails `unavailable` while the
/// daemon stops.
pub struct SearchProject;

impl Method for SearchProject {
    const NAME: &'static str = "search.project";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SearchParams;
    type Result = SearchState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchParams {
    #[schemars(length(min = 1))]
    pub search_id: String,
    /// An absolute folder, or one starting with `~`.
    pub root: String,
    pub query: String,
    pub options: SearchOptions,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    #[serde(default, skip_serializing_if = "is_false")]
    pub case_sensitive: bool,
    /// The match has no letter, digit or `_` right before or after it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub whole_word: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub regex: bool,
    /// Comma-separated globs: only paths they match are searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    /// Comma-separated globs: paths they match are not searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<String>,
}

/// `search`: the state of the search registered under `searchId`, whole in every item, an item
/// whenever it changes; a subscriber that falls behind gets the latest state. An id with no
/// search yet is `pending` until `search.project` starts one, so a client may subscribe first.
/// A later search under the same id continues the same subscription. A finished search stays
/// while it has subscribers. Cursors are revisions within this boot.
pub struct SearchTopic;

impl Topic for SearchTopic {
    const NAME: &'static str = "search";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SearchRef;
    type Snapshot = SearchState;
    type Event = SearchState;
}

/// Names one search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchRef {
    #[schemars(length(min = 1))]
    pub search_id: String,
}

/// Where a search is: `pending` until one starts under the id, `running`, then `done`,
/// `cancelled` (replaced by a later search or cancelled, with no matches) or `error` (`error`
/// says why).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchStatus {
    Pending,
    Running,
    Done,
    Cancelled,
    Error,
    #[serde(other)]
    Unknown,
}

/// A search's cumulative state: the matches so far, in the order they were found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchState {
    pub status: SearchStatus,
    pub matches: Vec<SearchMatch>,
    /// Matches or files were left out: past 500 matches, 4 MiB of Git output or the project
    /// file listing's limit.
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    /// `root` with `~` expanded, joined with `relative`.
    pub path: String,
    /// `/`-separated, relative to `root`.
    pub relative: String,
    /// 1-based.
    pub line: u64,
    /// The 1-based UTF-8 byte column of the first match in the line, compared lowercased unless
    /// `caseSensitive`; 1 for a `regex` search or when the column can't be told.
    pub column: u64,
    /// The matching line, without its line ending.
    pub preview: String,
}
