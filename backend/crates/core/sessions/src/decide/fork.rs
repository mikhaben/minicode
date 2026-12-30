use std::collections::HashSet;
use std::sync::Arc;

use minicode_display::session_title::{format_session_title, session_display_title};
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    Attributes, Block, HandoffReason, HostSession, NoticeKind, Session, SessionHandoff,
    SessionStatus, TurnState, UserBlock,
};
use minicode_runtime::blobs::BlobId;
use minicode_transcript::handoff::ended_turn_messages;
use minicode_transcript::session::session_needs_input;
use minicode_transcript::turns::since_reset;
use minicode_transcript::worktrees::has_sent_message;

use super::{
    CommandContext, CoreState, ForkFingerprint, ForkSource, SessionState, configure,
    fields_changed, is_draft, loaded,
};
use crate::command::{ForkRefusal, ForkSession, SESSION_TITLE_CHARS};
use crate::effects::Effect;
use crate::errors::SessionError;
use minicode_transcript::apply::ChangedBlocks;

const FORK_SUFFIX: &str = " (fork)";

pub(crate) fn fork_fingerprint(blocks: &[Arc<Block>]) -> ForkFingerprint {
    let mut turns = 0usize;
    let mut last_turn_id = None;
    let mut resets = 0usize;
    for block in blocks {
        match &**block {
            Block::User(user) if !user.draft => {
                turns += 1;
                last_turn_id = Some(user.id.clone());
            }
            Block::System(system) if system.notice == Some(NoticeKind::Reset) => {
                resets += 1;
            }
            _ => {}
        }
    }
    ForkFingerprint {
        turns,
        last_turn_id,
        resets,
    }
}

pub(crate) fn admit_fork(
    state: &CoreState,
    fork: &ForkSession,
    ctx: &CommandContext,
    now: i64,
) -> Result<
    (
        HostSession,
        ChangedBlocks,
        Vec<Effect>,
        Vec<BlobId>,
        Option<ForkSource>,
    ),
    SessionError,
> {
    let current = loaded(state, &fork.params.session_id)?;
    let source = &current.value;
    if source.app != AppId::MINICODE {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::Unsupported,
                "Forking chats is not supported in this app",
            )
            .with_reason("fork_unsupported"),
        ));
    }
    if !ctx.user_origin || ctx.grant.is_some() {
        return Err(SessionError::Wire(
            BackendError::new(ErrorCode::Forbidden, "Only the user forks a session")
                .with_reason("user_only"),
        ));
    }
    if source.session.inbox_ask.is_some() {
        return Err(SessionError::Wire(
            BackendError::new(ErrorCode::BadRequest, "Ask sessions cannot be forked")
                .with_reason("ask_session"),
        ));
    }
    let refusal = fork.refusal.or_else(|| state_refusal(current));
    if let Some(refusal) = refusal {
        return Err(busy_refusal(refusal));
    }
    if !has_sent_message(&source.session) {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::BadRequest,
                "Send a message before forking this chat",
            )
            .with_reason("session_empty"),
        ));
    }
    let (blocks, blobs) = copy_blocks(&source.session.blocks);
    let title = forked_title(state, &source.session);
    let (handoff, fork_source) = continuation(current, &blocks);
    let next = HostSession {
        project_id: source.project_id.clone(),
        app: source.app,
        attributes: Attributes::new(),
        revision: 1,
        run_id: None,
        status: SessionStatus::Idle,
        agent_mode: source.agent_mode,
        objectives: source.objectives.clone(),
        created_at: now,
        updated_at: now,
        archived: false,
        archived_at: None,
        archived_by: None,
        seen_at: Some(now),
        checkpoint: None,
        auto_worktree_branch: None,
        session: Session {
            id: SessionId::new().0,
            harness: source.session.harness,
            model: source.session.model.clone(),
            model_settings: source.session.model_settings.clone(),
            runtime_mode: source.session.runtime_mode,
            title,
            cwd: source.session.cwd.clone(),
            busy: false,
            background_tasks: Vec::new(),
            background_agents: 0,
            native_agents: Vec::new(),
            provider_retry: None,
            pending_agent_messages: Vec::new(),
            queued_messages: Vec::new(),
            sending: Vec::new(),
            queue_status: None,
            queue_pause: None,
            uncertain_queue_ids: Vec::new(),
            editing_queued_message_id: None,
            usage_limit: None,
            fallback_disabled: source.session.fallback_disabled,
            fallback_models: source.session.fallback_models.clone(),
            provider_session_id: None,
            provider_transcript: None,
            handoff,
            context: None,
            linked_work_item: None,
            pending_question: None,
            branch: source.session.branch.clone(),
            worktree_cwd: source.session.worktree_cwd.clone(),
            workspace_mode: None,
            worktree_base: None,
            worktree_removed: source.session.worktree_removed,
            automation_id: None,
            parent_session_id: None,
            inbox_ask: None,
            blocks,
        },
    };
    Ok((
        next,
        fields_changed(),
        vec![Effect::Publish],
        blobs,
        fork_source,
    ))
}

fn has_native_interaction(session: &Session) -> bool {
    session
        .native_agents
        .iter()
        .any(|agent| !agent.interactions.is_empty())
}

