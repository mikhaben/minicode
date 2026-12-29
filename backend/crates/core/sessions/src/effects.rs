use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Transaction;

use super::api::SessionEvents;
use super::core::queue::QueueHold;
use super::core::steer::SteerRequest;
use super::decide::SessionState;
use super::errors::SessionError;
use super::ports::{
    AfterCommit, AgentLedger, Agents, NoticeChange, SettledTurn, SettledTurnInfo, SettledTurns,
};
use super::store::{SaveEvent, SessionStore, publish_saved};
use minicode_harness::api::{InteractionReply, TurnConfig, TurnInput};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    Block, HostSession, QuestionAnswer, QueuedMessage, RequestId, SessionStatus, UserBlock,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::turns::recorded_turn_block;

const SAVE_EVENTS_FAULT: &str = "session_save_events";

const SAVE_SETTLED_FAULT: &str = "session_save_settled";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingQuestionAnswer {
    pub block_id: String,
    pub answer: QuestionAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnchoredQuestionAnswer {
    pub block_id: String,
    pub after_block_id: Option<String>,
    pub answer: QuestionAnswer,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Effect {
    Persist {
        event: SaveEvent,
    },
    PersistQuietly,
    PersistRequeued {
        anchor: String,
    },
    PersistDelivered {
        message_id: String,
    },
    QueueDiscarded {
        queue_id: String,
    },
    Publish,
    ArmSending {
        id: String,
        delay_ms: u64,
    },
    DeleteSession {
        kept_uploads: Vec<minicode_runtime::blobs::BlobId>,
    },
    StartRun {
        run_id: String,
        requeue: Option<Box<QueuedMessage>>,
        resumes_at_reset: bool,
    },
    AdoptRun {
        run_id: String,
        resumes_at_reset: bool,
    },
    Submit(TurnInput),
    Compact(TurnConfig),
    Rewind {
        provider_turn_id: Option<String>,
        input: TurnInput,
        original: Vec<Arc<Block>>,
        pending: Box<crate::core::intents::PendingEdit>,
    },
    KeepQuestionOpen {
        request: RequestId,
    },
    Forget,
    Retire,
    Respond {
        request: RequestId,
        reply: InteractionReply,
        record: Option<PendingQuestionAnswer>,
    },
    NativeRespond {
        operation: String,
        request: RequestId,
        reply: InteractionReply,
        record: Option<PendingQuestionAnswer>,
    },
    Native(Box<crate::native::NativeCall>),
    Interrupt,
    Forced,
    ScheduleFlush,
    SchedulePark,
    Park,
    ReleaseLease,
    AutoContinue {
        command_id: String,
    },
    Drain,
    Steer(Box<SteerRequest>),
    SafeInput {
        queue_id: String,
        block_id: String,
    },
    Hold(Option<QueueHold>),
    RequestNaming {
        message: String,
        title: bool,
        branch: bool,
    },
}

pub(crate) fn injected_fault(event: &SaveEvent) -> Result<(), SessionError> {
    static EVENTS: AtomicBool = AtomicBool::new(false);
    static SETTLED: AtomicBool = AtomicBool::new(false);
    let (point, fired) = match event {
        SaveEvent::Changed => (SAVE_EVENTS_FAULT, &EVENTS),
        SaveEvent::Settled { .. } => (SAVE_SETTLED_FAULT, &SETTLED),
    };
    if testing::fault(point) && !fired.swap(true, Ordering::SeqCst) {
        return Err(SessionError::Wire(BackendError::new(
            ErrorCode::Internal,
            format!("test fault {point}"),
        )));
    }
    Ok(())
}

pub(crate) async fn persist(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    event: &SaveEvent,
    now: i64,
    agents: &Agents,
) -> Result<(), SessionError> {
    let projections = Projections {
        settled: Arc::new([]),
        wakes_again: false,
        stopping: false,
        banner_held: false,
        background_running: false,
        retiring: false,
    };
    persist_projected(store, state, changed, event, now, projections, agents).await
}

pub(crate) struct Projections {
    pub settled: Arc<[Arc<dyn SettledTurns>]>,
    pub wakes_again: bool,
    pub stopping: bool,
    pub banner_held: bool,
    pub background_running: bool,
    pub retiring: bool,
}

pub(crate) async fn persist_projected(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    event: &SaveEvent,
    now: i64,
    projections: Projections,
    agents: &Agents,
) -> Result<(), SessionError> {
    persist_and(store, state, changed, event, now, projections, agents, None)
        .await
        .map(drop)
}

pub(crate) type AlsoWrite =
    Box<dyn FnOnce(&Transaction<'_>) -> Result<Vec<NoticeChange>, SessionError> + Send + 'static>;

pub(crate) enum ExtraWrite {
    After(AlsoWrite),
    AgentStop(String),
    Report { key: String, delivered: bool },
}

pub(crate) async fn persist_with(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    now: i64,
    agents: &Agents,
    also: AlsoWrite,
) -> Result<Vec<NoticeChange>, SessionError> {
    persist_extra(store, state, changed, now, agents, ExtraWrite::After(also)).await
}

pub(crate) async fn persist_extra(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    now: i64,
    agents: &Agents,
    also: ExtraWrite,
) -> Result<Vec<NoticeChange>, SessionError> {
    let projections = Projections {
        settled: Arc::new([]),
        wakes_again: false,
        stopping: false,
        banner_held: false,
        background_running: false,
        retiring: false,
    };
    let event = SaveEvent::Changed;
    persist_and(
        store,
        state,
        changed,
        &event,
        now,
        projections,
        agents,
        Some(also),
    )
    .await
}

pub(crate) async fn persist_requeued(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    now: i64,
    agents: &Agents,
    settled: Arc<[Arc<dyn SettledTurns>]>,
    anchor: String,
) -> Result<(), SessionError> {
    let session_id = state.value.session.id.clone();
    let also: AlsoWrite = Box::new(move |tx| {
        for projection in settled.iter() {
            projection.requeued(tx, &session_id, &anchor)?;
        }
        Ok(Vec::new())
    });
    persist_with(store, state, changed, now, agents, also)
        .await
        .map(drop)
}

pub(crate) async fn persist_delivered(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    now: i64,
    agents: &Agents,
    settled: Arc<[Arc<dyn SettledTurns>]>,
    message_id: String,
) -> Result<(), SessionError> {
    let session_id = state.value.session.id.clone();
    let after = Arc::new(Mutex::new(Vec::new()));
    let committed = Arc::clone(&after);
    let also: AlsoWrite = Box::new(move |tx| {
        for projection in settled.iter() {
            if let Some(run) = projection.steer_delivered(tx, &session_id, &message_id, now)? {
                committed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(run);
            }
        }
        Ok(Vec::new())
    });
    persist_with(store, state, changed, now, agents, also).await?;
    for run in std::mem::take(&mut *after.lock().unwrap_or_else(PoisonError::into_inner)) {
        run();
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "the shared body of persist_projected and persist_with"
)]
pub(crate) async fn persist_and(
    store: &Store,
    state: &mut SessionState,
    changed: &ChangedBlocks,
    event: &SaveEvent,
    now: i64,
    projections: Projections,
    agents: &Agents,
    also: Option<ExtraWrite>,
) -> Result<Vec<NoticeChange>, SessionError> {
    if state.history_shed {
        return Err(SessionError::Wire(BackendError::new(
            ErrorCode::Internal,
            format!(
                "session {} was saved before its history was read back",
                state.value.session.id
            ),
        )));
    }
    crate::core::queue::tidy(&mut state.value.session);
    crate::core::sending::keep_created_only_while_alone(&mut state.value.session);
    let updated_at = if crate::core::idle_compaction::maintenance(&state.value) {
        state.saved.updated_at
    } else {
        now
    };
    let mut value = state.value.clone();
    value.revision = state.saved.revision + 1;
    value.updated_at = updated_at;
    let previous = state.saved.clone();
    let objectives_delivered = state.objectives_delivered.clone();
    let resume_account = state.resume_account.clone();
    let keeps_guard = crate::store::keeps_unknown_reset_auto_guard(&value);
    let unknown_reset_auto_guard = state.unknown_reset_auto_guard && keeps_guard;
    let (changed, event, agents) = (changed.clone(), event.clone(), agents.clone());
    let (saved, stored, after, notices, moved) = SessionStore::write(store, move |tx| {
        let mut changed = changed;
        let mut moved = false;
        if let Some(ExtraWrite::AgentStop(request)) = &also
            && let Some(ledger) = agents.as_deref()
        {
            ledger.stopped(tx, &previous, &value, request)?;
        }
        if let Some(ExtraWrite::Report { key, delivered }) = &also
            && let Some(ledger) = agents.as_deref()
        {
            let update = crate::core::safe_input::resolve_report(
                tx, &mut value, ledger, key, *delivered, now,
            )?;
            moved = update.fields;
            changed.merge(update);
        }
        if value.status != SessionStatus::Running
            && let Some(ledger) = agents.as_deref()
        {
            let reports = crate::core::safe_input::move_reports(tx, &mut value, ledger, now)?;
            moved |= reports.fields;
            changed.merge(reports);
        }
        let stored = SessionStore::save_delivered(
            tx,
            &value,
            Some(&previous),
            &changed,
            &event,
            agents.as_deref(),
            objectives_delivered.as_deref(),
            projections.wakes_again,
        )?;
        if keeps_guard {
            SessionStore::set_unknown_reset_auto_guard(
                tx,
                &value.session.id,
                unknown_reset_auto_guard,
            )?;
        }
        if let Some(binding) = resume_account.as_ref().filter(|binding| {
            crate::run::google_conversation_recoverable(&value.session, &binding.conversation)
        }) {
            SessionStore::write_resume_account(tx, &value.session.id, binding)?;
        }
        if matches!(event, SaveEvent::Settled { .. })
            && !(projections.stopping && value.status == SessionStatus::Interrupted)
        {
            SessionStore::set_pending_edit(tx, &value.session.id, None)?;
        }
        let notices = match also {
            Some(ExtraWrite::After(also)) => also(tx)?,
            Some(ExtraWrite::AgentStop(_)) => {
                if let Some(run) = &value.run_id {
                    SessionStore::request_user_stop(tx, &value.session.id, run)?;
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        let after = match &event {
            SaveEvent::Settled { .. }
                if !projections.settled.is_empty()
                    && !crate::core::idle_compaction::maintenance(&value) =>
            {
                project_settled(tx, &value, &projections, agents.as_deref(), now)?
            }
            _ => Vec::new(),
        };
        Ok((value, stored, after, notices, moved))
    })
    .await?;
    if moved {
        state.value.session = saved.session.clone();
    }
    state.value.revision = saved.revision;
    state.value.updated_at = saved.updated_at;
    state.saved = saved;
    state.stored = Some(stored);
    state.pending = ChangedBlocks::default();
    state.unknown_reset_auto_guard = unknown_reset_auto_guard;
    for run in after {
        run();
    }
    Ok(notices)
}

pub(crate) async fn project_held(
    store: &Store,
    saved: HostSession,
    settled: Arc<[Arc<dyn SettledTurns>]>,
    agents: &Agents,
    now: i64,
    stopping: bool,
    background_running: bool,
) -> Result<(), SessionError> {
    let agents = agents.clone();
    let after = SessionStore::write(store, move |tx| {
        let projections = Projections {
            settled,
            wakes_again: false,
            stopping,
            banner_held: false,
            background_running,
            retiring: false,
        };
        project_settled(tx, &saved, &projections, agents.as_deref(), now)
    })
    .await?;
    for run in after {
        run();
    }
    Ok(())
}

fn project_settled(
    tx: &Transaction<'_>,
    saved: &HostSession,
    projections: &Projections,
    agents: Option<&dyn AgentLedger>,
    now: i64,
) -> Result<Vec<AfterCommit>, SessionError> {
    let Some(summary) = SessionStore::summary(tx, &saved.session.id)? else {
        return Ok(Vec::new());
    };
    let subtree_settled = match agents {
        Some(agents) => agents.subtree_settled(tx, &saved.session.id)?,
        None => true,
    };
    let turn = SettledTurn {
        saved,
        summary: &summary,
        turn: settled_turn(saved),
        subtree_settled,
        wakes_again: projections.wakes_again,
        stopping: projections.stopping,
        retiring: projections.retiring,
        banner_held: projections.banner_held,
        background_running: projections.background_running,
    };
    let mut after = Vec::new();
    for projection in projections.settled.iter() {
        after.extend(projection.settled(tx, &turn, now)?);
    }
    Ok(after)
}

fn settled_turn(saved: &HostSession) -> Option<SettledTurnInfo> {
    let blocks = &saved.session.blocks;
    let index = recorded_turn_block(blocks, saved.run_id.as_deref()?)?;
    let Block::User(UserBlock {
        id,
        turn: Some(turn),
        ..
    }) = &*blocks[index]
    else {
        return None;
    };
    Some(SettledTurnInfo {
        anchor: id.clone(),
        run_id: turn.run_id.clone(),
        state: turn.state,
        error: turn.error.clone(),
        fallback: turn.fallback.clone(),
        quota: turn.quota.clone(),
    })
}

pub(crate) fn publish(events: &SessionEvents, state: &SessionState) {
    if let Some(stored) = state
        .stored
        .as_ref()
        .filter(|stored| stored.revision == state.saved.revision && !state.history_shed)
    {
        events.recent.record(&state.saved, stored);
    }
    publish_saved(events, &state.saved);
}
