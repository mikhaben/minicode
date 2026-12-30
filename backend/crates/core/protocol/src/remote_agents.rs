//! Remote subagents: starting, steering, stopping, and returning changes from a child session
//! that runs on another connected machine.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::{AppId, HarnessId};
use super::jobs::TransferPartMeta;
use super::sessions::RuntimeMode;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// Capability advertised by daemons that can host or orchestrate remote subagents.
pub const REMOTE_AGENTS_CAPABILITY: &str = "remote-agents-v1";

/// `remoteAgents.preflight`: bridge-only check before uploading source for a remote child.
pub struct RemoteAgentsPreflight;

impl Method for RemoteAgentsPreflight {
    const NAME: &'static str = "remoteAgents.preflight";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentPreflightParams;
    type Result = RemoteAgentPreflightResult;
}

/// `remoteAgents.source.have`: bridge-only query for commits already present in the runner repo.
pub struct RemoteAgentsSourceHave;

impl Method for RemoteAgentsSourceHave {
    const NAME: &'static str = "remoteAgents.source.have";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentSourceHaveParams;
    type Result = RemoteAgentSourceHaveResult;
}

/// `remoteAgents.source.put`: bridge-only chunked upload of a source bundle for a remote child.
pub struct RemoteAgentsSourcePut;

impl Method for RemoteAgentsSourcePut {
    const NAME: &'static str = "remoteAgents.source.put";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentSourcePutParams;
    type Result = RemoteAgentSourcePutResult;
}

/// `remoteAgents.prepare`: bridge-only checkout preparation, session creation and first prompt.
pub struct RemoteAgentsPrepare;

impl Method for RemoteAgentsPrepare {
    const NAME: &'static str = "remoteAgents.prepare";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentPrepareParams;
    type Result = RemoteAgentPrepareResult;
}

/// `remoteAgents.turn.send`: bridge-only follow-up prompt delivery checking limit and worktree state.
pub struct RemoteAgentsTurnSend;

impl Method for RemoteAgentsTurnSend {
    const NAME: &'static str = "remoteAgents.turn.send";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentTurnSendParams;
    type Result = RemoteAgentTurnSendResult;
}

/// `remoteAgents.turn.stop`: bridge-only stop for a running remote child turn.
pub struct RemoteAgentsTurnStop;

impl Method for RemoteAgentsTurnStop {
    const NAME: &'static str = "remoteAgents.turn.stop";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentTurnStopParams;
    type Result = RemoteAgentTurnStopResult;
}

/// `remoteAgents.snapshot`: bridge-only snapshot and validation of a finished remote child turn.
pub struct RemoteAgentsSnapshot;

impl Method for RemoteAgentsSnapshot {
    const NAME: &'static str = "remoteAgents.snapshot";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentSnapshotParams;
    type Result = RemoteAgentSnapshotResult;
}

/// `remoteAgents.bundle.get`: bridge-only chunked reader for a validated return bundle.
pub struct RemoteAgentsBundleGet;

impl Method for RemoteAgentsBundleGet {
    const NAME: &'static str = "remoteAgents.bundle.get";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentBundleGetParams;
    type Result = RemoteAgentBundleGetResult;
}

/// `remoteAgents.return.ack`: bridge-only acknowledgement once origin stored the returned commit.
pub struct RemoteAgentsReturnAck;

impl Method for RemoteAgentsReturnAck {
    const NAME: &'static str = "remoteAgents.return.ack";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentReturnAckParams;
    type Result = RemoteAgentReturnAckResult;
}

/// `remoteAgents.archive`: bridge-only archive and safe worktree release for a remote child.
pub struct RemoteAgentsArchive;

impl Method for RemoteAgentsArchive {
    const NAME: &'static str = "remoteAgents.archive";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = RemoteAgentArchiveParams;
    type Result = RemoteAgentArchiveResult;
}

/// `remoteAgents.status`: runner status for remote subagents (consent, limit, active children, harnesses).
pub struct RemoteAgentsStatus;

