use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::errors::SessionError;
use super::metadata::check_linked_work_item;
use super::ports::LinkedItemCheck;
use minicode_display::objectives::{ObjectivesLimit, objectives_limit};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::auth::DeviceKind;
use minicode_protocol::sessions::{AgentModeSetting, HostProject};
use minicode_protocol::sessions::{
    ApprovalDecision, Attachment, AttachmentKind, AttachmentOrigin, MessagePresentation,
    QuestionReply, QueuedMessageBaseline, RuntimeMode, SessionAnswerParams, SessionApproveParams,
    SessionCancelParams, SessionCompactParams, SessionConfigureParams, SessionCreateParams,
    SessionDraftParams, SessionEditLastTurnParams, SessionKeepQuestionOpenParams, SessionMessage,
    SessionQueueEntryParams, SessionQueueParams, SessionQueueRemoveParams,
    SessionQueueResumeParams, SessionQueueUpdateParams, SessionRemoveDraftParams,
    SessionSelectWorktreeParams, SessionSendParams, SessionSetAgentModeParams, SessionSteerParams,
    SessionUndoSendParams, SessionUsageLimitUpdateParams, WorkspaceMode,
};
use minicode_protocol::sessions::{
    NativeMessageIntent, SessionNativeAnswerParams, SessionNativeApproveParams,
    SessionNativeMessageParams, SessionNativeStopParams, SessionsNativeAgentsAnswer,
    SessionsNativeAgentsApprove, SessionsNativeAgentsMessage, SessionsNativeAgentsStop,
};
use minicode_protocol::sessions::{
    SessionAddObjectiveParams, SessionRemoveObjectiveParams, SessionUpdateObjectiveParams,
    SessionsAddObjective, SessionsRemoveObjective, SessionsUpdateObjective,
};
use minicode_protocol::sessions::{
    SessionForkParams, SessionResetParams, SessionsFork, SessionsReset,
};
use minicode_protocol::sessions::{SessionQueueMoveParams, SessionsQueueMove};
use minicode_protocol::sessions::{
    SessionsAnswer, SessionsApprove, SessionsCancel, SessionsCompact, SessionsConfigure,
    SessionsCreate, SessionsDraft, SessionsEditLastTurn, SessionsKeepQuestionOpen, SessionsQueue,
    SessionsQueueForceSteer, SessionsQueueHold, SessionsQueueRelease, SessionsQueueRemove,
    SessionsQueueResume, SessionsQueueSteer, SessionsQueueUpdate, SessionsRemoveDraft,
    SessionsSelectWorktree, SessionsSend, SessionsSetAgentMode, SessionsSteer, SessionsUndoSend,
    SessionsUsageLimitUpdate,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::text_runs::TextRunParams;
use minicode_protocol::{ClientKind, HarnessId, Method};
use minicode_runtime::ClientInfo;
use minicode_runtime::receipts::signature;
use minicode_transcript::worktrees::{SelectedWorktree, is_auto_worktree_branch};

mod validate;

pub(crate) use self::validate::{
    at_most, attachment_list, chars, id, normalize_objective, validate_objectives,
    validate_text_run,
};
use self::validate::{invalid, validate};

const ID_CHARS: u64 = 128;
const MODEL_CHARS: u64 = 200;
pub(crate) const SESSION_TITLE_CHARS: u64 = 200;
const MODEL_SETTINGS: u64 = 20;
const MODEL_SETTING_CHARS: u64 = 128;
const MODEL_SETTING_KEY_CHARS: usize = 64;
pub const PROMPT_CHARS: u64 = 256_000;
const ATTACHMENTS: u64 = 20;
const ATTACHMENT_NAME_CHARS: u64 = 255;
const MIME_TYPE_CHARS: u64 = 128;
pub(crate) use minicode_harness::shared::attachments::FOLDER_MIME;
const HARNESS_ID_CHARS: u64 = {
    let jsonl = minicode_harness::shared::jsonl::HARNESS_LINE_BYTES;
    let http = minicode_harness::shared::http_sse::MAX_HTTP_BYTES;
    if jsonl > http { jsonl } else { http }
} as u64;
const ANSWERS: u64 = HARNESS_ID_CHARS;
const ANSWER_CHOICES: u64 = HARNESS_ID_CHARS;
const ANSWER_CHARS: u64 = 10_000;
const TEXT_RUN_CWD_CHARS: u64 = 4096;
const TEXT_RUN_THREAD_CHARS: u64 = 200;
const TEXT_RUN_PURPOSE_CHARS: u64 = 64;
const WORKTREE_CWD_CHARS: u64 = 4096;
const OBJECTIVES_BLOCK_CHARS: usize = 10_000;
pub(crate) const UNDO_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ParsedCommand {
    Create(Box<CreateSession>),
    Send(Box<SessionSendParams>),
    Cancel(SessionCancelParams),
    Approve(SessionApproveParams),
    Answer(SessionAnswerParams),
    Configure(SessionConfigureParams),
    Draft(SessionDraftParams),
    RemoveDraft(SessionRemoveDraftParams),
    Compact(SessionCompactParams),
    EditLastTurn(Box<SessionEditLastTurnParams>),
    KeepQuestionOpen(SessionKeepQuestionOpenParams),
    UsageLimitUpdate(SessionUsageLimitUpdateParams),
    Queue(Box<SessionQueueParams>),
    QueueUpdate(SessionQueueUpdateParams),
    QueueMove(SessionQueueMoveParams),
    QueueRemove(SessionQueueRemoveParams),
    QueueHold(SessionQueueEntryParams),
    QueueRelease(SessionQueueEntryParams),
    QueueResume(SessionQueueResumeParams),
    QueueSteer(SessionQueueEntryParams),
    QueueForceSteer(SessionQueueEntryParams),
    Steer(Box<SessionSteerParams>),
    UndoSend(SessionUndoSendParams),
    SelectWorktree(Box<SelectWorktree>),
    Reset(ResetSession),
    Fork(ForkSession),
    SetAgentMode(SessionSetAgentModeParams),
    AddObjective(SessionAddObjectiveParams),
    UpdateObjective(SessionUpdateObjectiveParams),
    RemoveObjective(SessionRemoveObjectiveParams),
    NativeStop(SessionNativeStopParams),
    NativeMessage(Box<SessionNativeMessageParams>),
    NativeApprove(SessionNativeApproveParams),
    NativeAnswer(SessionNativeAnswerParams),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SelectWorktree {
    #[serde(flatten)]
    pub params: SessionSelectWorktreeParams,
    #[serde(skip)]
    pub resolved: Option<WorktreeSelection>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResetSession {
    #[serde(flatten)]
    pub params: SessionResetParams,
    #[serde(skip)]
    pub busy: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkRefusal {
    Running,
    NeedsInput,
    Sending,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForkSession {
    #[serde(flatten)]
    pub params: SessionForkParams,
    #[serde(skip)]
    pub refusal: Option<ForkRefusal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeSelection {
    pub project: HostProject,
    pub tree: Option<SelectedWorktree>,
    pub children_running: bool,
    pub switching: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreateSession {
    #[serde(flatten)]
    pub params: SessionCreateParams,
    #[serde(skip)]
    pub selected: Option<SelectedCheckout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedCheckout {
    pub project_cwd: String,
    pub cwd: String,
}

impl ParsedCommand {
    pub fn method(&self) -> &'static str {
        match self {
            ParsedCommand::Create(_) => SessionsCreate::NAME,
            ParsedCommand::Send(_) => SessionsSend::NAME,
            ParsedCommand::Cancel(_) => SessionsCancel::NAME,
            ParsedCommand::Approve(_) => SessionsApprove::NAME,
            ParsedCommand::Answer(_) => SessionsAnswer::NAME,
            ParsedCommand::Configure(_) => SessionsConfigure::NAME,
            ParsedCommand::Draft(_) => SessionsDraft::NAME,
            ParsedCommand::RemoveDraft(_) => SessionsRemoveDraft::NAME,
            ParsedCommand::Compact(_) => SessionsCompact::NAME,
            ParsedCommand::EditLastTurn(_) => SessionsEditLastTurn::NAME,
            ParsedCommand::KeepQuestionOpen(_) => SessionsKeepQuestionOpen::NAME,
            ParsedCommand::UsageLimitUpdate(_) => SessionsUsageLimitUpdate::NAME,
            ParsedCommand::Queue(_) => SessionsQueue::NAME,
            ParsedCommand::QueueUpdate(_) => SessionsQueueUpdate::NAME,
            ParsedCommand::QueueMove(_) => SessionsQueueMove::NAME,
            ParsedCommand::QueueRemove(_) => SessionsQueueRemove::NAME,
            ParsedCommand::QueueHold(_) => SessionsQueueHold::NAME,
            ParsedCommand::QueueRelease(_) => SessionsQueueRelease::NAME,
            ParsedCommand::QueueResume(_) => SessionsQueueResume::NAME,
            ParsedCommand::QueueSteer(_) => SessionsQueueSteer::NAME,
            ParsedCommand::QueueForceSteer(_) => SessionsQueueForceSteer::NAME,
            ParsedCommand::Steer(_) => SessionsSteer::NAME,
            ParsedCommand::UndoSend(_) => SessionsUndoSend::NAME,
            ParsedCommand::SelectWorktree(_) => SessionsSelectWorktree::NAME,
            ParsedCommand::Reset(_) => SessionsReset::NAME,
            ParsedCommand::Fork(_) => SessionsFork::NAME,
            ParsedCommand::SetAgentMode(_) => SessionsSetAgentMode::NAME,
            ParsedCommand::AddObjective(_) => SessionsAddObjective::NAME,
            ParsedCommand::UpdateObjective(_) => SessionsUpdateObjective::NAME,
            ParsedCommand::RemoveObjective(_) => SessionsRemoveObjective::NAME,
            ParsedCommand::NativeStop(_) => SessionsNativeAgentsStop::NAME,
            ParsedCommand::NativeMessage(_) => SessionsNativeAgentsMessage::NAME,
            ParsedCommand::NativeApprove(_) => SessionsNativeAgentsApprove::NAME,
            ParsedCommand::NativeAnswer(_) => SessionsNativeAgentsAnswer::NAME,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        Some(match self {
            ParsedCommand::Create(_) => return None,
            ParsedCommand::Send(send) => &send.session_id,
            ParsedCommand::Cancel(cancel) => &cancel.session_id,
            ParsedCommand::Approve(approve) => &approve.session_id,
            ParsedCommand::Answer(answer) => &answer.session_id,
            ParsedCommand::Configure(configure) => &configure.session_id,
            ParsedCommand::Draft(draft) => &draft.session_id,
            ParsedCommand::RemoveDraft(remove) => &remove.session_id,
            ParsedCommand::Compact(compact) => &compact.session_id,
            ParsedCommand::EditLastTurn(edit) => &edit.session_id,
            ParsedCommand::KeepQuestionOpen(keep) => &keep.session_id,
            ParsedCommand::UsageLimitUpdate(update) => &update.session_id,
            ParsedCommand::Queue(queue) => &queue.session_id,
            ParsedCommand::QueueUpdate(update) => &update.session_id,
            ParsedCommand::QueueMove(params) => &params.session_id,
            ParsedCommand::QueueRemove(remove) => &remove.session_id,
            ParsedCommand::QueueHold(entry)
            | ParsedCommand::QueueRelease(entry)
            | ParsedCommand::QueueSteer(entry)
            | ParsedCommand::QueueForceSteer(entry) => &entry.session_id,
            ParsedCommand::QueueResume(resume) => &resume.session_id,
            ParsedCommand::Steer(steer) => &steer.session_id,
            ParsedCommand::UndoSend(undo) => &undo.session_id,
            ParsedCommand::SelectWorktree(select) => &select.params.session_id,
            ParsedCommand::Reset(reset) => &reset.params.session_id,
            ParsedCommand::Fork(fork) => &fork.params.session_id,
            ParsedCommand::SetAgentMode(set) => &set.session_id,
            ParsedCommand::AddObjective(add) => &add.session_id,
            ParsedCommand::UpdateObjective(update) => &update.session_id,
            ParsedCommand::RemoveObjective(remove) => &remove.session_id,
            ParsedCommand::NativeStop(stop) => &stop.session_id,
            ParsedCommand::NativeMessage(message) => &message.session_id,
            ParsedCommand::NativeApprove(approve) => &approve.session_id,
            ParsedCommand::NativeAnswer(answer) => &answer.session_id,
        })
    }

    pub fn attachments(&self) -> Cow<'_, [Attachment]> {
        Cow::Borrowed(match self {
            ParsedCommand::Create(create) => create
                .params
                .initial_message
                .as_ref()
                .map_or(&[], |message| &message.attachments),
            ParsedCommand::Send(send) => &send.attachments,
            ParsedCommand::Draft(draft) => &draft.attachments,
            ParsedCommand::EditLastTurn(edit) => &edit.attachments,
            ParsedCommand::Queue(queue) => &queue.attachments,
            ParsedCommand::Steer(steer) => &steer.attachments,
            ParsedCommand::QueueUpdate(update) => update.attachments.as_deref().unwrap_or(&[]),
            ParsedCommand::Answer(SessionAnswerParams { reply, .. })
            | ParsedCommand::NativeAnswer(SessionNativeAnswerParams { reply, .. }) => match reply {
                QuestionReply::Answered { files, .. } => {
                    return Cow::Owned(files.values().flatten().cloned().collect());
                }
                _ => &[],
            },
            ParsedCommand::QueueMove(_)
            | ParsedCommand::QueueRemove(_)
            | ParsedCommand::QueueHold(_)
            | ParsedCommand::QueueRelease(_)
            | ParsedCommand::QueueResume(_)
            | ParsedCommand::QueueSteer(_)
            | ParsedCommand::QueueForceSteer(_)
            | ParsedCommand::UndoSend(_)
            | ParsedCommand::Cancel(_)
            | ParsedCommand::Approve(_)
            | ParsedCommand::Configure(_)
            | ParsedCommand::RemoveDraft(_)
            | ParsedCommand::Compact(_)
            | ParsedCommand::KeepQuestionOpen(_)
            | ParsedCommand::UsageLimitUpdate(_)
            | ParsedCommand::SelectWorktree(_)
            | ParsedCommand::Reset(_)
            | ParsedCommand::Fork(_)
            | ParsedCommand::SetAgentMode(_)
            | ParsedCommand::AddObjective(_)
            | ParsedCommand::UpdateObjective(_)
            | ParsedCommand::RemoveObjective(_)
            | ParsedCommand::NativeStop(_)
            | ParsedCommand::NativeMessage(_)
            | ParsedCommand::NativeApprove(_) => &[],
        })
    }

    pub(crate) fn stamp_origin(&mut self, origin: Option<&AttachmentOrigin>) {
        let files: Vec<&mut Vec<Attachment>> = match self {
            ParsedCommand::Create(create) => create
                .params
                .initial_message
                .as_mut()
                .map_or_else(Vec::new, |message| vec![&mut message.attachments]),
            ParsedCommand::Send(send) => vec![&mut send.attachments],
            ParsedCommand::Draft(draft) => vec![&mut draft.attachments],
            ParsedCommand::EditLastTurn(edit) => vec![&mut edit.attachments],
            ParsedCommand::Queue(queue) => vec![&mut queue.attachments],
            ParsedCommand::Steer(steer) => vec![&mut steer.attachments],
            ParsedCommand::QueueUpdate(update) => update.attachments.iter_mut().collect(),
            ParsedCommand::Answer(SessionAnswerParams { reply, .. })
            | ParsedCommand::NativeAnswer(SessionNativeAnswerParams { reply, .. }) => match reply {
                QuestionReply::Answered { files, .. } => files.values_mut().collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        for file in files.into_iter().flatten() {
            file.origin = origin.cloned();
        }
    }

    pub(crate) fn stamp_origin_from(&mut self, client: Option<&ClientInfo>) {
        match client {
            Some(client) if client.kind == ClientKind::Bridge => {}
            client => self.stamp_origin(client.and_then(origin_of).as_ref()),
        }
    }

    pub fn undo_ms(&self) -> Option<u32> {
        match self {
            ParsedCommand::Create(create) => create
                .params
                .initial_message
                .as_ref()
                .and_then(|message| message.undo_ms),
            ParsedCommand::Send(send) => send.undo_ms,
            ParsedCommand::Steer(steer) => steer.undo_ms,
            ParsedCommand::Queue(queue) => queue.undo_ms,
            ParsedCommand::EditLastTurn(edit) => edit.undo_ms,
            _ => None,
        }
    }

    pub fn without_undo(&self) -> ParsedCommand {
        let mut command = self.clone();
        match &mut command {
            ParsedCommand::Create(create) => {
                if let Some(message) = &mut create.params.initial_message {
                    message.undo_ms = None;
                }
            }
            ParsedCommand::Send(send) => send.undo_ms = None,
            ParsedCommand::Steer(steer) => steer.undo_ms = None,
            ParsedCommand::Queue(queue) => queue.undo_ms = None,
            ParsedCommand::EditLastTurn(edit) => edit.undo_ms = None,
            _ => {}
        }
        command
    }
}

pub(crate) fn owned(mut params: Value, owner: AppId) -> Value {
    if let Value::Object(fields) = &mut params {
        fields.insert("app".to_owned(), Value::String(owner.as_str().to_owned()));
    }
    params
}

pub fn parse_command(method: &str, params: Value) -> Result<ParsedCommand, SessionError> {
    let mut command = match method {
        SessionsCreate::NAME => ParsedCommand::Create(Box::new(CreateSession {
            params: decode(method, params)?,
            selected: None,
        })),
        SessionsSend::NAME => ParsedCommand::Send(decode(method, params)?),
        SessionsCancel::NAME => ParsedCommand::Cancel(decode(method, params)?),
        SessionsApprove::NAME => ParsedCommand::Approve(decode(method, params)?),
        SessionsAnswer::NAME => ParsedCommand::Answer(decode(method, params)?),
        SessionsConfigure::NAME => ParsedCommand::Configure(decode(method, params)?),
        SessionsDraft::NAME => ParsedCommand::Draft(decode(method, params)?),
        SessionsRemoveDraft::NAME => ParsedCommand::RemoveDraft(decode(method, params)?),
        SessionsCompact::NAME => ParsedCommand::Compact(decode(method, params)?),
        SessionsEditLastTurn::NAME => ParsedCommand::EditLastTurn(decode(method, params)?),
        SessionsKeepQuestionOpen::NAME => ParsedCommand::KeepQuestionOpen(decode(method, params)?),
        SessionsUsageLimitUpdate::NAME => ParsedCommand::UsageLimitUpdate(decode(method, params)?),
        SessionsQueue::NAME => ParsedCommand::Queue(decode(method, params)?),
        SessionsQueueUpdate::NAME => ParsedCommand::QueueUpdate(decode(method, params)?),
        SessionsQueueMove::NAME => ParsedCommand::QueueMove(decode(method, params)?),
        SessionsQueueRemove::NAME => ParsedCommand::QueueRemove(decode(method, params)?),
        SessionsQueueHold::NAME => ParsedCommand::QueueHold(decode(method, params)?),
        SessionsQueueRelease::NAME => ParsedCommand::QueueRelease(decode(method, params)?),
        SessionsQueueResume::NAME => ParsedCommand::QueueResume(decode(method, params)?),
        SessionsQueueSteer::NAME => ParsedCommand::QueueSteer(decode(method, params)?),
        SessionsQueueForceSteer::NAME => ParsedCommand::QueueForceSteer(decode(method, params)?),
        SessionsSteer::NAME => ParsedCommand::Steer(decode(method, params)?),
        SessionsUndoSend::NAME => ParsedCommand::UndoSend(decode(method, params)?),
        SessionsSelectWorktree::NAME => ParsedCommand::SelectWorktree(Box::new(SelectWorktree {
            params: decode(method, params)?,
            resolved: None,
        })),
        SessionsReset::NAME => ParsedCommand::Reset(ResetSession {
            params: decode(method, params)?,
            busy: None,
        }),
        SessionsFork::NAME => ParsedCommand::Fork(ForkSession {
            params: decode(method, params)?,
            refusal: None,
        }),
        SessionsSetAgentMode::NAME => ParsedCommand::SetAgentMode(decode(method, params)?),
        SessionsAddObjective::NAME => ParsedCommand::AddObjective(decode(method, params)?),
        SessionsUpdateObjective::NAME => ParsedCommand::UpdateObjective(decode(method, params)?),
        SessionsRemoveObjective::NAME => ParsedCommand::RemoveObjective(decode(method, params)?),
        SessionsNativeAgentsStop::NAME => ParsedCommand::NativeStop(decode(method, params)?),
        SessionsNativeAgentsMessage::NAME => ParsedCommand::NativeMessage(decode(method, params)?),
        SessionsNativeAgentsApprove::NAME => ParsedCommand::NativeApprove(decode(method, params)?),
        SessionsNativeAgentsAnswer::NAME => ParsedCommand::NativeAnswer(decode(method, params)?),
        _ => {
            return Err(SessionError::InvalidCommand(format!(
                "{method} is not a session command"
            )));
        }
    };
    match &mut command {
        ParsedCommand::Create(create) => {
            if let Some(texts) = &mut create.params.objectives {
                for text in texts.iter_mut() {
                    *text = normalize_objective(text)?;
                }
                validate_objectives(texts.iter().map(String::as_str))?;
            }
        }
        ParsedCommand::AddObjective(add) => add.text = normalize_objective(&add.text)?,
        ParsedCommand::UpdateObjective(update) => {
            update.text = normalize_objective(&update.text)?;
        }
        _ => {}
    }
    validate(&command)?;
    Ok(command)
}

pub(crate) fn origin_of(client: &ClientInfo) -> Option<AttachmentOrigin> {
    let kind = match client.kind {
        ClientKind::Desktop => DeviceKind::Desktop,
        ClientKind::Mobile => DeviceKind::Mobile,
        ClientKind::Web => DeviceKind::Web,
        ClientKind::Cli | ClientKind::Agent | ClientKind::Bridge | ClientKind::Unknown => {
            DeviceKind::Unknown
        }
    };
    if kind == DeviceKind::Unknown && client.device.is_none() {
        return None;
    }
    Some(AttachmentOrigin {
        kind,
        device_id: client.device.clone(),
    })
}

pub(crate) fn forwarded_with_origin(client: &ClientInfo, mut params: Value) -> Value {
    let origin = origin_of(client).map(|origin| {
        serde_json::to_value(origin).expect("an attachment origin is plain data and serializes")
    });
    let Value::Object(fields) = &mut params else {
        return params;
    };
    let mut lists = Vec::new();
    for (key, value) in fields.iter_mut() {
        match key.as_str() {
            "attachments" => lists.push(value),
            "initialMessage" => lists.extend(value.get_mut("attachments")),
            "reply" => {
                if let Some(Value::Object(files)) = value.get_mut("files") {
                    lists.extend(files.values_mut());
                }
            }
            _ => {}
        }
    }
    let files = lists.into_iter().filter_map(Value::as_array_mut).flatten();
    for file in files.filter_map(Value::as_object_mut) {
        match &origin {
            Some(origin) => file.insert("origin".to_owned(), origin.clone()),
            None => file.remove("origin"),
        };
    }
    params
}

pub(crate) fn keep_origins(files: &[Attachment], stored: &[Attachment]) -> Vec<Attachment> {
    files
        .iter()
        .map(
            |file| match stored.iter().find(|old| same_file(old, file)) {
                Some(old) => Attachment {
                    origin: old.origin.clone(),
                    ..file.clone()
                },
                None => file.clone(),
            },
        )
        .collect()
}

pub(crate) fn same_file(a: &Attachment, b: &Attachment) -> bool {
    a.blob_id == b.blob_id && a.path == b.path
}

pub fn command_signature(command: &ParsedCommand) -> String {
    signature(command.method(), command)
}

fn decode<P: DeserializeOwned>(method: &str, params: Value) -> Result<P, SessionError> {
    serde_path_to_error::deserialize(params).map_err(|error| {
        SessionError::InvalidCommand(format!(
            "{method} params at {}: {}",
            error.path(),
            error.inner()
        ))
    })
}

pub(crate) fn harness_not_run() -> SessionError {
    invalid("the harness is not one this daemon runs")
}

pub(crate) fn check_registered(
    command: &ParsedCommand,
    linked: &dyn LinkedItemCheck,
    runs: &dyn Fn(HarnessId) -> bool,
) -> Result<(), SessionError> {
    let harness = match command {
        ParsedCommand::Create(create) => Some(create.params.harness),
        ParsedCommand::Configure(configure) => configure.harness,
        _ => None,
    };
    if harness.is_some_and(|harness| !runs(harness)) {
        return Err(harness_not_run());
    }
    if let ParsedCommand::Create(create) = command
        && let Some(presentation) = &create.params.presentation
        && let Some(item) = &presentation.linked_work_item
    {
        check_linked_work_item(item, linked)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
