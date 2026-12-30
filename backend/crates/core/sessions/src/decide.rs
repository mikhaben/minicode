use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::agents::grants::TurnGrant;
use super::agents::{
    AgentMode, CreationKind, MAX_AGENT_DEPTH, MAX_LIVE_CHILDREN, NewCreation, app_instructions,
};
use super::attributes::{self, ModuleCreation};
use super::command::{CreateSession, ParsedCommand, ResetSession, SelectWorktree};
use super::core::intents::{EditStage, PendingEdit};
use super::core::queue::{self, QueueHold};
use super::core::{composer, configure, intents, sending, steer};
use super::effects::Effect;
use super::errors::SessionError;
use super::fallback;
use super::media::UploadPaths;
use super::native;
use super::ports::{ActionDetail, ActionFact};
use super::provenance::{self, Continues};
use super::store::{SaveEvent, Saved};
use minicode_display::session_title::format_session_title;
use minicode_harness::api::{
    AttachmentKind as TurnAttachmentKind, HarnessDescriptor, HarnessEvent, HarnessSignal,
    InteractionReply, NativeAction, NativeAgentPolicy, PermissionDecision, TurnAttachment,
    TurnConfig, TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_harness::shared::attachments::{FolderMime, path_text};
use minicode_harness::shared::objectives;
use minicode_kernel::{CommandId, SessionId, error::BackendError, error::ErrorCode};
use minicode_protocol::sessions::{
    Actor, ActorKind, AgentMessage, AgentMessageKind, AgentModeSetting, ApprovalBlock,
    ApprovalDecision, Attachment, AttachmentKind, Attributes, Block, CommandReceipt, Compaction,
    DeliveryPolicy, FallbackReason, HandoffReason, HostProject, HostSession, LatestTurn,
    LinkedWorkItem, MessagePresentation, NativeInteractionKind, NoteCard, NoticeKind,
    QuestionAnswer, QuestionAnswerItem, QuestionReply, QueueStatus, QueuedMessage, RuntimeMode,
    SendingMessage, SendingMethod, Session, SessionHandoff, SessionObjective, SessionStatus,
    SettingChange, SettingKind, SystemBlock, ToolApproval, ToolBlock, TurnHandoff, TurnModel,
    TurnState, UserBlock, UserQuestion, Wake, WorkspaceMode,
};
use minicode_protocol::settings::{FallbackModel, FollowUpBehavior};
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::ClientInfo;
use minicode_runtime::blobs::BlobId;
use minicode_transcript::agent_app::agent_task_body;
use minicode_transcript::apply::{
    ChangedBlocks, apply_harness_event, end_open_tools, stop_streaming, turn_said,
};
use minicode_transcript::blank::is_blank_session;
use minicode_transcript::continuation::{BACKEND_INTERRUPT_MESSAGE, CONTINUE_PROMPT};
use minicode_transcript::handoff::{
    HandoffBlock, ended_turn_messages, format_handoff, select, with_handoff,
};
use minicode_transcript::inbox_ask::inbox_ask_prompt;
use minicode_transcript::message_queue::dequeue_queued_message;
use minicode_transcript::models::{ModelOverlay, native_model_id, resolve_model};
use minicode_transcript::session::{can_replace_session_title, title_from_prompt};
use minicode_transcript::turns::{
    ended_turn, last_turn_block, record_turn, recorded_turn_block, running_turn, since_reset,
};
use minicode_transcript::worktrees::{fresh_session, has_sent_message, session_in_worktree};

mod actions;
mod admission;
pub(crate) mod fork;
mod settlement;
mod signals;
mod turns;

pub(crate) use self::actions::*;
pub(crate) use self::admission::*;
pub(crate) use self::fork::{admit_fork, fork_fingerprint, state_refusal};
pub(crate) use self::settlement::*;
pub(crate) use self::signals::*;
pub(crate) use self::turns::*;

pub(crate) const FLUSH_MS: u64 = 120;

pub(crate) const STORAGE_FAILED_MESSAGE: &str =
    "Session storage failed during this turn. Inspect its work before continuing.";

pub(crate) const UNCERTAIN_STEER_MESSAGE: &str =
    "Delivery of a message sent during an earlier turn is uncertain; it was not sent again";

pub(crate) const EDIT_LOST_MESSAGE: &str = "The backend stopped before your edit reached the \
     agent. Your original turn is back, and the edit waits in the queue until you resume it";

pub(crate) const EDIT_UNCERTAIN_MESSAGE: &str = "Delivery of your edit is uncertain: the backend \
     stopped as it went to the agent. It was not sent again";

#[derive(Debug, Clone)]
pub struct CommandContext {
    pub command_id: CommandId,
    pub owner: AppId,
    pub client: Option<ClientInfo>,
    pub user_origin: bool,
    pub queued_message_id: Option<String>,
    pub queued_report_ids: Vec<String>,
    pub queued_actor: Option<Actor>,
    pub steer_block_id: Option<String>,
    pub grant: Option<TurnGrant>,
    pub stop_request: Option<String>,
    pub messages: Vec<AgentMessage>,
    pub report_batches: Vec<String>,
    pub creation: Option<NewCreation>,
    pub module: Option<ModuleCreation>,
    pub wake: Option<Wake>,
    pub sending_id: Option<String>,
    pub follow_up: Option<FollowUpBehavior>,
    pub pause_queue: bool,
}

impl CommandContext {
    pub fn system(command_id: CommandId, owner: AppId) -> CommandContext {
        CommandContext {
            command_id,
            owner,
            client: None,
            user_origin: false,
            queued_message_id: None,
            queued_report_ids: Vec::new(),
            queued_actor: None,
            steer_block_id: None,
            grant: None,
            stop_request: None,
            messages: Vec::new(),
            report_batches: Vec::new(),
            creation: None,
            module: None,
            wake: None,
            sending_id: None,
            follow_up: None,
            pause_queue: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CoreState {
    pub sessions: HashMap<String, SessionState>,
    pub projects: HashMap<String, HostProject>,
    pub harnesses: BTreeMap<HarnessId, HarnessDescriptor>,
    pub safe_inputs: HashSet<HarnessId>,
    pub receipt_required: HashSet<HarnessId>,
    pub retained_steers: HashSet<HarnessId>,
    pub native_safe_ready: HashSet<String>,
    pub native_safe_disabled: HashSet<String>,
    pub models: ModelOverlay,
    pub closing: bool,
    pub uploads: UploadPaths,
    pub holds: HashMap<String, QueueHold>,
    pub awaiting_wake: HashSet<String>,
    pub fallbacks: Vec<FallbackModel>,
    pub auto_resume_at_reset: bool,
    pub refused_account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkFingerprint {
    pub turns: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_id: Option<String>,
    pub resets: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkSource {
    pub session_id: String,
    pub harness: HarnessId,
    pub conversation: String,
    pub fingerprint: ForkFingerprint,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionState {
    pub value: HostSession,
    pub objectives_delivered: Option<String>,
    pub resume_account: Option<crate::run::ConversationAccount>,
    pub fork_source: Option<ForkSource>,
    pub resume_carried_to: Option<String>,
    pub unknown_reset_auto_guard: bool,
    pub saved: HostSession,
    pub pending: ChangedBlocks,
    pub stored: Option<Saved>,
    pub run: Option<Run>,
    pub drain_after_pause: bool,
    pub live: bool,
    pub native_jobs: usize,
    pub native_agents: usize,
    pub native_policy: Option<NativeAgentPolicy>,
    pub history_shed: bool,
}

impl SessionState {
    pub fn saved(value: HostSession) -> SessionState {
        SessionState {
            saved: value.clone(),
            value,
            objectives_delivered: None,
            resume_account: None,
            fork_source: None,
            resume_carried_to: None,
            unknown_reset_auto_guard: false,
            pending: ChangedBlocks::default(),
            stored: None,
            run: None,
            drain_after_pause: false,
            live: false,
            native_jobs: 0,
            native_agents: 0,
            native_policy: None,
            history_shed: false,
        }
    }

    pub fn background_work(&self) -> usize {
        self.native_jobs
            .max(self.value.session.background_tasks.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub id: String,
    pub cancelled: bool,
    pub forced: bool,
    pub failure: Option<String>,
    pub unavailable: Option<FallbackReason>,
    pub storage_failed: bool,
    pub accepted: bool,
    pub compacting: bool,
    pub safe_input_closed: bool,
    pub requeue: Option<QueuedMessage>,
    pub edit: bool,
    pub resumes_at_reset: bool,
    pub armed_by_owner: bool,
    pub disarmed_by_owner: bool,
}

impl Run {
    pub fn new(id: String) -> Run {
        Run {
            id,
            cancelled: false,
            forced: false,
            failure: None,
            unavailable: None,
            storage_failed: false,
            accepted: false,
            compacting: false,
            safe_input_closed: false,
            requeue: None,
            edit: false,
            resumes_at_reset: false,
            armed_by_owner: false,
            disarmed_by_owner: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AdmitOutcome {
    pub next: HostSession,
    pub changed: ChangedBlocks,
    pub receipt: CommandReceipt,
    pub effects: Vec<Effect>,
    pub checks_reservation: bool,
    pub uploads: Vec<BlobId>,
    pub fork_source: Option<ForkSource>,
    pub facts: Vec<ActionFact>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Decision {
    pub next: Option<SessionState>,
    pub effects: Vec<Effect>,
}

pub fn is_draft(block: &Block) -> bool {
    matches!(block, Block::User(user) if user.draft)
}

fn resume_in_use(state: &CoreState, session: &Session, live: bool) -> bool {
    let held_elsewhere = |harness: HarnessId, conversation: &str| {
        state.sessions.values().any(|other| {
            if other.value.session.id == session.id {
                return false;
            }
            let value = &other.value.session;
            other.live
                && value.harness == harness
                && resumable(value).map(String::as_str) == Some(conversation)
        })
    };
    !live
        && resumable(session)
            .is_some_and(|conversation| held_elsewhere(session.harness, conversation))
}

pub(crate) fn turn_attachments(
    uploads: &UploadPaths,
    attachments: &[Attachment],
) -> Result<Vec<TurnAttachment>, SessionError> {
    attachments
        .iter()
        .map(|file| {
            let path = match (&file.path, &file.blob_id) {
                (Some(path), _) => PathBuf::from(path),
                (None, Some(blob)) => uploads
                    .path(blob)
                    .ok_or_else(|| SessionError::AttachmentNotFound(blob.clone()))?,
                (None, None) => return Err(SessionError::AttachmentNotFound(String::new())),
            };
            Ok(TurnAttachment {
                name: file.name.clone(),
                mime_type: file.mime_type.clone(),
                kind: match file.kind {
                    AttachmentKind::Image => TurnAttachmentKind::Image,
                    AttachmentKind::Audio => TurnAttachmentKind::Audio,
                    _ => TurnAttachmentKind::File,
                },
                path,
            })
        })
        .collect()
}

fn safe_file_name(name: &str) -> Option<String> {
    let base = name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")?;
    Some(base.to_owned())
}

fn non_empty_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn question_answer_record(
    app: AppId,
    command_id: &str,
    title: Option<&str>,
    agent: Option<(&str, &str)>,
    questions: &[UserQuestion],
    reply: &QuestionReply,
    answered_at: i64,
) -> Option<crate::effects::PendingQuestionAnswer> {
    if app != AppId::MINICODE {
        return None;
    }
    let QuestionReply::Answered {
        answers,
        custom,
        files,
    } = reply
    else {
        return None;
    };
    let items: Vec<QuestionAnswerItem> = questions
        .iter()
        .filter_map(|question| {
            let selected = answers
                .get(&question.id)
                .map(|choices| {
                    choices
                        .iter()
                        .filter(|id| {
                            id.as_str() != minicode_harness::shared::questions::CUSTOM_OPTION_ID
                        })
                        .filter_map(|id| {
                            question
                                .options
                                .iter()
                                .find(|option| option.id == *id)
                                .map(|option| option.label.clone())
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let written = custom
                .get(&question.id)
                .filter(|text| !text.trim().is_empty())
                .cloned();
            let attached = files
                .get(&question.id)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| safe_file_name(&entry.name))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if selected.is_empty() && written.is_none() && attached.is_empty() {
                return None;
            }
            Some(QuestionAnswerItem {
                header: non_empty_trimmed(question.header.as_deref()),
                prompt: question.prompt.clone(),
                selected,
                custom: written,
                files: attached,
            })
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(crate::effects::PendingQuestionAnswer {
        block_id: format!("qa-{command_id}"),
        answer: QuestionAnswer {
            title: non_empty_trimmed(title),
            agent_id: agent.map(|(id, _)| id.to_owned()),
            agent_name: agent.and_then(|(_, name)| non_empty_trimmed(Some(name))),
            answered_at,
            items,
        },
    })
}

fn checked_reply(
    state: &CoreState,
    questions: &[UserQuestion],
    reply: &QuestionReply,
) -> Result<UserQuestionReply, SessionError> {
    let QuestionReply::Answered {
        answers,
        custom,
        files,
    } = reply
    else {
        return Ok(UserQuestionReply::Skipped);
    };
    for id in answers.keys().chain(custom.keys()).chain(files.keys()) {
        let question = questions
            .iter()
            .find(|question| question.id == *id)
            .ok_or_else(|| {
                SessionError::InvalidCommand("the reply names an unknown question id".into())
            })?;
        if (custom.contains_key(id) || files.contains_key(id)) && !question.allow_custom {
            return Err(SessionError::InvalidCommand(
                "the question does not accept a custom answer".into(),
            ));
        }
        if let Some(choices) = answers.get(id) {
            if !question.multi_select && choices.len() > 1 {
                return Err(SessionError::InvalidCommand(
                    "the question accepts only one choice".into(),
                ));
            }
            let mut selected = HashSet::new();
            for choice in choices {
                if !selected.insert(choice) {
                    return Err(SessionError::InvalidCommand(
                        "the reply repeats an option id".into(),
                    ));
                }
                let custom_option = choice == minicode_harness::shared::questions::CUSTOM_OPTION_ID;
                if !(question.options.iter().any(|option| option.id == *choice)
                    || custom_option && question.allow_custom)
                {
                    return Err(SessionError::InvalidCommand(
                        "the reply names an unknown option id".into(),
                    ));
                }
            }
        }
    }
    Ok(UserQuestionReply::Answered {
        answers: answers.clone(),
        custom: written_with_files(&state.uploads, custom, files)?,
    })
}

fn native_policy(state: &CoreState, current: &SessionState) -> NativeAgentPolicy {
    if let Some(policy) = current.native_policy {
        return policy;
    }
    state
        .harnesses
        .get(&current.value.session.harness)
        .map(|descriptor| descriptor.native_agents)
        .unwrap_or_default()
}

pub(crate) fn attached_paths(
    uploads: &UploadPaths,
    attached: &[Attachment],
) -> Result<String, SessionError> {
    Ok(turn_attachments(uploads, attached)?
        .iter()
        .map(|file| path_text(file, FolderMime::Exact))
        .collect::<Vec<_>>()
        .join("\n\n"))
}

fn written_with_files(
    uploads: &UploadPaths,
    custom: &BTreeMap<String, String>,
    files: &BTreeMap<String, Vec<Attachment>>,
) -> Result<BTreeMap<String, String>, SessionError> {
    let mut written = custom.clone();
    for (id, attached) in files {
        let paths = attached_paths(uploads, attached)?;
        if paths.is_empty() {
            continue;
        }
        let text = written.entry(id.clone()).or_default();
        let lead = text.trim_end().len();
        text.truncate(lead);
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&paths);
    }
    Ok(written)
}

pub(crate) fn loaded<'a>(state: &'a CoreState, id: &str) -> Result<&'a SessionState, SessionError> {
    state
        .sessions
        .get(id)
        .ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))
}

fn running<'a>(
    state: &'a CoreState,
    id: &str,
    run_id: &str,
) -> Result<&'a SessionState, SessionError> {
    let current = loaded(state, id)?;
    if !runs(current, run_id) {
        return Err(SessionError::StaleRun);
    }
    Ok(current)
}

fn stoppable<'a>(state: &'a CoreState, id: &str) -> Result<&'a SessionState, SessionError> {
    let current = loaded(state, id)?;
    let turn = current
        .value
        .run_id
        .as_deref()
        .is_some_and(|run_id| runs(current, run_id));
    if !turn && current.background_work() == 0 {
        return Err(SessionError::StaleRun);
    }
    Ok(current)
}

pub(crate) fn runs(current: &SessionState, run_id: &str) -> bool {
    current.value.status == SessionStatus::Running
        && current.value.run_id.as_deref() == Some(run_id)
        && current.run.is_some()
}

fn next_of(current: &SessionState, now: i64) -> HostSession {
    let mut next = current.value.clone();
    next.revision = current.saved.revision + 1;
    next.updated_at = now;
    next
}

fn awaits_approval(blocks: &[Arc<Block>], request_id: &str) -> bool {
    blocks.iter().any(|block| match &**block {
        Block::Tool(ToolBlock {
            approval:
                Some(ToolApproval {
                    request_id: asked,
                    decided: None,
                }),
            ..
        })
        | Block::Approval(ApprovalBlock {
            request_id: asked,
            decided: None,
            ..
        }) => asked.0 == request_id,
        _ => false,
    })
}

pub(crate) fn batched(event: &HarnessEvent) -> bool {
    matches!(
        event,
        HarnessEvent::MessageDelta { .. }
            | HarnessEvent::ReasoningDelta { .. }
            | HarnessEvent::ToolUpdated { .. }
            | HarnessEvent::AgentStep { .. }
            | HarnessEvent::Status { .. }
    )
}

pub(crate) fn save_now(next: SessionState) -> Decision {
    Decision {
        next: Some(next),
        ..saves_now()
    }
}

pub(crate) fn saves_quietly() -> Decision {
    Decision {
        next: None,
        effects: vec![Effect::PersistQuietly, Effect::Publish],
    }
}

pub(crate) fn saves_now() -> Decision {
    Decision {
        next: None,
        effects: vec![
            Effect::Persist {
                event: SaveEvent::Changed,
            },
            Effect::Publish,
        ],
    }
}

pub(crate) fn delivered(message_id: String) -> Decision {
    Decision {
        next: None,
        effects: vec![Effect::PersistDelivered { message_id }, Effect::Publish],
    }
}

pub(crate) fn dispatched(state: &CoreState, session_id: &str, run_id: &str) -> bool {
    let Some(current) = state.sessions.get(session_id) else {
        return false;
    };
    let blocks = &current.value.session.blocks;
    recorded_turn_block(blocks, run_id).is_some_and(|index| {
        matches!(&*blocks[index], Block::User(UserBlock { turn: Some(turn), .. })
            if turn.dispatched_at.is_some())
    })
}

pub(crate) fn stamp_turn(
    state: &mut CoreState,
    session_id: &str,
    run_id: &str,
    stamp: impl FnOnce(&mut LatestTurn),
) -> bool {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return false;
    };
    stamp_current_turn(current, run_id, stamp)
}

fn stamp_current_turn(
    current: &mut SessionState,
    run_id: &str,
    stamp: impl FnOnce(&mut LatestTurn),
) -> bool {
    let session = &mut current.value.session;
    let Some(index) = recorded_turn_block(&session.blocks, run_id) else {
        return false;
    };
    let Block::User(UserBlock {
        turn: Some(turn), ..
    }) = &*session.blocks[index]
    else {
        return false;
    };
    let mut stamped = turn.clone();
    stamp(&mut stamped);
    if stamped == *turn {
        return false;
    }
    let Block::User(user) = Arc::make_mut(&mut session.blocks[index]) else {
        return false;
    };
    user.turn = Some(stamped);
    current.pending.merge(ChangedBlocks {
        ids: vec![user.id.clone()],
        fields: false,
    });
    true
}

pub(crate) fn stamp_steer(
    state: &mut CoreState,
    session_id: &str,
    steer_id: &str,
    stamp: impl FnOnce(&mut UserBlock),
) -> bool {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return false;
    };
    let Some(block) = current
        .value
        .session
        .blocks
        .iter_mut()
        .find(|block| block.id() == steer_id)
    else {
        return false;
    };
    let Block::User(user) = &**block else {
        return false;
    };
    let mut stamped = user.clone();
    stamp(&mut stamped);
    if stamped == *user {
        return false;
    }
    *block = Arc::new(Block::User(stamped));
    current.pending.merge(ChangedBlocks {
        ids: vec![steer_id.to_owned()],
        fields: false,
    });
    true
}

pub(crate) fn named(
    state: &CoreState,
    session_id: &str,
    expected: &str,
    title: Option<&str>,
    linked: Option<LinkedWorkItem>,
) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let retitle = title.filter(|_| current.value.session.title == expected);
    let link = linked.filter(|_| current.value.session.linked_work_item.is_none());
    if retitle.is_none() && link.is_none() {
        return Decision::default();
    }
    let mut next = current.clone();
    if let Some(title) = retitle {
        next.value.session.title = format_session_title(next.value.session.harness, title);
    }
    if link.is_some() {
        next.value.session.linked_work_item = link;
    }
    next.pending.fields = true;
    save_now(next)
}

#[derive(Debug, Clone, Copy, Default)]
struct NoticeMarks {
    auth_required: bool,
    start_timed_out: bool,
}

fn notice_block(text: &str, kind: NoticeKind, marks: NoticeMarks) -> Block {
    Block::System(SystemBlock {
        id: Uuid::new_v4().to_string(),
        text: text.to_owned(),
        notice: Some(kind),
        interjection: None,
        auth_required: marks.auth_required,
        start_timed_out: marks.start_timed_out,
        question_answer: None,
    })
}

#[cfg(test)]
mod tests;
