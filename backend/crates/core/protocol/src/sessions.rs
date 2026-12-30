//! The session and transcript model clients receive: sessions, their blocks, sync payloads and
//! the values they carry. The server owns the transcript and sends blocks, never harness events
//! (D70). Block roles and fields follow the product's model (`MC/src/shared/contracts/backend/
//! sessions.ts:10-185`, `MC/src/features/sessions/model/session.ts:48-482`).
//!
//! Fields are camelCase and absent optionals are omitted, never `null`. A `false` flag and an
//! empty list are omitted too, and read back as `false` and empty. Every enum that can grow
//! decodes a value from a newer peer as its `Unknown` variant (D63); a handler that takes one of
//! them in its params refuses `Unknown` with `bad_request`.

use std::collections::BTreeMap;
use std::sync::Arc;

use minicode_kernel::error::BackendError;
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::auth::DeviceKind;
use super::checkpoints::CheckpointStatus;
use super::common::{AppId, ForgeId, HarnessId};
use super::settings::{FallbackModel, FollowUpBehavior};
use super::traits::{Attrs, Method, Topic, TopicKind};
use super::visuals::VisualBlock;

pub use super::projects::*;

mod blocks;
mod methods;
mod models;
mod native;
mod params;
mod records;
mod topics;

pub use self::blocks::*;
pub use self::methods::*;
pub use self::models::*;
pub use self::native::*;
pub use self::params::*;
pub use self::records::*;
pub use self::topics::*;

fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A harness's id for a permission request or a question, opaque to clients (D81).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct RequestId(pub String);

/// How much a harness may do without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    /// Asks before commands and file changes.
    Supervised,
    /// Approves edits, asks before other actions.
    AutoAcceptEdits,
    /// A reviewer model may approve or deny actions.
    Auto,
    /// Runs commands and edits without asking.
    FullAccess,
    #[serde(other)]
    Unknown,
}

/// What a session's agent may do through `minicode-cli` (D237). A session the owner starts is
/// `orchestrate` unless its `sessions.create` names another mode; a child another session started
/// is `orchestrate` only when its parent let it start sessions of its own, else `off`. A session
/// whose `agentMode` is absent is `orchestrate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentModeSetting {
    /// Every session of every project: start, read, steer, stop, watch, organize, and notes.
    Operator,
    /// Its own children and its project's worktrees.
    Orchestrate,
    /// No CLI access.
    Off,
    #[serde(other)]
    Unknown,
}

/// Who did something to a session (D305, D307): sent an input, started or stopped a turn, or
/// changed a setting. Only the daemon records it, never a client's params. `Unknown` is never the
/// user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub kind: ActorKind,
    /// The session whose agent acted, for `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The automation that acted, for `automation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
}

impl Actor {
    fn of(kind: ActorKind) -> Actor {
        Actor {
            kind,
            session_id: None,
            automation_id: None,
        }
    }

    pub fn user() -> Actor {
        Actor::of(ActorKind::User)
    }

    pub fn daemon() -> Actor {
        Actor::of(ActorKind::Daemon)
    }

    pub fn unknown() -> Actor {
        Actor::of(ActorKind::Unknown)
    }

    pub fn agent(session_id: &str) -> Actor {
        Actor {
            session_id: Some(session_id.to_owned()),
            ..Actor::of(ActorKind::Agent)
        }
    }

    pub fn automation(automation_id: &str) -> Actor {
        Actor {
            automation_id: Some(automation_id.to_owned()),
            ..Actor::of(ActorKind::Automation)
        }
    }

    pub fn is_user(&self) -> bool {
        self.kind == ActorKind::User
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    /// A person, through a client.
    User,
    /// Another session's agent, through `minicode-cli`, or the reports it receives.
    Agent,
    /// An automation the user wrote.
    Automation,
    /// The daemon itself: a wake after background work, an auto-continue, an idle compaction.
    Daemon,
    #[serde(other)]
    Unknown,
}

/// A task or follow-up one session's agent sent another, as the turn working on it names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestRef {
    pub sender_session_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// The sender's exchange the request was sent from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_id: Option<String>,
}

