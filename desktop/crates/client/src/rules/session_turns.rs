use std::collections::HashMap;
mod grouping;
#[cfg(test)]
mod incremental_tests;
mod sent;
pub use grouping::{Grown, TurnChanges, Turns, group_turns};
pub use sent::{held_place, is_compacting_session, session_sent_place};
use std::ops::Deref;
use std::sync::Arc;

use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Attachment, AutomationSender, Block, CompactionOrigin,
    HostSession, JobSender, LatestTurn, NoteCard, NoticeKind, PendingQuestion, SendingMessage,
    SendingMethod, Session, SessionStatus, SystemBlock, TaskStatus, TurnQuotaReason, TurnState,
    UsageLimit, UserBlock, Wake,
};
use minicode_protocol::settings::FollowUpBehavior;

use super::requests::{TurnRequest, running_turn_start, turn_request};
use super::work_status::{
    BackgroundTasks, BackgroundWork, WorkStatus, background_wait_status, background_work_of,
    work_items_of_blocks, work_status,
};
use minicode_kernel::js_trim;

#[derive(Clone, Debug, PartialEq)]
pub struct UserMessage(Arc<Block>);

impl UserMessage {
    pub fn new(block: Arc<Block>) -> Option<UserMessage> {
        matches!(block.as_ref(), Block::User(_)).then_some(UserMessage(block))
    }

    pub fn block(&self) -> &Arc<Block> {
        &self.0
    }
}

impl Deref for UserMessage {
    type Target = UserBlock;

