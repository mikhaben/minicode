use minicode_kernel::LogCause;
use std::fmt;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::StoreError;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::QueuedMessage;

pub const NO_AGENT_TURN: &str = "no_agent_turn";

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("project {0} is not registered on this machine")]
    ProjectNotFound(String),
    #[error("session {0} is not on this machine")]
    SessionNotFound(String),
    #[error("session {0} is kept from auto-archive")]
    AutoArchiveKept(String),
    #[error(
        "session {0} holds a message the user is sending. Archive once it has gone or been undone."
    )]
    ArchiveHeldMessage(String),
    #[error("session {0} is working. Stop it first, or archive it with the stop approved.")]
    ArchiveWorking(String),
    #[error("{0}")]
    InvalidCommand(String),
    #[error("{sentence} {limit}")]
    Limit {
        sentence: String,
        limit: LimitExceeded,
    },
    #[error("{0} is not an absolute path")]
    PathNotAbsolute(String),
    #[error("{0} is not a directory")]
    NotADirectory(String),
    #[error("{0} does not exist")]
    PathNotFound(String),
    #[error("cannot use {path}: {message}")]
    UnusablePath { path: String, message: String },
    #[error("an update is reserved; turns start again once it ends")]
    UpdateReserved,
    #[error("this session is already running a turn")]
    AlreadyRunning,
    #[error("{} is not available on this machine", .0.as_str())]
    HarnessUnavailable(HarnessId),
    #[error("model {model} is not a model of {}", harness.as_str())]
    ModelOfOtherHarness { model: String, harness: HarnessId },
    #[error("model {0} names no model")]
    ModelMissing(String),
    #[error("attachment {0} is not on this machine")]
    AttachmentNotFound(String),
    #[error("attachment {name} is not a {expected}: {path}")]
    AttachmentKind {
        name: String,
        path: String,
        expected: &'static str,
    },
    #[error("this request belongs to a finished or replaced turn")]
    StaleRun,
    #[error("this request is already resolved")]
    AlreadyResolved,
    #[error("the daemon is stopping")]
    Stopping,
    #[error("another live session uses this harness conversation")]
    ResumeInUse,
    #[error("the session already has a block with id {0}; send the turn under a new commandId")]
    BlockIdInUse(String),
    #[error("the session has no {what} {id}")]
    BlockNotFound { what: BlockKind, id: String },
    #[error("the session no longer has block {0}; open its window again")]
    HistoryAnchorGone(String),
    #[error("the session already has a draft; send or remove it first")]
    DraftExists,
    #[error("{} running; this change restarts the agent. Stop them or wait.", running_tasks(*.0))]
    BackgroundWorkRunning(usize),
    #[error("the last turn was started by the agent, not sent; it can't be edited")]
    WakeNotEditable,
    #[error("{message}")]
    Unsupported {
        reason: &'static str,
        message: String,
    },
    #[error("{0:?} is not a valid path")]
    PathInvalid(String),
    #[error("{0}")]
    InvalidParams(String),
    #[error("the update changes no field of the session")]
    EmptyUpdate,
    #[error("a session title can't be blank")]
    BlankTitle,
    #[error("the linked work item is not the GitHub {kind} its url names: {url}")]
    WorkItemMismatch { kind: &'static str, url: String },
    #[error("the message has neither text nor attachments")]
    EmptyMessage,
    #[error("session {0} belongs to another project")]
    SessionInOtherProject(String),
    #[error("a branch switch is in progress in this project; try again once it ends")]
    BranchSwitchInProgress,
    #[error("{}", running_in_checkout(.0))]
    SessionsRunning(Vec<String>),
    #[error("another client holds this queued message while it edits it")]
    QueueHeld,
    #[error("holding a queued message takes an attached client")]
    ClientRequired,
    #[error("the client holds queued message {0}, not this one")]
    HoldMismatch(String),
    #[error("the queued message changed since the edit began")]
    QueuedMessageChanged(Box<QueuedMessage>),
    #[error("the session is at revision {current}, not {expected}")]
    RevisionMismatch { expected: u64, current: u64 },
    #[error("the queue is not paused with messages waiting while the session is idle")]
    QueueNotPaused,
    #[error("the session runs no turn to send this into")]
    NotRunning,
    #[error("the message's Undo window ended and it was sent")]
    AlreadySent,
    #[error("No active Minicode agent turn")]
    NoAgentTurn,
    #[error("cancelled")]
    Cancelled,
    #[error("session {0} is being deleted or archived")]
    Retiring(String),
    #[error("the turn of session {0} did not settle after its harness stopped")]
    NotSettled(String),
    #[error("{message}")]
    Native {
        kind: NativeFailure,
        message: String,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Wire(#[from] BackendError),
    #[error("cannot encode {what}: {source}")]
    Encode {
        what: String,
        source: serde_json::Error,
    },
}

impl LogCause for SessionError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            SessionError::Store(error) => error.cause(),
            SessionError::Wire(error) => error.cause(),
            SessionError::Encode { source, .. } => source.cause(),
            SessionError::Limit { limit, .. } => limit.cause(),
            SessionError::Unsupported { reason, .. } => {
                format!("session.Unsupported.{reason}").into()
            }
            SessionError::Native { kind, .. } => format!("session.Native.{}", kind.reason()).into(),
            other => minicode_kernel::cause::variant("session", other),
        }
    }
}