/// Who started a turn, and the exchange it belongs to (D307). An exchange begins with a turn the
/// user, an automation or another session's task started, and its id is that turn's block id; a
/// turn that continues it (a wake after its background work, a report-delivery turn whose reports
/// name it, an auto-continue, a Resume of the stopped turn) carries the same id and task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnProvenance {
    pub initiated_by: Actor,
    pub exchange_id: String,
    /// The task the exchange works on: absent for one the user or an automation began, or whose
    /// cause the daemon can't prove.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<RequestRef>,
}

/// How a report reaches a recipient (D306): a `wake` report starts the turn of an idle recipient;
/// a `passive` one steers into a running turn or waits for the recipient's next turn, never
/// starting one. Absent is `wake`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryPolicy {
    Wake,
    Passive,
    #[serde(other)]
    Unknown,
}

/// What the user did to a watched session, on a `notice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentAction {
    /// Sent it a message.
    Message,
    /// Changed a setting of its next turn.
    Configure,
    Archive,
    Unarchive,
    Delete,
    /// Removed the recipient's queued message from its paused queue (D298).
    Discard,
    /// Resumed its paused queue.
    Resume,
    /// Reset its conversation: its next turn starts a new one with no history (D336).
    Reset,
    #[serde(other)]
    Unknown,
}

/// A setting of a session's next turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SettingKind {
    Model,
    /// One of `Session.modelSettings`, named by `key` (`effort`, for one).
    ModelSetting,
    RuntimeMode,
    Harness,
    #[serde(other)]
    Unknown,
}

/// One setting a `sessions.configure` changed, from and to its values; an absent value is unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SettingChange {
    pub kind: SettingKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// The user's last change of a session's settings since its latest turn started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastUserChange {
    pub changes: Vec<SettingChange>,
    /// In ms since the Unix epoch.
    pub at: i64,
}

/// One attributed message to an agent, from another session or an automation (D162, D237, D368):
/// who sent it, to whom, and the exact text it carries. Data for the recipient, never
/// authorization. A user block or queued message that carries any isn't the user's; its text is the
/// envelope the harness gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    /// 1.
    pub version: u32,
    pub kind: AgentMessageKind,
    /// The sender's session id; an automation's message names the recipient, see `automation`.
    pub from: String,
    /// The recipient's session id.
    pub to: String,
    /// The causal count of the task thread the message belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// The task or command the message belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// A report's stable id, the same when it is delivered again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// An outcome's or an attention's status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentMessageStatus>,
    /// The body is an excerpt of a longer text.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordination: Option<Coordination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer_attempt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer_attempt_state: Option<TurnState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<TurnQuota>,
    /// Who started the reported turn, on an outcome or an attention; who acted, on a notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Actor>,
    /// On a task or follow-up, the sender's exchange it was sent from; on a report, the
    /// recipient's exchange the reported turn works for, set only for the task's sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_id: Option<String>,
    /// How the report reaches its recipient; absent is `wake`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub queue_after_turn: bool,
    /// An outcome delivered before the work it reports ended: the user started another turn in
    /// the session first (D307).
    #[serde(default, skip_serializing_if = "is_false")]
    pub interim: bool,
    /// Kept for the recipient from a session deleted since (D309).
    #[serde(default, skip_serializing_if = "is_false")]
    pub historical: bool,
    /// Who stopped the reported turn, on a `stopped` outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<Actor>,
    /// What the user did, on a notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<AgentAction>,
    /// The setting a configure notice reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<SettingChange>,
    /// How many attached sessions below the subject an archive or a delete also changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected: Option<u32>,
    /// The automation that sent it, as it was named when it fired, so a renamed or deleted one
    /// still draws: `from` is then the recipient itself, or on an outcome the automation's run
    /// session whose final reply it carries (D422).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<AutomationSender>,
    /// The job this message reports on: a detached job's result, or any job the user stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSender>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Coordination {
    Finding,
    Question,
    Answer,
    Followup,
    #[serde(other)]
    Unknown,
}

