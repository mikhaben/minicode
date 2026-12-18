//! Text runs: one-shot prompts a harness answers outside any session, such as a title, a branch
//! name or commit or PR text (`MC/host/modules/sessions/textRuns.ts`,
//! `MC/src/shared/contracts/backend/sessions.ts:275,308-329`). A run lives in the daemon's memory
//! for its lifetime; clients follow it through the `text.run` topic, whose items are the run's
//! whole view with its events already folded into blocks (D70, D95).

use std::collections::BTreeMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::HarnessId;
use super::sessions::Block;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// `text.run`: queues a text run. The run's id is the request's `commandId`, and the answer comes
/// as soon as the run is queued; the run then waits for the runs before it on the same harness,
/// one at a time. The same `commandId` with the same params answers the same run again; with
/// other params it fails `conflict` with reason `command_signature_mismatch`. Fails `bad_request`
/// for a relative `cwd` (`path_not_absolute`) or one that isn't a directory (`not_a_directory`),
/// `not_found` for a `cwd` that doesn't exist, `unsupported` for a harness without a text runner,
/// `busy` (`update_reserved`) while an update is reserved, and `unavailable` while the daemon
/// stops.
pub struct TextRun;

impl Method for TextRun {
    const NAME: &'static str = "text.run";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = TextRunParams;
    type Result = TextRunStarted;
}

/// How long a text run may take: the harness's own limit, or 90 s for a run that reads a whole
/// diff, such as commit or PR text. A value from a newer peer takes the harness's own limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TextRunTimeout {
    #[default]
    Default,
    Git,
    #[serde(other)]
    Unknown,
}

fn ephemeral_default() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRunParams {
    pub harness: HarnessId,
    /// A model of the harness, by the app's id or the harness's own; absent takes the harness's
    /// text model (Haiku for Claude Code).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 200))]
    pub model: Option<String>,
    /// At most 20 settings, as in `sessions.create`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("maxProperties" = 20))]
    pub model_settings: BTreeMap<String, String>,
    /// An absolute path to an existing directory.
    #[schemars(length(min = 1, max = 4096))]
    pub cwd: String,
    #[schemars(length(min = 1))]
    pub prompt: String,
    /// What the run is for, such as `title`, `branch`, `commit` or `pr`: 1 to 64 characters of
    /// `a-z`, `0-9`, `_` and `-`. It names the run's work lease, and an account refusal names the
    /// run by it.
    #[schemars(length(min = 1, max = 64), pattern(r"^[a-z0-9_-]+$"))]
    pub purpose: String,
    /// The harness keeps nothing of the run's thread where it can; `false` keeps a thread a later
    /// run's `threadId` continues.
    #[serde(default = "ephemeral_default")]
    pub ephemeral: bool,
    #[serde(default)]
    pub timeout: TextRunTimeout,
    /// A thread an earlier run of the same harness reported, to continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 200))]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRunStarted {
    pub run_id: String,
}

/// `text.cancel`: stops a queued or running text run, and answers once a started run's process
/// has stopped. Idempotent: a run that already ended answers `cancelled: false` with reason
/// `already_finished`. Fails `not_found` for an unknown run.
pub struct TextCancel;

impl Method for TextCancel {
    const NAME: &'static str = "text.cancel";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TextRunRef;
    type Result = TextCancelResult;
}

/// Names one text run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRunRef {
    #[schemars(length(min = 1, max = 128))]
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextCancelResult {
    /// The run was queued or running, and now ends with `error` "Text run cancelled".
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TextCancelReason>,
}

/// Why a cancel changed nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextCancelReason {
    AlreadyFinished,
    #[serde(other)]
    Unknown,
}

/// `text.run`: one text run as it goes. Every item, the first included, is the run's whole view;
/// streamed output is batched for 120 ms, as a session's is. Cursors are the view's revision
/// within this boot. An unknown run ends the subscription `not_found`.
pub struct TextRunTopic;

impl Topic for TextRunTopic {
    const NAME: &'static str = "text.run";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TextRunRef;
    type Snapshot = TextRunView;
    type Event = TextRunView;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TextRunStatus {
    /// Waiting for earlier runs on the same harness.
    Queued,
    Running,
    Done,
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextRunView {
    pub run_id: String,
    /// The `purpose` the run was started with.
    pub purpose: String,
    pub status: TextRunStatus,
    /// The message text so far; once `done`, the run's answer.
    pub text: String,
    /// Everything the run streamed, folded into transcript blocks: messages, reasoning, tools,
    /// status lines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Arc<Block>>,
    /// Why the run ended with `error`; "Text run cancelled" for a cancelled one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The harness's thread for the run, which a later run's `threadId` continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_thread_id: Option<String>,
}
