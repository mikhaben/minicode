//! `agent.call`: one action of the agent CLI, called by an agent connection whose `hello` carried
//! its turn's grant (D237). The action's own failures are replies, not wire errors, so the CLI
//! prints them as they are. `agents.watching`: the sessions a session started or watches, whose
//! approvals and questions a client shows inside it for the user to answer. `agents.active`: the
//! attached sessions at work on this machine, with the attached sessions between each and its root.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::common::{AppId, HarnessId};
use super::sessions::{
    Actor, Attributes, HostSessionSummary, LastUserChange, LatestTurn, SessionAttention,
    SessionStatus,
};
use super::traits::{Attrs, Method, Topic, TopicKind};

/// Runs `action` with `input` as the granted session. Socket only, local only, and not a
/// `command`: an effectful action replays by `requestId` through the agent's own receipts.
pub struct AgentCall;

impl Method for AgentCall {
    const NAME: &'static str = "agent.call";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = AgentCallParams;
    type Result = AgentReply;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCallParams {
    /// An action `help` lists, such as `sessions.read`.
    pub action: String,
    pub input: Map<String, Value>,
    /// 1-128 of `A-Z a-z 0-9 _ -`. The same id with the same action and input replays an
    /// effectful action's reply instead of running it again.
    pub request_id: String,
}

/// The action's outcome: `{ok: true, requestId, result}` or
/// `{ok: false, requestId, code, error, data?}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentReply {
    pub ok: bool,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl AgentReply {
    pub fn success(request_id: &str, result: Value) -> AgentReply {
        AgentReply {
            ok: true,
            request_id: request_id.to_owned(),
            result: Some(result),
            code: None,
            error: None,
            data: None,
        }
    }

    pub fn failure(
        request_id: &str,
        code: AgentErrorCode,
        error: impl Into<String>,
        data: Option<Value>,
    ) -> AgentReply {
        AgentReply {
            ok: false,
            request_id: request_id.to_owned(),
            result: None,
            code: Some(code),
            error: Some(error.into()),
            data,
        }
    }
}

/// Why an action failed (`MC/src/features/agent-app/model/agentSessionTypes.ts:7-19`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentErrorCode {
    /// No active Minicode agent turn holds the grant.
    Unauthorized,
    /// The action, a field or the session is outside the caller's access.
    Forbidden,
    NotFound,
    Busy,
    /// A policy limit: the message names it and the value asked for.
    Limit,
    Unsupported,
    /// The session or pending request changed.
    StaleRequest,
    /// The request id was used with another action or input.
    RequestConflict,
    /// The call may have run; the same request id never runs it twice.
    Uncertain,
    Blocked,
    InvalidInput,
    #[serde(other)]
    Unknown,
}

/// `agents.watching`: the sessions session `sessionId` started through the agent CLI or watches,
/// the whole list again on each change; an archived one leaves the list while its watch stays
/// (D364), an unknown session lists none, and so does another app's (D323). Only the user answers
/// their approvals and questions (D237): a client follows each one's `session` topic and answers
/// with `sessions.approve` or `sessions.answer` naming that session, as in the session itself.
/// Cursors are counts within this boot.
pub struct AgentsWatching;

impl Topic for AgentsWatching {
    const NAME: &'static str = "agents.watching";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = AgentsWatchingParams;
    type Snapshot = WatchedSessions;
    type Event = WatchedSessions;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentsWatchingParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedSessions {
    /// Children first, in the order they were started, then the other sessions it started or
    /// watches, leaving out archived ones (D364).
    pub sessions: Vec<WatchedSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedSession {
    pub session_id: String,
    pub relation: WatchRelation,
    /// Its outcomes and attention reach the watching session as reports.
    pub reports: bool,
    /// The session as its row shows it; absent once it is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<WatchedRow>,
    /// What is left of a deleted session the watching session knew (D309); it takes no more
    /// work and has no row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tombstone: Option<WatchedTombstone>,
    /// Present when this child session runs on another connected machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<WatchedRemote>,
}

/// Remote machine routing metadata for a child running on another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedRemote {
    pub environment_id: String,
    pub machine_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub state: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub offline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<i64>,
}

/// A deleted watched session as its watcher last knew it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedTombstone {
    /// Its title when it was deleted.
    pub title: String,
    /// When it was created, in ms since the Unix epoch, which places its row; always present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    /// In ms since the Unix epoch.
    pub deleted_at: i64,
    pub deleted_by: Actor,
    /// The attached sessions below it deleted with it.
    pub affected: u32,
}