/// An automation as a message it sent names it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AutomationSender {
    pub id: String,
    pub name: String,
}

/// A job as the message that reports on it names it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSender {
    pub job_id: String,
    pub title: String,
    pub machine: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentMessageKind {
    /// A task another session gives this one.
    Task,
    /// A follow-up into a running task.
    Message,
    /// How a watched session's turn ended.
    Outcome,
    /// A watched session waits on an approval or a question.
    Attention,
    /// The user acted on a watched session (D306).
    Notice,
    #[default]
    #[serde(other)]
    Unknown,
}

/// An outcome's status (`settled`, `failed`, `stopped`, `interrupted`) or an attention's
/// (`approval`, `question`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentMessageStatus {
    Settled,
    Failed,
    Stopped,
    Interrupted,
    Approval,
    Question,
    #[serde(other)]
    Unknown,
}

/// A GitHub issue or pull request linked to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkedWorkItem {
    pub kind: WorkItemKind,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WorkItemKind {
    Issue,
    Pr,
    #[serde(other)]
    Unknown,
}

/// A glance at what a tool does: the file it reads or writes with a few lines, the command it
/// runs, or what it searches for. Preview lines have at most 120 characters, six lines total;
/// an approval's literal command is complete (`harness::api::tool_preview` builds it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolPreview {
    pub kind: PreviewKind,
    /// The complete literal command this approval authorizes, never cut. Absent on ordinary tool rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// The file line the lines start at, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
    /// A write gave new contents without the old file to compare, so its lines are what was
    /// written, not lines added.
    #[serde(default, skip_serializing_if = "is_false")]
    pub content_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Absent when the preview has no lines to show; an empty list means it showed none (an
    /// empty file written).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<PreviewLine>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

impl ToolPreview {
    /// A preview of `kind` with nothing else set.
    pub fn new(kind: PreviewKind) -> ToolPreview {
        ToolPreview {
            kind,
            command: None,
            title: None,
            path: None,
            file_name: None,
            start_line: None,
            additions: None,
            deletions: None,
            content_only: false,
            query: None,
            lines: None,
            output: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PreviewKind {
    Read,
    Write,
    Shell,
    Search,
    #[serde(other)]
    Unknown,
}

/// One line of a preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PreviewLine {
    /// The line's number in its file, when known: the old file's for a deleted line, the new
    /// file's otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    pub kind: PreviewLineKind,
    pub text: String,
}

/// A diff line's kind: a closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PreviewLineKind {
    Add,
    Del,
    Context,
}

/// One item of an agent's task list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskItem {
    /// The harness's id for the item, when it has one; status-only updates merge by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
    pub status: TaskStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
    #[serde(other)]
    Unknown,
}

/// A clarifying question a harness asks the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestion {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    pub multi_select: bool,
    /// The user may write an answer instead of choosing one.
    pub allow_custom: bool,
    pub options: Vec<UserQuestionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The questions a running turn waits on. Request ids live only as long as the harness process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingQuestion {
    pub request_id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub questions: Vec<UserQuestion>,
    /// When the harness answers by itself, in ms since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_resolve_at: Option<i64>,
}

/// A file sent with a message: an uploaded blob or a local path, exactly one of the two (task 2.5
/// validates and binds it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub name: String,
    pub mime_type: String,
    pub kind: AttachmentKind,
    pub size: u64,
    /// The device that brought the file in, as the daemon saw its connection; a client's own
    /// value is never kept, only the origin a bridge carries from the daemon that forwarded the
    /// file (D359, D360).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<AttachmentOrigin>,
}

/// Where a file came from: the kind of client that sent it and, for a paired device, its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentOrigin {
    pub kind: DeviceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    Image,
    Audio,
    File,
    #[serde(other)]
    Unknown,
}