impl From<rusqlite::Error> for SessionError {
    fn from(error: rusqlite::Error) -> SessionError {
        SessionError::Store(StoreError::Sqlite(error))
    }
}

impl SessionError {
    pub fn code(&self) -> ErrorCode {
        match self {
            SessionError::ProjectNotFound(_)
            | SessionError::SessionNotFound(_)
            | SessionError::PathNotFound(_)
            | SessionError::AttachmentNotFound(_)
            | SessionError::BlockNotFound { .. }
            | SessionError::HistoryAnchorGone(_) => ErrorCode::NotFound,
            SessionError::DraftExists
            | SessionError::WakeNotEditable
            | SessionError::AutoArchiveKept(_)
            | SessionError::ArchiveHeldMessage(_)
            | SessionError::ArchiveWorking(_) => ErrorCode::Conflict,
            SessionError::Unsupported { .. } => ErrorCode::Unsupported,
            SessionError::Retiring(_) => ErrorCode::Conflict,
            SessionError::NotSettled(_) => ErrorCode::Internal,
            SessionError::InvalidCommand(_)
            | SessionError::PathInvalid(_)
            | SessionError::InvalidParams(_)
            | SessionError::EmptyUpdate
            | SessionError::BlankTitle
            | SessionError::WorkItemMismatch { .. }
            | SessionError::EmptyMessage
            | SessionError::SessionInOtherProject(_)
            | SessionError::PathNotAbsolute(_)
            | SessionError::NotADirectory(_)
            | SessionError::UnusablePath { .. }
            | SessionError::AttachmentKind { .. }
            | SessionError::HoldMismatch(_)
            | SessionError::ModelOfOtherHarness { .. }
            | SessionError::ModelMissing(_) => ErrorCode::BadRequest,
            SessionError::QueueHeld | SessionError::ClientRequired | SessionError::NoAgentTurn => {
                ErrorCode::Forbidden
            }
            SessionError::QueueNotPaused => ErrorCode::Busy,
            SessionError::NotRunning
            | SessionError::QueuedMessageChanged(_)
            | SessionError::RevisionMismatch { .. }
            | SessionError::AlreadySent => ErrorCode::Conflict,
            SessionError::BackgroundWorkRunning(_) => ErrorCode::Busy,
            SessionError::Limit { .. } => ErrorCode::LimitExceeded,
            SessionError::UpdateReserved
            | SessionError::AlreadyRunning
            | SessionError::BranchSwitchInProgress
            | SessionError::SessionsRunning(_) => ErrorCode::Busy,
            SessionError::Cancelled => ErrorCode::Cancelled,
            SessionError::StaleRun
            | SessionError::AlreadyResolved
            | SessionError::ResumeInUse
            | SessionError::BlockIdInUse(_) => ErrorCode::Conflict,
            SessionError::Stopping | SessionError::HarnessUnavailable(_) => ErrorCode::Unavailable,
            SessionError::Store(_) | SessionError::Encode { .. } => ErrorCode::Internal,
            SessionError::Native { kind, .. } => match kind {
                NativeFailure::NotFound => ErrorCode::NotFound,
                NativeFailure::Unsupported => ErrorCode::Unsupported,
                NativeFailure::Unavailable => ErrorCode::Unavailable,
                NativeFailure::Stale => ErrorCode::Conflict,
                NativeFailure::UserOnly => ErrorCode::Forbidden,
            },
            SessionError::Wire(error) => error.code,
        }
    }