/// A watched session's row: the fields of its [`HostSessionSummary`] a row shows, each with the
/// summary's meaning. It leaves out what changes with every save (`updatedAt`, `revision`,
/// `context`, `seenAt`), so the list goes out again only when a row would look different.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedRow {
    pub project_id: String,
    pub title: String,
    /// Optional for compatibility within the generation; the daemon always sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_settings: BTreeMap<String, String>,
    pub status: SessionStatus,
    pub needs_input: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<SessionAttention>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: Attributes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_turn: Option<LatestTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_agents: Option<u32>,
    /// As `HostSessionSummary.sending`: a message of the user's waits out its Undo window (D276).
    #[serde(default, skip_serializing_if = "is_false")]
    pub sending: bool,
    /// An attached session below this one, at any depth and in any project, has a latest turn
    /// that failed and neither runs nor has background tasks running. It stays true until that
    /// session runs again, ends another turn or is deleted. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub descendant_failed: bool,
    /// As `HostSessionSummary.archived`. Archiving stops nothing (D310), and a new message clears
    /// it (D365). Only `agents.active` rows carry it, as `agents.watching` leaves archived sessions
    /// out (D364). Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// As `HostSessionSummary.archivedAt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    /// As `HostSessionSummary.archivedBy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_by: Option<Actor>,
    /// As `HostSessionSummary.lastUserChange`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_change: Option<LastUserChange>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl From<&HostSessionSummary> for WatchedRow {
    fn from(summary: &HostSessionSummary) -> WatchedRow {
        WatchedRow {
            project_id: summary.project_id.clone(),
            title: summary.title.clone(),
            harness: Some(summary.harness),
            model_settings: summary.model_settings.clone(),
            status: summary.status,
            needs_input: summary.needs_input,
            attention: summary.attention.clone(),
            created_at: summary.created_at,
            parent_session_id: summary.parent_session_id.clone(),
            attributes: summary.attributes.clone(),
            latest_turn: summary.latest_turn.clone(),
            background_tasks: summary.background_tasks,
            background_agents: summary.background_agents,
            sending: summary.sending,
            descendant_failed: false,
            archived: summary.archived,
            archived_at: summary.archived_at,
            archived_by: summary.archived_by.clone(),
            last_user_change: summary.last_user_change.clone(),
        }
    }
}

/// How a session reaches the one watching it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WatchRelation {
    /// An attached child it started under Orchestrate; the child's `parentSessionId` names it.
    Child,
    /// An ordinary session it started under Operator.
    Started,
    /// A session it watches through `sessions.watch`.
    Watched,
    #[serde(other)]
    Unknown,
}

/// `agents.active`: every attached session of the caller's app on this machine that runs, has
/// background tasks running or waits for the user, with each attached session between it and its
/// root, the whole list again when a session joins, leaves or its row changes. Roots are left
/// out, and so are attached sessions with no such session below them. A failed read ends the
/// subscription `failed`. Cursors are counts within this boot.
pub struct AgentsActive;

impl Topic for AgentsActive {
    const NAME: &'static str = "agents.active";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = AgentsActiveParams;
    type Snapshot = ActiveSessions;
    type Event = ActiveSessions;
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentsActiveParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSessions {
    /// Oldest first: by `createdAt`, then by id.
    pub sessions: Vec<ActiveSession>,
}

/// An active list's session: its row, and the session revision the row's summary fields were
/// read at. The list goes out again only when an id or a row changes, so a revision can be older
/// than the session's current one, whose summary fields are the same. `descendantFailed` follows
/// other sessions and can change at the same revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSession {
    pub id: String,
    pub revision: u64,
    pub row: WatchedRow,
}