/// A message waiting for the running turn to end. Its id is the `commandId` that queued it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// The note that goes with it, as with a sent message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_card: Option<NoteComposerCard>,
    /// Set on a steer the harness never received, queued again with what it was sent with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_context: Option<String>,
    /// Whether it joins a running turn, as the device that sent it chose; absent, the machine's
    /// `sessions.followUpBehavior` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUpBehavior>,
    /// Who sent it, when another session or an automation did; it is sent with them (D162, D368).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_messages: Vec<AgentMessage>,
    /// Who put it in the queue: the user, an automation, or the session that sent it. The turn
    /// or the steer it becomes keeps that actor, whoever sends it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Box<Actor>>,
    /// Set by the daemon on a message nobody typed, such as a fallback's continue; the turn it
    /// becomes carries it. `sessions.queue` never sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<Wake>,
}

/// A message of the user's that waits out its Undo window (D276): sent with `undoMs`, it reaches
/// the session's turn, queue or running turn only at `until`, as the command it was would at that
/// moment, and `sessions.undoSend` takes it back before then. Its id is the `commandId` that sent
/// it, and so is the id of the user block or queued message it becomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendingMessage {
    pub id: String,
    pub method: SendingMethod,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// Where it goes should a turn run when its window ends: the sending device's choice, else
    /// the machine's `sessions.followUpBehavior` when it was held; `steer` for a steer, none for
    /// an edit of the last turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUpBehavior>,
    /// The first message of the `sessions.create` that made the session: taking it back deletes
    /// the session.
    #[serde(default, skip_serializing_if = "is_false")]
    pub created: bool,
    /// The draft it sends, as on `sessions.send`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh_title: bool,
    /// When its window ends, in ms since the Unix epoch on the machine's clock.
    pub until: i64,
    /// Why the machine refused it when its window ended; it stays until `sessions.undoSend`
    /// clears it, and the session is not sending meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<BackendError>,
}

/// The command a `SendingMessage` came as. A `send`, `steer` or `queue` goes at the end of its
/// window by the session's state then: into the running turn or the queue as its follow-up
/// choice says while a turn runs, else as a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SendingMethod {
    Send,
    Steer,
    Queue,
    EditLastTurn,
    #[serde(other)]
    Unknown,
}

/// Whether the queue's head is sent once the session is idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum QueueStatus {
    /// The head goes once the running turn ends.
    Active,
    /// A stop held the queue; `sessions.queue.resume` restarts it.
    Paused,
    /// A resumed queue's Continue turn runs; the head goes once it ends.
    Resuming,
    #[serde(other)]
    Unknown,
}

/// Why a paused queue is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum QueuePause {
    /// The user stopped the turn, or a change they forced stopped it.
    Stopped,
    /// The harness didn't take a queued message, or the queue couldn't send its head; it stays
    /// queued.
    Refused,
    /// The daemon stopped before an edit of the last turn reached the harness: the turn it edited
    /// is back, and `sessions.queue.resume` sends the edit, the queue's head, as the next turn.
    Edit,
    #[serde(other)]
    Unknown,
}

/// A note picked in the composer, as a user turn's chip shows it. The note's body goes to the
/// harness with the turn and never onto the transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteCard {
    pub id: String,
    pub slug: String,
    pub title: String,
    /// The project folder the note came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
}

/// A note waiting in the composer: its chip and the body the next message sends with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteComposerCard {
    pub id: String,
    pub slug: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
    pub body: String,
}

impl NoteComposerCard {
    /// The chip without the body.
    pub fn card(&self) -> NoteCard {
        NoteCard {
            id: self.id.clone(),
            slug: self.slug.clone(),
            title: self.title.clone(),
            source_cwd: self.source_cwd.clone(),
        }
    }
}

/// What a message carries besides its text: a note the harness receives with it, and context the
/// transcript shows beside it. The user block keeps the text as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessagePresentation {
    /// Its body is appended to the prompt; the user block keeps the chip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_card: Option<NoteComposerCard>,
    /// CI evidence a repair request was written from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_context: Option<String>,
}