    pub fn reason(&self) -> Option<&'static str> {
        Some(match self {
            SessionError::ProjectNotFound(_) => "project_not_found",
            SessionError::SessionNotFound(_) => "session_not_found",
            SessionError::PathNotFound(_) => "path_not_found",
            SessionError::AttachmentNotFound(_) => "attachment_not_found",
            SessionError::BlockNotFound { what, .. } => what.not_found(),
            SessionError::HistoryAnchorGone(_) => "history_anchor_gone",
            SessionError::InvalidCommand(_) | SessionError::InvalidParams(_) => "invalid_params",
            SessionError::EmptyUpdate => "empty_update",
            SessionError::BlankTitle => "blank_title",
            SessionError::WorkItemMismatch { .. } => "work_item_mismatch",
            SessionError::EmptyMessage => "empty_message",
            SessionError::UnusablePath { .. } => "path_unusable",
            SessionError::AttachmentKind { .. } => "attachment_kind_mismatch",
            SessionError::PathNotAbsolute(_) => "path_not_absolute",
            SessionError::NotADirectory(_) => "not_a_directory",
            SessionError::UpdateReserved => "update_reserved",
            SessionError::AlreadyRunning => "session_running",
            SessionError::HarnessUnavailable(_) => "harness_unavailable",
            SessionError::ModelOfOtherHarness { .. } => "model_harness_mismatch",
            SessionError::ModelMissing(_) => "model_missing",
            SessionError::StaleRun => "stale_run",
            SessionError::AlreadyResolved => "already_resolved",
            SessionError::Stopping => "stopping",
            SessionError::ResumeInUse => "resume_in_use",
            SessionError::BlockIdInUse(_) => "block_id_in_use",
            SessionError::DraftExists => "draft_exists",
            SessionError::ArchiveHeldMessage(_) => "user_message_held",
            SessionError::ArchiveWorking(_) => "session_working",
            SessionError::WakeNotEditable => "wake_not_editable",
            SessionError::BackgroundWorkRunning(_) => "background_work_running",
            SessionError::Unsupported { reason, .. } => *reason,
            SessionError::PathInvalid(_) => "path_invalid",
            SessionError::SessionInOtherProject(_) => "session_in_other_project",
            SessionError::BranchSwitchInProgress => "branch_switch_in_progress",
            SessionError::SessionsRunning(_) => "sessions_running",
            SessionError::Retiring(_) => "session_retiring",
            SessionError::QueueHeld => "queue_held",
            SessionError::ClientRequired => "client_required",
            SessionError::HoldMismatch(_) => "hold_mismatch",
            SessionError::QueuedMessageChanged(_) => "queued_message_changed",
            SessionError::RevisionMismatch { .. } => "revision_mismatch",
            SessionError::QueueNotPaused => "queue_not_paused",
            SessionError::NotRunning => "not_running",
            SessionError::AlreadySent => "already_sent",
            SessionError::NoAgentTurn => NO_AGENT_TURN,
            SessionError::Native { kind, .. } => kind.reason(),
            SessionError::Limit { .. }
            | SessionError::Cancelled
            | SessionError::NotSettled(_)
            | SessionError::Store(_)
            | SessionError::Wire(_)
            | SessionError::AutoArchiveKept(_)
            | SessionError::Encode { .. } => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFailure {
    NotFound,
    Unsupported,
    Unavailable,
    Stale,
    UserOnly,
}

impl NativeFailure {
    pub fn reason(self) -> &'static str {
        match self {
            NativeFailure::NotFound => "native_agent_not_found",
            NativeFailure::Unsupported => "native_unsupported",
            NativeFailure::Unavailable => "native_unavailable",
            NativeFailure::Stale => "native_stale",
            NativeFailure::UserOnly => "native_user_only",
        }
    }
}

fn running_tasks(n: usize) -> String {
    if n == 1 {
        "1 background task is".to_owned()
    } else {
        format!("{n} background tasks are")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Draft,
    QueuedMessage,
    SendingMessage,
}

impl BlockKind {
    fn not_found(self) -> &'static str {
        match self {
            BlockKind::Draft => "draft_not_found",
            BlockKind::QueuedMessage => "queued_message_not_found",
            BlockKind::SendingMessage => "sending_message_not_found",
        }
    }
}

impl fmt::Display for BlockKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BlockKind::Draft => "draft",
            BlockKind::QueuedMessage => "queued message",
            BlockKind::SendingMessage => "message in its Undo window",
        })
    }
}

impl From<SessionError> for BackendError {
    fn from(error: SessionError) -> BackendError {
        let error = match error {
            SessionError::Limit { sentence, limit } => {
                return BackendError::limit(limit, &sentence);
            }
            SessionError::Wire(error) => return error,
            SessionError::Store(error) if error.is_storage_full() => {
                return minicode_platform::capacity::storage_full(error.to_string());
            }
            error => error,
        };
        let mut wire = BackendError::new(error.code(), error.to_string());
        if let Some(reason) = error.reason() {
            wire = wire.with_reason(reason);
        }
        if let SessionError::QueuedMessageChanged(message) = &error {
            wire = wire.with_current(
                serde_json::to_value(message).expect("a queued message is plain data"),
            );
        }
        if let SessionError::RevisionMismatch { current, .. } = &error {
            wire = wire.with_current(serde_json::Value::from(*current));
        }
        match error {
            SessionError::UpdateReserved
            | SessionError::Stopping
            | SessionError::BranchSwitchInProgress => wire.retryable(),
            _ => wire,
        }
    }
}

fn running_in_checkout(titles: &[String]) -> String {
    let quoted: Vec<String> = titles.iter().map(|title| format!("“{title}”")).collect();
    let (named, verb, them) = match quoted.as_slice() {
        [one] => (one.clone(), "is running a turn", "it"),
        [rest @ .., last] => (
            format!("{} and {last}", rest.join(", ")),
            "are running turns",
            "them",
        ),
        [] => ("A session".to_owned(), "is running a turn", "it"),
    };
    format!("{named} {verb} in this checkout; stop {them} or wait for {them} first")
}