pub(crate) fn state_refusal(current: &SessionState) -> Option<ForkRefusal> {
    let session = &current.value.session;
    if current.run.is_some() || current.value.status == SessionStatus::Running || session.busy {
        Some(ForkRefusal::Running)
    } else if session_needs_input(session) || has_native_interaction(session) {
        Some(ForkRefusal::NeedsInput)
    } else if session
        .sending
        .iter()
        .any(|message| message.refused.is_none())
    {
        Some(ForkRefusal::Sending)
    } else {
        None
    }
}

fn busy_refusal(refusal: ForkRefusal) -> SessionError {
    let (reason, message) = match refusal {
        ForkRefusal::Running => (
            "session_running",
            "Wait for the current turn to finish before forking this chat",
        ),
        ForkRefusal::NeedsInput => (
            "session_needs_input",
            "Respond to the pending approval or question before forking this chat",
        ),
        ForkRefusal::Sending => (
            "session_sending",
            "Wait for the message in its Undo window to send before forking this chat",
        ),
    };
    SessionError::Wire(BackendError::new(ErrorCode::Busy, message).with_reason(reason))
}

fn forked_title(state: &CoreState, session: &Session) -> String {
    let product = state
        .harnesses
        .get(&session.harness)
        .map_or("", |harness| harness.display_name.as_str());
    let display = session_display_title(&session.title, session.harness, product);
    let prefix = session.harness.as_str().chars().count() + " · ".chars().count();
    let max_display =
        (SESSION_TITLE_CHARS as usize).saturating_sub(prefix + FORK_SUFFIX.chars().count());
    let base: String = display.chars().take(max_display).collect();
    format_session_title(session.harness, &format!("{base}{FORK_SUFFIX}"))
}

fn copy_blocks(blocks: &[Arc<Block>]) -> (Vec<Arc<Block>>, Vec<BlobId>) {
    let mut copied = Vec::with_capacity(blocks.len());
    let mut seen = HashSet::new();
    let mut blobs = Vec::new();
    let mut record = |raw: &str| {
        if let Ok(id) = BlobId::parse(raw)
            && seen.insert(id.clone())
        {
            blobs.push(id);
        }
    };
    for block in blocks {
        if is_draft(block) {
            continue;
        }
        let cloned = match &**block {
            Block::User(user) => {
                for attachment in &user.attachments {
                    if let Some(blob_id) = attachment.blob_id.as_deref() {
                        record(blob_id);
                    }
                }
                Arc::clone(block)
            }
            Block::Image(image) => {
                record(&image.image.blob_id);
                Arc::clone(block)
            }
            Block::Tool(tool) if tool.background || tool.streaming => {
                let mut tool = tool.clone();
                tool.background = false;
                tool.streaming = false;
                Arc::new(Block::Tool(tool))
            }
            Block::Assistant(assistant) if assistant.streaming => {
                let mut assistant = assistant.clone();
                assistant.streaming = false;
                Arc::new(Block::Assistant(assistant))
            }
            Block::Reasoning(reasoning) if reasoning.streaming => {
                let mut reasoning = reasoning.clone();
                reasoning.streaming = false;
                Arc::new(Block::Reasoning(reasoning))
            }
            Block::Tasks(tasks) if tasks.provider_session_id.is_some() => {
                let mut tasks = tasks.clone();
                tasks.provider_session_id = None;
                Arc::new(Block::Tasks(tasks))
            }
            _ => Arc::clone(block),
        };
        copied.push(cloned);
    }
    (copied, blobs)
}

fn has_accepted_ended_turn(blocks: &[Arc<Block>]) -> bool {
    since_reset(blocks).iter().any(|block| {
        matches!(
            &**block,
            Block::User(UserBlock {
                turn: Some(turn),
                ..
            }) if turn.accepted_at.is_some()
                && matches!(
                    turn.state,
                    TurnState::Settled
                        | TurnState::Failed
                        | TurnState::Stopped
                        | TurnState::Interrupted
                )
        )
    })
}

fn continuation(
    current: &SessionState,
    blocks: &[Arc<Block>],
) -> (Option<SessionHandoff>, Option<ForkSource>) {
    let session = &current.value.session;
    let has_history = !ended_turn_messages(blocks).is_empty();
    let antigravity = session.harness.as_str() == "antigravity";
    if antigravity
        && has_history
        && has_accepted_ended_turn(blocks)
        && !session.worktree_removed
        && session.handoff.is_none()
    {
        if let Some(conversation) = &session.provider_session_id {
            return (
                None,
                Some(ForkSource {
                    session_id: session.id.clone(),
                    harness: session.harness,
                    conversation: conversation.clone(),
                    fingerprint: fork_fingerprint(&session.blocks),
                }),
            );
        }
        if let Some(existing) = &current.fork_source
            && existing.harness == session.harness
        {
            return (None, Some(existing.clone()));
        }
    }
    if has_history {
        if let Some(model) = configure::turn_model(session) {
            return (
                Some(SessionHandoff {
                    from: model.harness,
                    model: model.id.clone(),
                    conversation: None,
                    transcript: None,
                    reason: HandoffReason::Fresh,
                }),
                None,
            );
        }
        if let Some(existing) = &session.handoff {
            return (
                Some(SessionHandoff {
                    conversation: None,
                    transcript: None,
                    ..existing.clone()
                }),
                None,
            );
        }
    }
    (None, None)
}
