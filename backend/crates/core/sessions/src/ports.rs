use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use futures::future::BoxFuture;
use rusqlite::{Connection, Transaction};
use tokio::sync::broadcast;

use minicode_harness::api::{CallEnd, EditReceipt, GateCall};
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::checkpoints::CheckpointStatus;
use minicode_protocol::sessions::{
    Actor, AgentAction, AgentMessage, AutomationSender, HostSession, HostSessionSummary,
    LinkedWorkItem, SessionAttention, SettingChange, TurnFallback, TurnQuota, TurnState,
};
use minicode_protocol::settings::SettingKey;
use minicode_protocol::{AppId, HarnessId};

use crate::agents::AgentCreation;
use crate::agents::interactions::PendingInteraction;
use crate::errors::SessionError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub missing: bool,
}

pub trait SessionWorktrees: Send + Sync {
    fn resolve<'a>(
        &'a self,
        project: &'a Path,
        requested: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PathBuf, BackendError>>;

    fn list<'a>(
        &'a self,
        project: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<WorktreeEntry>, BackendError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointChanged {
    pub session_id: String,
    pub cwd: Option<PathBuf>,
}

#[async_trait]
pub trait CheckpointHooks: Send + Sync {
    async fn ensure(&self, session_id: &str, cwd: &Path) -> Result<Option<String>, BackendError>;
    async fn gate_before(
        &self,
        session_id: &str,
        cwd: &Path,
        call: GateCall,
    ) -> Result<(), BackendError>;
    async fn gate_granted(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
    ) -> Result<(), BackendError>;
    async fn gate_after(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError>;
    async fn gate_closed(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        end: CallEnd,
    ) -> Result<(), BackendError>;
    async fn gate_receipts(
        &self,
        session_id: &str,
        cwd: &Path,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError>;
    async fn settle(
        &self,
        session_id: &str,
        cwd: &Path,
        edited: Vec<String>,
    ) -> Result<Option<String>, BackendError>;
    async fn status(&self, session_id: &str, cwd: &str) -> Result<CheckpointStatus, BackendError>;
    fn changes(&self) -> broadcast::Receiver<CheckpointChanged>;
    async fn ids(&self) -> Result<Vec<String>, BackendError>;
    async fn forget(&self, session_id: &str) -> Result<(), BackendError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptContext {
    pub harness: HarnessId,
    pub cwd: PathBuf,
    pub session_id: Option<SessionId>,
    pub project_id: Option<String>,
}

#[async_trait]
pub trait PromptPreparer: Send + Sync {
    async fn prepare(
        &self,
        session_id: &SessionId,
        text: &str,
        ctx: &PromptContext,
    ) -> Result<String, BackendError>;
}

pub type AfterCommit = Box<dyn FnOnce() + Send>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledTurnInfo {
    pub anchor: String,
    pub run_id: String,
    pub state: TurnState,
    pub error: Option<String>,
    pub fallback: Option<TurnFallback>,
    pub quota: Option<TurnQuota>,
}

pub struct SettledTurn<'a> {
    pub saved: &'a HostSession,
    pub summary: &'a HostSessionSummary,
    pub turn: Option<SettledTurnInfo>,
    pub subtree_settled: bool,
    pub wakes_again: bool,
    pub banner_held: bool,
    pub background_running: bool,
    pub stopping: bool,
    pub retiring: bool,
}

pub trait SettledTurns: Send + Sync {
    fn settled(
        &self,
        tx: &Transaction<'_>,
        turn: &SettledTurn<'_>,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error>;

    fn requeued(
        &self,
        _tx: &Transaction<'_>,
        _session_id: &str,
        _anchor: &str,
    ) -> Result<(), rusqlite::Error> {
        Ok(())
    }

    fn steer_delivered(
        &self,
        _tx: &Transaction<'_>,
        _session_id: &str,
        _message_id: &str,
        _now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        Ok(None)
    }

    fn steer_lost(
        &self,
        _tx: &Transaction<'_>,
        _session_id: &str,
        _message_id: &str,
        _now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        Ok(None)
    }

    fn queue_discarded(
        &self,
        _tx: &Transaction<'_>,
        _session_id: &str,
        _queue_id: &str,
        _now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        Ok(None)
    }
}

pub trait LinkedItemCheck: Send + Sync {
    fn parse(&self, url: &str) -> Option<LinkedWorkItem>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamingRequest {
    pub session_id: String,
    pub message: String,
    pub wants_title: bool,
    pub temporary_branch: Option<String>,
    pub cwd: String,
    pub project_id: String,
    pub harness: HarnessId,
    pub model: String,
    pub expected_title: String,
}

pub trait NamingRequests: Send + Sync {
    fn request(&self, request: NamingRequest);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCapacity {
    pub identity: String,
    pub fetched_at: i64,
}

pub trait UsageResets: Send + Sync {
    fn exhausted_reset(
        &self,
        provider: AccountProvider,
        place: String,
    ) -> BoxFuture<'_, Option<i64>>;

    fn active_capacity(
        &self,
        _provider: AccountProvider,
        _place: String,
        _model: String,
    ) -> BoxFuture<'_, Option<ActiveCapacity>> {
        Box::pin(async { None })
    }

    fn recovery_changes(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        None
    }
}

pub type Agents = Option<std::sync::Arc<dyn AgentLedger>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedReport {
    pub delivery_id: String,
    pub messages: Vec<AgentMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReport {
    pub delivery_id: String,
    pub passive: bool,
    pub assignment: bool,
    pub queue_after_turn: bool,
    pub prior_findings: Vec<String>,
    pub messages: Vec<AgentMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionFact {
    pub subject: String,
    pub actor: Actor,
    pub operation: String,
    pub action: ActionDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeChange {
    pub delivery_id: String,
    pub watcher: String,
    pub subject: String,
    pub action: AgentAction,
    pub withdrawn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionDetail {
    Message {
        text: String,
        exchange_id: String,
        steered: bool,
    },
    Configure {
        changes: Vec<SettingChange>,
        boundary: Option<String>,
    },
    Archive {
        archived: bool,
        affected: u32,
    },
    Discard {
        messages: Vec<AgentMessage>,
        uncertain: bool,
    },
    Edited {
        messages: Vec<AgentMessage>,
    },
    Resume {
        exchange_id: String,
    },
    Reset,
    NativeMessage {
        agent_id: String,
        name: String,
    },
    NativeStop {
        agent_id: String,
        name: String,
    },
}

pub trait SessionDeletions: Send + Sync {
    fn deleted(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error>;

    fn deleting(&self, _tx: &Transaction<'_>, _members: &[String]) -> Result<(), rusqlite::Error> {
        Ok(())
    }
}

pub trait AutomationDeliveries: Send + Sync {
    fn pause_into(
        &self,
        tx: &Transaction<'_>,
        app: AppId,
        sessions: &[String],
        confirmed: bool,
    ) -> Result<PausedDeliveries, rusqlite::Error>;

    fn retire_failed(
        &self,
        tx: &Transaction<'_>,
        sessions: &[String],
    ) -> Result<Option<AfterCommit>, rusqlite::Error>;
}

pub type PausedDeliveries = (Vec<AutomationSender>, Option<AfterCommit>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    pub operation: String,
    pub actor: Actor,
}

pub trait AgentLedger: Send + Sync {
    fn stopped(
        &self,
        tx: &Transaction<'_>,
        previous: &HostSession,
        next: &HostSession,
        request: &str,
    ) -> Result<(), rusqlite::Error>;

    fn saved(
        &self,
        tx: &Transaction<'_>,
        saved: &HostSession,
        previous_anchor: Option<&str>,
        turn: Option<(&str, TurnState)>,
        wake: bool,
    ) -> Result<bool, rusqlite::Error>;

    fn wake_ended(&self, tx: &Transaction<'_>, id: Option<&str>) -> Result<bool, rusqlite::Error>;

    fn reevaluate(&self, tx: &Transaction<'_>) -> Result<bool, rusqlite::Error>;

    fn created(
        &self,
        tx: &Transaction<'_>,
        creation: &AgentCreation,
    ) -> Result<(), rusqlite::Error>;

    fn creation(
        &self,
        conn: &Connection,
        id: &str,
    ) -> Result<Option<AgentCreation>, rusqlite::Error>;

    fn children(&self, conn: &Connection, id: &str) -> Result<Vec<String>, rusqlite::Error>;

    fn archive_changed(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        archived: bool,
    ) -> Result<(), rusqlite::Error>;

    fn stop_remote(
        &self,
        tx: &Transaction<'_>,
        parents: &[String],
        command: &str,
    ) -> Result<Vec<(String, String)>, rusqlite::Error>;

    fn subtree_settled(&self, conn: &Connection, id: &str) -> Result<bool, rusqlite::Error>;

    fn reported_latest(&self, conn: &Connection, id: &str) -> Result<bool, rusqlite::Error>;

    fn watched_by(&self, conn: &Connection, id: &str) -> Result<Vec<String>, rusqlite::Error>;

    fn watch(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        target: &str,
        creation: bool,
    ) -> Result<bool, rusqlite::Error>;

    fn unwatch(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        target: &str,
    ) -> Result<bool, rusqlite::Error>;

    fn refresh_attention(
        &self,
        tx: &Transaction<'_>,
        target: &HostSession,
        live: Option<(&str, &PendingInteraction)>,
    ) -> Result<bool, rusqlite::Error>;

    fn pending_watchers(&self, conn: &Connection) -> Result<Vec<String>, rusqlite::Error>;

    fn pending_addressed(
        &self,
        conn: &Connection,
        recipient: &str,
    ) -> rusqlite::Result<Vec<AgentMessage>>;

    fn open_asks(
        &self,
        conn: &Connection,
        sessions: &[&str],
    ) -> Result<HashMap<String, SessionAttention>, rusqlite::Error>;

    fn question_resolved(
        &self,
        conn: &Connection,
        recipient: &str,
        question: &str,
    ) -> Result<bool, rusqlite::Error>;

    fn uncertain_report(
        &self,
        tx: &Transaction<'_>,
        recipient: &str,
        message: &AgentMessage,
    ) -> rusqlite::Result<bool>;

    fn resolve_report(
        &self,
        tx: &Transaction<'_>,
        recipient: &str,
        message: &AgentMessage,
        delivered: bool,
    ) -> rusqlite::Result<bool>;

    fn report_still_deliverable(
        &self,
        conn: &Connection,
        recipient: &str,
        message: &AgentMessage,
    ) -> Result<bool, rusqlite::Error>;

    fn deliverable(
        &self,
        conn: &Connection,
        watcher: &str,
        retiring: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<PendingReport>, rusqlite::Error>;

    fn action_committed(
        &self,
        tx: &Transaction<'_>,
        fact: &ActionFact,
    ) -> Result<Vec<NoticeChange>, rusqlite::Error>;

    fn claim(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        ids: &[String],
        context_run: Option<&str>,
    ) -> Result<Vec<ClaimedReport>, rusqlite::Error>;

    fn unclaim(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error>;

    fn accepted(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error>;

    fn returned(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error>;

    fn deleting(
        &self,
        tx: &Transaction<'_>,
        members: &[String],
        deletion: &Deletion,
    ) -> Result<(), rusqlite::Error>;

    fn deleted(&self, tx: &Transaction<'_>, affected: &[String]) -> Result<(), rusqlite::Error>;

    fn reconcile_boot(&self, tx: &Transaction<'_>) -> Result<(), rusqlite::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoArchivePolicy {
    pub app: AppId,
    pub days: SettingKey,
    pub scope: AutoArchiveScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoArchiveScope {
    Every,
    ChildrenOnly,
}

pub trait AutoArchiveKeep: Send + Sync {
    fn kept(
        &self,
        conn: &Connection,
        app: AppId,
        session_ids: &[String],
    ) -> Result<bool, SessionError>;
}

pub trait ActiveSessionWork: Send + Sync {
    fn has_active_work<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, bool>;
}