impl Method for RemoteAgentsStatus {
    const NAME: &'static str = "remoteAgents.status";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = RemoteAgentStatusParams;
    type Result = RemoteAgentStatusResult;
}

/// `remoteAgents.list`: list remote child links owned by this daemon.
pub struct RemoteAgentsList;

impl Method for RemoteAgentsList {
    const NAME: &'static str = "remoteAgents.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = RemoteAgentListParams;
    type Result = RemoteAgentListResult;
}

/// `remoteAgents.discardCheckout`: user-only forced release of an unreturned remote checkout.
pub struct RemoteAgentsDiscardCheckout;

impl Method for RemoteAgentsDiscardCheckout {
    const NAME: &'static str = "remoteAgents.discardCheckout";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = RemoteAgentDiscardCheckoutParams;
    type Result = RemoteAgentDiscardCheckoutResult;
}

/// `remoteAgents.active`: value topic of live remote child links for an app.
pub struct RemoteAgentsActiveTopic;

impl Topic for RemoteAgentsActiveTopic {
    const NAME: &'static str = "remoteAgents.active";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = RemoteAgentActiveParams;
    type Snapshot = RemoteAgentListResult;
    type Event = RemoteAgentListResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentPreflightParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub workspace_key: String,
    pub harness: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentPreflightResult {
    pub ok: bool,
    pub ready_harnesses: Vec<HarnessId>,
    pub resolved_model: String,
    pub active_count: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSourceHaveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub workspace_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSourceHaveResult {
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSourcePutParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub workspace_key: String,
    pub source: TransferPartMeta,
    pub offset: u64,
    pub data_base64: String,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSourcePutResult {
    pub next_offset: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentPrepareParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub origin_env: String,
    pub workspace_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_key: Option<String>,
    pub start_commit: String,
    pub branch_name: String,
    pub title: String,
    pub prompt: String,
    pub harness: HarnessId,
    pub model: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub create_command_id: String,
    pub send_command_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentPrepareResult {
    pub session_id: String,
    pub project_id: String,
    pub worktree_cwd: String,
    pub branch_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnSendParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub session_id: String,
    pub text: String,
    pub command_id: String,
    #[serde(default)]
    pub steer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnSendResult {
    pub session_id: String,
    pub steered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnStopParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_turn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_command_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnStopResult {
    pub session_id: String,
    pub stopped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSnapshotParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub turn_id: String,
    pub start_commit: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub have: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSnapshotStatus {
    Ready,
    NoChanges,
    Refused,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSnapshotResult {
    pub status: RemoteSnapshotStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub changed_files: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentBundleGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub turn_id: String,
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentBundleGetResult {
    pub data_base64: String,
    pub next_offset: u64,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReturnAckParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    pub turn_id: String,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReturnAckResult {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentArchiveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub caller_is_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentArchiveResult {
    pub archived: bool,
    pub checkout_released: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDiscardCheckoutParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub child_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDiscardCheckoutResult {
    pub child_id: String,
    pub discard_requested: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentStatusParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentActiveChild {
    pub child_id: String,
    pub session_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentStatusResult {
    pub accept_remote: bool,
    pub limit: u32,
    pub active_count: u32,
    pub active_children: Vec<RemoteAgentActiveChild>,
    pub ready_harnesses: Vec<HarnessId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentActiveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteChildState {
    Preparing,
    Running,
    Idle,
    Offline,
    WaitingForUser,
    Stopped,
    Failed,
    Archiving,
    Archived,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentLink {
    pub child_id: String,
    pub app: AppId,
    pub parent_session_id: String,
    pub origin_env: String,
    pub remote_env: String,
    pub machine_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_id: Option<String>,
    pub title: String,
    pub harness: HarnessId,
    pub model: String,
    pub start_commit: String,
    pub dirty_start: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_observed_turn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_returned_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_branch: Option<String>,
    pub state: RemoteChildState,
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub kept_on_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentListResult {
    pub children: Vec<RemoteAgentLink>,
}