    fn deref(&self) -> &UserBlock {
        match self.0.as_ref() {
            Block::User(user) => user,
            other => unreachable!(
                "UserMessage::new admits only user blocks, got {}",
                other.id()
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeKind {
    Report,
    Message,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEnvelope {
    pub kind: EnvelopeKind,
    pub from: String,
    pub to: String,
    pub automation: Option<AutomationSender>,
    pub job: Option<JobSender>,
    pub body: String,
}

pub fn is_report(kind: AgentMessageKind) -> bool {
    matches!(
        kind,
        AgentMessageKind::Outcome | AgentMessageKind::Attention | AgentMessageKind::Notice
    )
}

pub fn agent_envelope(messages: &[AgentMessage]) -> Option<AgentEnvelope> {
    if messages.is_empty() {
        return None;
    }
    let report = messages.iter().all(|message| is_report(message.kind));
    let shown: Vec<_> = messages
        .iter()
        .filter(|message| report || !is_report(message.kind))
        .collect();
    Some(AgentEnvelope {
        kind: if report {
            EnvelopeKind::Report
        } else {
            EnvelopeKind::Message
        },
        from: shown[0].from.clone(),
        to: shown[0].to.clone(),
        automation: shown[0].automation.clone(),
        job: shown[0].job.clone(),
        body: shown
            .iter()
            .map(|message| message.body.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
    })
}

pub fn is_agent_steer(
    follow_up: Option<FollowUpBehavior>,
    messages: &[AgentMessage],
    running: bool,
) -> bool {
    running && follow_up == Some(FollowUpBehavior::Steer) && !messages.is_empty()
}

pub fn is_compact_command(text: &str) -> bool {
    js_trim(text).eq_ignore_ascii_case("/compact")
}

pub fn is_compaction_turn(block: &UserBlock) -> bool {
    !block.draft && block.compaction.is_some()
}

pub fn compaction_has_message(block: &UserBlock) -> bool {
    !is_compact_command(&block.text) || !block.attachments.is_empty() || block.note_card.is_some()
}

pub fn is_automatic_compaction_failure(block: &UserBlock) -> bool {
    is_compaction_turn(block)
        && block
            .compaction
            .as_ref()
            .is_some_and(|compaction| compaction.origin == CompactionOrigin::Automatic)
        && block
            .turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Failed)
}

pub fn compaction_line(block: &UserBlock, live: bool) -> Option<&'static str> {
    match block.turn.as_ref().map(|turn| turn.state) {
        Some(TurnState::Submitted | TurnState::Running) => None,
        Some(TurnState::Settled) => Some("Conversation compacted"),
        Some(TurnState::Failed) => Some("Compaction failed"),
        Some(TurnState::Stopped | TurnState::Interrupted) => Some("Compaction stopped"),
        Some(TurnState::Idle | TurnState::Unknown) | None if live => None,
        Some(TurnState::Idle | TurnState::Unknown) | None => Some("Compaction not confirmed"),
    }
}

pub fn stopped_before_sending(turn: Option<&LatestTurn>) -> bool {
    turn.is_some_and(|turn| {
        turn.state == TurnState::Stopped
            && turn.dispatched_at.is_none()
            && turn.accepted_at.is_none()
    })
}

fn readable_text(block: &Block) -> Option<String> {
    let text = match block {
        Block::Assistant(assistant) => &assistant.text,
        Block::Tasks(tasks) => &tasks.text,
        _ => return None,
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = js_trim(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn turn_copy_text(blocks: &[Arc<Block>]) -> String {
    blocks
        .iter()
        .filter_map(|block| readable_text(block))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn turn_note_block_id(blocks: &[Arc<Block>]) -> Option<String> {
    blocks
        .iter()
        .rev()
        .find(|block| readable_text(block).is_some())
        .map(|block| block.id().to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReplyPart {
    Markdown {
        id: String,
        text: String,
        streaming: bool,
    },
    Tasks {
        id: String,
        block: Arc<Block>,
    },
    Image {
        id: String,
        block: Arc<Block>,
    },
    Visual {
        id: String,
        block: Arc<Block>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserTurnView {
    pub local: bool,
    pub id: String,
    pub block: UserMessage,
    pub copy_text: String,
    pub note_block_id: String,
    pub envelope: Option<AgentEnvelope>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnViewState {
    Running,
    Done,
    Stopped,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnError {
    pub message: String,
    pub detail: Option<String>,
    pub at: Option<usize>,
    pub start_timed_out: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnNoticeKind {
    Interrupt,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnNotice {
    pub id: String,
    pub kind: TurnNoticeKind,
    pub text: String,
    pub at: usize,
    pub start_timed_out: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentTurnView {
    pub continuation: bool,
    pub continues: bool,
    pub work_blocks: Option<Vec<Arc<Block>>>,
    pub id: String,
    pub state: TurnViewState,
    pub harness: HarnessId,
    pub model: String,
    pub model_name: Option<String>,
    pub started_at: Option<i64>,
    pub duration_ms: Option<u64>,
    pub run_id: Option<String>,
    pub user: Option<UserMessage>,
    pub parts: Vec<ReplyPart>,
    pub streaming: bool,
    pub copy_text: String,
    pub note_block_id: Option<String>,
    pub request: Option<TurnRequest>,
    pub request_open: bool,
    pub background: Option<BackgroundWork>,
    pub wake: Option<Wake>,
    pub limit: Option<UsageLimit>,
    pub retry: Option<String>,
    pub error: Option<TurnError>,
    pub notices: Vec<TurnNotice>,
    pub auth_required: bool,
    pub compact: bool,
    pub blocks: Vec<Arc<Block>>,
}

impl AgentTurnView {
    pub fn work_blocks(&self) -> &[Arc<Block>] {
        self.work_blocks.as_deref().unwrap_or(&self.blocks)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    User(Arc<UserTurnView>),
    Agent(Arc<AgentTurnView>),
}

impl Turn {
    pub fn id(&self) -> &str {
        match self {
            Turn::User(turn) => &turn.id,
            Turn::Agent(turn) => &turn.id,
        }
    }

    fn same(&self, other: &Turn) -> bool {
        match (self, other) {
            (Turn::User(a), Turn::User(b)) => Arc::ptr_eq(a, b),
            (Turn::Agent(a), Turn::Agent(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

pub fn sent_turn(
    command_id: &str,
    text: &str,
    attachments: Vec<Attachment>,
    note_card: Option<NoteCard>,
) -> UserTurnView {
    let block = UserBlock {
        id: command_id.to_owned(),
        text: text.to_owned(),
        attachments,
        note_card,
        turn: Some(LatestTurn {
            run_id: String::new(),
            state: TurnState::Submitted,
            ..LatestTurn::default()
        }),
        ..UserBlock::default()
    };
    UserTurnView {
        local: true,
        id: format!("user:{command_id}"),
        block: UserMessage(Arc::new(Block::User(block))),
        copy_text: text.to_owned(),
        note_block_id: command_id.to_owned(),
        envelope: None,
    }
}

pub fn sent_at(user: &UserBlock) -> Option<i64> {
    user.started_at.or(user.accepted_at).or(user.dispatched_at)
}

pub fn sent_reply(sent: &UserTurnView, harness: HarnessId, model: &str) -> AgentTurnView {
    AgentTurnView {
        continuation: false,
        continues: false,
        work_blocks: None,
        id: format!("agent:{}", sent.block.id),
        state: TurnViewState::Running,
        harness,
        model: model.to_owned(),
        model_name: None,
        started_at: None,
        duration_ms: None,
        run_id: None,
        user: Some(sent.block.clone()),
        parts: Vec::new(),
        streaming: false,
        copy_text: String::new(),
        note_block_id: None,
        request: None,
        request_open: false,
        background: None,
        wake: None,
        limit: None,
        retry: None,
        error: None,
        notices: Vec::new(),
        auth_required: false,
        compact: false,
        blocks: Vec::new(),
    }
}

struct Reply {
    parts: Vec<ReplyPart>,
    notices: Vec<TurnNotice>,
    failure_at: Option<usize>,
}

fn notice_kind(system: &SystemBlock) -> Option<TurnNoticeKind> {
    match system.notice {
        Some(NoticeKind::Interrupt) => Some(TurnNoticeKind::Interrupt),
        Some(NoticeKind::Error) => Some(TurnNoticeKind::Error),
        _ => None,
    }
}

fn failure_of(blocks: &[Arc<Block>], state: TurnViewState) -> Option<&SystemBlock> {
    blocks
        .iter()
        .rev()
        .find_map(|block| error_notice(block))
        .filter(|_| state == TurnViewState::Failed)
}

fn reply_of(blocks: &[Arc<Block>], running: bool, failure: Option<&SystemBlock>) -> Reply {
    struct Run {
        id: String,
        texts: Vec<String>,
        streaming: bool,
    }
    let mut parts = Vec::new();
    let mut notices = Vec::new();
    let mut failure_at = None;
    let mut run: Option<Run> = None;
    let flush = |run: &mut Option<Run>, parts: &mut Vec<ReplyPart>| {
        if let Some(run) = run.take() {
            parts.push(ReplyPart::Markdown {
                id: run.id,
                text: run.texts.join("\n\n"),
                streaming: run.streaming && running,
            });
        }
    };
    for block in blocks {
        match block.as_ref() {
            Block::Assistant(assistant) if !js_trim(&assistant.text).is_empty() => {
                let current = run.get_or_insert_with(|| Run {
                    id: assistant.id.clone(),
                    texts: Vec::new(),
                    streaming: false,
                });
                current.texts.push(assistant.text.clone());
                current.streaming = assistant.streaming;
            }
            Block::Tasks(tasks)
                if tasks
                    .items
                    .iter()
                    .any(|item| item.status != TaskStatus::Unknown) =>
            {
                flush(&mut run, &mut parts);
                parts.push(ReplyPart::Tasks {
                    id: tasks.id.clone(),
                    block: block.clone(),
                });
            }
            Block::Image(image) => {
                flush(&mut run, &mut parts);
                parts.push(ReplyPart::Image {
                    id: image.id.clone(),
                    block: block.clone(),
                });
            }
            Block::Visual(visual) => {
                flush(&mut run, &mut parts);
                parts.push(ReplyPart::Visual {
                    id: visual.id.clone(),
                    block: block.clone(),
                });
            }
            Block::System(system) => {
                let Some(kind) = notice_kind(system) else {
                    continue;
                };
                flush(&mut run, &mut parts);
                if failure.is_some_and(|failure| std::ptr::eq(failure, system)) {
                    failure_at = Some(parts.len());
                } else {
                    notices.push(TurnNotice {
                        id: system.id.clone(),
                        kind,
                        text: system.text.clone(),
                        at: parts.len(),
                        start_timed_out: system.start_timed_out,
                    });
                }
            }
            _ => {}
        }
    }
    flush(&mut run, &mut parts);
    Reply {
        parts,
        notices,
        failure_at,
    }
}

fn agent_state(user: Option<&UserBlock>, session: &Session, last: bool) -> TurnViewState {
    match user
        .and_then(|user| user.turn.as_ref())
        .map(|turn| turn.state)
    {
        Some(TurnState::Submitted | TurnState::Running) => TurnViewState::Running,
        Some(TurnState::Settled) => TurnViewState::Done,
        Some(TurnState::Failed) => TurnViewState::Failed,
        Some(TurnState::Stopped | TurnState::Interrupted) => TurnViewState::Stopped,
        _ if last && session.busy => TurnViewState::Running,
        _ => TurnViewState::Done,
    }
}

pub fn session_background(session: &Session) -> Option<BackgroundWork> {
    background_work_of(
        BackgroundTasks::Titles(session.background_tasks.clone()),
        (session.background_agents > 0).then_some(session.background_agents),
    )
}

pub fn checkpoint_paths(system: &SystemBlock) -> Option<&str> {
    if system.notice != Some(NoticeKind::Error) || system.auth_required || system.start_timed_out {
        return None;
    }
    let paths = system
        .text
        .strip_prefix("Checkpoint: ")?
        .strip_suffix(" edited without its gate, so it can't be undone")?;
    (!paths.trim().is_empty()).then_some(paths)
}

pub fn error_notice(block: &Block) -> Option<&SystemBlock> {
    match block {
        Block::System(system)
            if system.notice == Some(NoticeKind::Error) && checkpoint_paths(system).is_none() =>
        {
            Some(system)
        }
        _ => None,
    }
}

fn agent_turn(
    user: Option<&UserMessage>,
    blocks: &[Arc<Block>],
    session: &Session,
    last: bool,
    compact: bool,
    running: bool,
) -> Option<AgentTurnView> {
    let user_block = user.map(Deref::deref);
    let state = agent_state(user_block, session, last);
    let pending = last.then_some(session.pending_question.as_ref()).flatten();
    let limit = last.then(|| session.usage_limit.clone()).flatten();
    let background = last.then(|| session_background(session)).flatten();
    let wake = user_block.and_then(|user| user.wake.clone());
    if !compact
        && wake.is_none()
        && blocks.is_empty()
        && state == TurnViewState::Done
        && pending.is_none()
        && limit.is_none()
        && user_block
            .and_then(|user| user.turn.as_ref()?.quota.as_ref())
            .is_none_or(|quota| quota.reason != TurnQuotaReason::UsageLimit)
    {
        return None;
    }
    let first_id = user_block.map_or_else(|| blocks[0].id(), |user| user.id.as_str());
    let run_id = user_block
        .and_then(|user| user.turn.as_ref())
        .map(|turn| turn.run_id.as_str());
    let request = turn_request(blocks, run_id, &session.cwd, pending);
    let request_open = last && running && request.as_ref().is_some_and(TurnRequest::is_waiting);
    let failure = failure_of(blocks, state);
    let Reply {
        parts,
        notices,
        failure_at,
    } = reply_of(blocks, state == TurnViewState::Running, failure);
    let streaming = matches!(
        parts.last(),
        Some(ReplyPart::Markdown {
            streaming: true,
            ..
        })
    );
    let error = (state == TurnViewState::Failed).then(|| TurnError {
        message: user_block
            .and_then(|user| user.turn.as_ref())
            .and_then(|turn| turn.error.clone())
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "The turn failed".to_owned()),
        detail: failure.map(|failure| failure.text.clone()),
        at: failure_at,
        start_timed_out: failure.is_some_and(|failure| failure.start_timed_out),
    });
    let retry = (last && state == TurnViewState::Running)
        .then(|| session.provider_retry.as_deref().map(js_trim))
        .flatten()
        .filter(|retry| !retry.is_empty())
        .map(str::to_owned);
    let auth_required = blocks
        .iter()
        .any(|block| matches!(block.as_ref(), Block::System(system) if system.auth_required));
    let started_at = user_block.and_then(sent_at);
    let turn_model = user_block.and_then(|user| user.turn_model.as_ref());
    Some(AgentTurnView {
        continuation: false,
        continues: false,
        work_blocks: None,
        id: format!("agent:{first_id}"),
        state,
        harness: turn_model.map_or(session.harness, |model| model.harness),
        model: turn_model.map_or_else(|| session.model.clone(), |model| model.id.clone()),
        model_name: turn_model.map(|model| model.name.clone()),
        started_at,
        duration_ms: user_block.and_then(|user| user.duration_ms),
        run_id: run_id.filter(|run| !run.is_empty()).map(str::to_owned),
        user: user.cloned(),
        parts,
        streaming,
        copy_text: turn_copy_text(blocks),
        note_block_id: turn_note_block_id(blocks),
        request,
        request_open,
        background,
        wake,
        limit,
        retry,
        error,
        notices,
        auth_required,
        compact,
        blocks: blocks.to_vec(),
    })
}

pub fn open_turn_request(turns: &[Turn]) -> Option<&TurnRequest> {
    turns
        .iter()
        .rev()
        .find_map(|turn| match turn {
            Turn::Agent(turn) => Some(turn),
            Turn::User(_) => None,
        })
        .filter(|turn| turn.request_open)
        .and_then(|turn| turn.request.as_ref())
}

pub fn turn_status(turn: &AgentTurnView) -> WorkStatus {
    if turn.state == TurnViewState::Running && turn.compact {
        return WorkStatus {
            key: "compacting".to_owned(),
            label: "Compacting context…".to_owned(),
            live: true,
            wave: true,
        };
    }
    let not_sent = turn.state == TurnViewState::Stopped
        && stopped_before_sending(turn.user.as_ref().and_then(|user| user.turn.as_ref()));
    if not_sent {
        return WorkStatus {
            key: "not-sent".to_owned(),
            label: "Stopped before sending".to_owned(),
            live: false,
            wave: false,
        };
    }
    if turn.state != TurnViewState::Running
        && let Some(background) = &turn.background
    {
        return background_wait_status(background);
    }
    work_status(
        &work_items_of_blocks(turn.work_blocks()),
        turn.state == TurnViewState::Running,
        matches!(turn.request, Some(TurnRequest::Question { .. })),
        turn.background.as_ref(),
    )
}

pub fn held_messages(session: &Session) -> Vec<&SendingMessage> {
    session
        .sending
        .iter()
        .filter(|message| {
            message.refused.is_none()
                && !session.blocks.iter().any(|block| block.id() == message.id)
                && !session
                    .queued_messages
                    .iter()
                    .any(|queued| queued.id == message.id)
        })
        .collect()
}
