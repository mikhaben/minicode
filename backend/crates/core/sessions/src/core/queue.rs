use minicode_kernel::LogCause;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::configure::turn_harness;
pub(crate) use super::report_dispatch::passive_reports;
use super::{CoreMsg, SessionCore, intents::compacting_turn};
use crate::agents::CreationKind;
use crate::api::SessionEvents;
use crate::attributes::ModuleCreation;
use crate::command::{ParsedCommand, command_signature, keep_origins, parse_command, same_file};
use crate::decide::{
    CommandContext, CoreState, Decision, SessionState, Turn, fields_changed, is_draft, save_now,
    start_turn,
};
use crate::effects::{self, Effect};
use crate::errors::{BlockKind, SessionError};
use crate::ports::Agents;
use crate::recovery;
use crate::store::{SaveEvent, SessionStore};
use minicode_kernel::{ClientId, Clock, CommandId};
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    AgentMessage, HostSession, MessagePresentation, QueuePause, QueueStatus, QueuedMessage,
    QueuedMessageBaseline, Session, SessionQueueEntryParams, SessionQueueParams,
    SessionQueueRemoveParams, SessionQueueUpdateParams, SessionSendParams, SessionStatus,
    SessionSteerParams,
};
use minicode_protocol::sessions::{SessionsSend, SessionsSteer};
use minicode_protocol::settings::{FollowUpBehavior, SettingChange, SettingKey};
use minicode_protocol::{AppId, Method};
use minicode_runtime::receipts::signature as receipt_signature;
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::continuation::CONTINUE_PROMPT;
use minicode_transcript::message_queue::{SubmitMode, queued_head, queued_message_for_submit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueueHold {
    pub client_id: ClientId,
    pub queue_id: String,
}

pub(crate) fn passive_waits(state: &CoreState, value: &HostSession) -> bool {
    switching_turn(value)
        || compacting_turn(value)
        || (state.safe_inputs.contains(&value.session.harness)
            && state.native_safe_disabled.contains(&value.session.id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DrainAction {
    Nothing,
    Steer(QueuedMessage),
    Send(QueuedMessage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DrainContext {
    pub closing: bool,
    pub update_reserved: bool,
    pub retiring: bool,
    pub switching_turn: bool,
    pub can_steer: bool,
    pub native_off: bool,
    pub follow_up: FollowUpBehavior,
    pub held_queue_id: Option<String>,
}

pub(crate) fn drain_decision(value: &HostSession, ctx: &DrainContext) -> DrainAction {
    let session = &value.session;
    let Some(head) = queued_head(session) else {
        return DrainAction::Nothing;
    };
    let blocked = ctx.closing
        || ctx.update_reserved
        || ctx.retiring
        || value.archived
        || compacting_turn(value)
        || session.queue_status == Some(QueueStatus::Paused)
        || session.usage_limit.is_some()
        || ctx.held_queue_id.as_deref() == Some(head.id.as_str())
        || (head
            .agent_messages
            .iter()
            .any(|message| message.delivery_id.is_some())
            && session.blocks.iter().any(|block| is_draft(block)))
        || (!head.agent_messages.is_empty()
            && session
                .sending
                .iter()
                .any(|message| message.refused.is_none()));
    if blocked {
        return DrainAction::Nothing;
    }
    let steer = value.status == SessionStatus::Running
        && !ctx.switching_turn
        && head.follow_up.unwrap_or(ctx.follow_up) == FollowUpBehavior::Steer
        && ctx.can_steer
        && !(ctx.native_off && !head.agent_messages.is_empty());
    if steer {
        return DrainAction::Steer(head.clone());
    }
    match queued_message_for_submit(session, &head.id, SubmitMode::Dispatch) {
        Some(head) => DrainAction::Send(head.clone()),
        None => DrainAction::Nothing,
    }
}

pub(crate) fn drain_command_id(session_id: &str, queue_id: &str) -> CommandId {
    CommandId(hex::encode(Sha256::digest(format!(
        "queue:{session_id}:{queue_id}"
    ))))
}

pub(crate) fn drain_command(
    session_id: &str,
    owner: AppId,
    action: DrainAction,
) -> Option<Result<(ParsedCommand, CommandContext), SessionError>> {
    let (steer, message) = match action {
        DrainAction::Nothing => return None,
        DrainAction::Steer(message) => (true, message),
        DrainAction::Send(message) => (false, message),
    };
    let ctx = CommandContext {
        user_origin: message.agent_messages.is_empty() && message.wake.is_none(),
        queued_message_id: Some(message.id.clone()),
        queued_actor: message.actor.map(|actor| *actor),
        messages: message.agent_messages,
        wake: message.wake,
        ..CommandContext::system(drain_command_id(session_id, &message.id), owner)
    };
    let presentation = Some(MessagePresentation {
        note_card: message.note_card,
        ci_context: message.ci_context,
    });
    let session_id = session_id.to_owned();
    let encoded = if steer {
        let params = SessionSteerParams {
            app: None,
            session_id,
            text: message.text,
            attachments: message.attachments,
            presentation,
            undo_ms: None,
        };
        serde_json::to_value(params).map(|params| (SessionsSteer::NAME, params))
    } else {
        let params = SessionSendParams {
            session_id,
            text: message.text,
            attachments: message.attachments,
            presentation,
            follow_up: message.follow_up,
            ..SessionSendParams::default()
        };
        serde_json::to_value(params).map(|params| (SessionsSend::NAME, params))
    };
    Some(
        encoded
            .map_err(|error| SessionError::Encode {
                what: "a queued message".to_owned(),
                source: error,
            })
            .and_then(|(method, params)| parse_command(method, params))
            .map(|command| (command, ctx)),
    )
}

pub(crate) fn signature(command: &ParsedCommand, ctx: &CommandContext) -> String {
    #[derive(Serialize)]
    struct Held<'a> {
        params: &'a ParsedCommand,
        client: Option<&'a str>,
    }
    #[derive(Serialize)]
    struct Attributed<'a> {
        params: &'a ParsedCommand,
        messages: &'a [AgentMessage],
    }
    #[derive(Serialize)]
    struct Created<'a> {
        params: &'a ParsedCommand,
        messages: &'a [AgentMessage],
        creator: &'a str,
        attached: bool,
        depth: u32,
        may_orchestrate: bool,
        reports: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        module: Option<&'a ModuleCreation>,
    }
    #[derive(Serialize)]
    struct Annotated<'a> {
        params: &'a ParsedCommand,
        module: &'a ModuleCreation,
    }
    if let Some(creation) = &ctx.creation {
        let created = Created {
            params: command,
            messages: &ctx.messages,
            creator: &creation.creator_id,
            attached: creation.kind == CreationKind::Attached,
            depth: creation.depth,
            may_orchestrate: creation.may_orchestrate,
            reports: creation.reports_at_creation,
            module: ctx.module.as_ref(),
        };
        return receipt_signature(command.method(), &created);
    }
    if let Some(module) = &ctx.module {
        let annotated = Annotated {
            params: command,
            module,
        };
        return receipt_signature(command.method(), &annotated);
    }
    if !ctx.messages.is_empty() {
        let attributed = Attributed {
            params: command,
            messages: &ctx.messages,
        };
        return receipt_signature(command.method(), &attributed);
    }
    match command {
        ParsedCommand::QueueHold(_) | ParsedCommand::QueueRelease(_) => {
            let held = Held {
                params: command,
                client: ctx.client.as_ref().map(|client| client.id.0.as_str()),
            };
            receipt_signature(command.method(), &held)
        }
        _ => command_signature(command),
    }
}

pub(crate) fn switching_turn(value: &HostSession) -> bool {
    value.status == SessionStatus::Running
        && turn_harness(&value.session).is_some_and(|harness| harness != value.session.harness)
}

pub(crate) fn queue(
    next: &mut HostSession,
    params: &SessionQueueParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let presentation = params.presentation.as_ref();
    let message = QueuedMessage {
        id: ctx.command_id.0.clone(),
        text: params.text.clone(),
        attachments: params.attachments.clone(),
        note_card: presentation.and_then(|shown| shown.note_card.clone()),
        ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
        follow_up: params.follow_up,
        agent_messages: ctx.messages.clone(),
        ..QueuedMessage::default()
    };
    let session = &mut next.session;
    session.queued_messages.push(message);
    if ctx.pause_queue && session.queue_status != Some(QueueStatus::Paused) {
        session.queue_status = Some(QueueStatus::Paused);
        session.queue_pause = Some(QueuePause::Stopped);
    } else {
        session.queue_status = session.queue_status.or(Some(QueueStatus::Active));
    }
    Ok((fields_changed(), vec![Effect::Drain]))
}

pub(crate) fn put_first(
    next: &mut HostSession,
    message: QueuedMessage,
) -> (ChangedBlocks, Vec<Effect>) {
    let session = &mut next.session;
    session.queued_messages.insert(0, message);
    session.queue_status = session.queue_status.or(Some(QueueStatus::Active));
    (fields_changed(), Vec::new())
}

pub(crate) fn update(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionQueueUpdateParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let entry = editable(state, next, &params.queue_id, ctx)?;
    let message = &mut next.session.queued_messages[entry];
    own(message)?;
    if message.wake.is_some() {
        return Err(SessionError::WakeNotEditable);
    }
    unchanged(message, params.expected.as_ref())?;
    let attachments = params.attachments.as_ref().unwrap_or(&message.attachments);
    if params.text.trim().is_empty() && attachments.is_empty() {
        return Err(SessionError::EmptyMessage);
    }
    message.text.clone_from(&params.text);
    if let Some(attachments) = &params.attachments {
        message.attachments = keep_origins(attachments, &message.attachments);
    }
    Ok((fields_changed(), vec![Effect::Drain]))
}

pub(crate) fn move_message(
    state: &CoreState,
    next: &mut HostSession,
    params: &minicode_protocol::sessions::SessionQueueMoveParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    use minicode_kernel::error::{BackendError, ErrorCode};
    let conflict = |message| BackendError::new(ErrorCode::Conflict, message).into();
    let forcing = super::steer::forcing_steer(state, next);
    let session = &mut next.session;
    let id = &params.queue_id;
    if session.sending.iter().any(|message| message.id == *id) {
        return Err(conflict(format!("queued message {id} is sending")));
    }
    let messages = &mut session.queued_messages;
    let position = |id: &str| {
        messages
            .iter()
            .position(|message| message.id == id)
            .ok_or_else(|| not_queued(id))
    };
    let from = position(id)?;
    let before = match &params.before_queue_id {
        Some(id) => position(id)?,
        None => messages.len(),
    };
    let to = before - usize::from(from < before);
    if from == to {
        return Ok((ChangedBlocks::default(), Vec::new()));
    }
    if forcing && (from == 0 || to == 0) {
        return Err(conflict("the first queued message is being sent".into()));
    }
    if messages[from.min(to)..=from.max(to)]
        .iter()
        .any(|row| held(state, &session.id, &row.id))
    {
        return Err(SessionError::QueueHeld);
    }
    let message = messages.remove(from);
    messages.insert(to, message);
    Ok((fields_changed(), Vec::new()))
}

pub(crate) fn remove(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionQueueRemoveParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let entry = editable(state, next, &params.queue_id, ctx)?;
    let message = &next.session.queued_messages[entry];
    let paused = next.session.queue_status == Some(QueueStatus::Paused);
    if !next.session.uncertain_queue_ids.contains(&message.id) && !(ctx.user_origin && paused) {
        own(message)?;
    }
    unchanged(message, params.expected.as_ref())?;
    let another_sender = !message.agent_messages.is_empty();
    let session = &mut next.session;
    session.queued_messages.remove(entry);
    let editing = session.editing_queued_message_id.as_deref();
    if !session
        .queued_messages
        .iter()
        .any(|message| Some(message.id.as_str()) == editing)
    {
        session.editing_queued_message_id = None;
    }
    if session.queued_messages.is_empty() {
        session.queue_status = None;
    }
    let mut effects = Vec::new();
    if another_sender {
        effects.push(Effect::QueueDiscarded {
            queue_id: params.queue_id.clone(),
        });
    }
    if held(state, &session.id, &params.queue_id) {
        effects.push(Effect::Hold(None));
    }
    effects.push(Effect::Drain);
    Ok((fields_changed(), effects))
}

pub(crate) fn hold(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionQueueEntryParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let queued = next
        .session
        .queued_messages
        .iter()
        .find(|message| message.id == params.queue_id);
    if let Some(message) = queued {
        own(message)?;
    }
    let client_id = holder(state, &next.session.id, ctx)?;
    if queued.is_none() {
        return Err(not_queued(&params.queue_id));
    }
    next.session.editing_queued_message_id = Some(params.queue_id.clone());
    let hold = QueueHold {
        client_id,
        queue_id: params.queue_id.clone(),
    };
    Ok((fields_changed(), vec![Effect::Hold(Some(hold))]))
}

pub(crate) fn release(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionQueueEntryParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    holder(state, &next.session.id, ctx)?;
    if let Some(hold) = state.holds.get(&next.session.id)
        && hold.queue_id != params.queue_id
    {
        return Err(SessionError::HoldMismatch(hold.queue_id.clone()));
    }
    next.session.editing_queued_message_id = None;
    Ok((fields_changed(), vec![Effect::Hold(None), Effect::Drain]))
}

pub(crate) fn resume(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    command_id: &str,
    now: i64,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session = &next.session;
    if next.status == SessionStatus::Running
        || session.queue_status != Some(QueueStatus::Paused)
        || session.queued_messages.is_empty()
    {
        return Err(SessionError::QueueNotPaused);
    }
    if session.queue_pause == Some(QueuePause::Edit) {
        next.session.queue_status = Some(QueueStatus::Active);
        return Ok((fields_changed(), vec![Effect::Drain]));
    }
    next.session.queue_status = Some(QueueStatus::Resuming);
    let turn = Turn {
        text: CONTINUE_PROMPT,
        attachments: &[],
        prompt: CONTINUE_PROMPT.to_owned(),
        note_card: None,
        ci_context: None,
        titles: false,
        compaction: None,
        agent_messages: &[],
        wake: None,
    };
    Ok(start_turn(state, Some(current), next, turn, command_id, now)?.submitted())
}

pub(crate) fn turn_ended(session: &mut Session) {
    if session.queue_status == Some(QueueStatus::Resuming) {
        session.queue_status = Some(QueueStatus::Active);
    }
}

pub(crate) fn tidy(session: &mut Session) {
    if session.queue_status != Some(QueueStatus::Paused) {
        session.queue_pause = None;
    }
    let queued = &session.queued_messages;
    session
        .uncertain_queue_ids
        .retain(|id| queued.iter().any(|message| &message.id == id));
}

pub(crate) fn pause(session: &mut Session) {
    if !session.queued_messages.is_empty() && session.queue_pause != Some(QueuePause::Edit) {
        session.queue_status = Some(QueueStatus::Paused);
        session.queue_pause = Some(QueuePause::Stopped);
    }
}

pub(crate) fn pause_for_edit(session: &mut Session) {
    session.queue_status = Some(QueueStatus::Paused);
    session.queue_pause = Some(QueuePause::Edit);
}

pub(crate) fn drain_refused(state: &CoreState, session_id: &str) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let mut next = current.clone();
    next.value.session.queue_status = Some(QueueStatus::Paused);
    next.value.session.queue_pause = Some(QueuePause::Refused);
    next.pending.fields = true;
    save_now(next)
}

pub(crate) fn stop_released(state: &CoreState, session_id: &str) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let session = &current.value.session;
    if session.queue_status != Some(QueueStatus::Paused)
        || session.queue_pause != Some(QueuePause::Stopped)
        || !session.uncertain_queue_ids.is_empty()
    {
        return Decision::default();
    }
    let mut next = current.clone();
    next.value.session.queue_status = Some(QueueStatus::Active);
    next.value.session.queue_pause = None;
    next.pending.fields = true;
    save_now(next)
}

pub(crate) fn hold_ended(state: &CoreState, session_id: &str) -> Decision {
    let Some(current) = state
        .sessions
        .get(session_id)
        .filter(|current| current.value.session.editing_queued_message_id.is_some())
    else {
        return Decision::default();
    };
    let mut next = current.clone();
    next.value.session.editing_queued_message_id = None;
    next.pending.fields = true;
    save_now(next)
}

fn editable(
    state: &CoreState,
    next: &HostSession,
    queue_id: &str,
    ctx: &CommandContext,
) -> Result<usize, SessionError> {
    let entry = next
        .session
        .queued_messages
        .iter()
        .position(|message| message.id == queue_id)
        .ok_or_else(|| not_queued(queue_id))?;
    if held_by_another(state, &next.session.id, queue_id, ctx) {
        return Err(SessionError::QueueHeld);
    }
    Ok(entry)
}

fn unchanged(
    message: &QueuedMessage,
    expected: Option<&QueuedMessageBaseline>,
) -> Result<(), SessionError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let same = message.text == expected.text
        && message.attachments.len() == expected.attachments.len()
        && message
            .attachments
            .iter()
            .zip(&expected.attachments)
            .all(|(file, expected)| same_file(file, expected));
    if same {
        Ok(())
    } else {
        Err(SessionError::QueuedMessageChanged(Box::new(
            message.clone(),
        )))
    }
}

pub(crate) fn own(message: &QueuedMessage) -> Result<(), SessionError> {
    if message.agent_messages.is_empty() {
        return Ok(());
    }
    Err(SessionError::Unsupported {
        reason: "agent_message",
        message: "another session's queued message is sent as it came, in its own turn".to_owned(),
    })
}

fn holder(
    state: &CoreState,
    session_id: &str,
    ctx: &CommandContext,
) -> Result<ClientId, SessionError> {
    let client = ctx.client.as_ref().ok_or(SessionError::ClientRequired)?;
    if state.holds.contains_key(session_id) && !holds(state, session_id, ctx) {
        return Err(SessionError::QueueHeld);
    }
    Ok(client.id.clone())
}

fn held(state: &CoreState, session_id: &str, queue_id: &str) -> bool {
    state
        .holds
        .get(session_id)
        .is_some_and(|hold| hold.queue_id == queue_id)
}

fn holds(state: &CoreState, session_id: &str, ctx: &CommandContext) -> bool {
    let caller = ctx.client.as_ref().map(|client| &client.id);
    state
        .holds
        .get(session_id)
        .is_some_and(|hold| Some(&hold.client_id) == caller)
}

pub(crate) fn held_by_another(
    state: &CoreState,
    session_id: &str,
    queue_id: &str,
    ctx: &CommandContext,
) -> bool {
    held(state, session_id, queue_id) && !holds(state, session_id, ctx)
}

pub(crate) fn not_queued(queue_id: &str) -> SessionError {
    SessionError::BlockNotFound {
        what: BlockKind::QueuedMessage,
        id: queue_id.to_owned(),
    }
}

pub(crate) async fn end_saved_holds(
    store: &Store,
    events: &SessionEvents,
    clock: &Clock,
    agents: &Agents,
) -> Result<(), SessionError> {
    let ids: Vec<String> = store
        .read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM sessions \
                 WHERE CASE WHEN json_valid(body) \
                 THEN json_extract(body, '$.session.editingQueuedMessageId') END IS NOT NULL \
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?;
    for id in ids {
        let key = id.clone();
        let found = SessionStore::read(store, move |conn| SessionStore::find(conn, &key)).await;
        let Some(value) = recovery::decodable(&id, found)? else {
            continue;
        };
        let mut state = SessionState::saved(value);
        state.value.session.editing_queued_message_id = None;
        effects::persist(
            store,
            &mut state,
            &fields_changed(),
            &SaveEvent::Changed,
            clock.now_ms(),
            agents,
        )
        .await?;
        effects::publish(events, &state);
    }
    Ok(())
}

pub(crate) async fn drainable(store: &Store) -> Result<Vec<String>, SessionError> {
    Ok(store
        .read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM sessions WHERE status = 'idle' AND archived = 0 \
                 AND CASE WHEN json_valid(body) \
                 THEN json_array_length(body, '$.session.queuedMessages') END > 0 \
                 AND coalesce(CASE WHEN json_valid(body) \
                 THEN json_extract(body, '$.session.queueStatus') END, '') <> 'paused' \
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?)
}

pub(crate) async fn forward_detaches(
    mut detached: broadcast::Receiver<ClientId>,
    core: mpsc::Sender<CoreMsg>,
    stop: CancellationToken,
) {
    loop {
        let message = tokio::select! {
            () = stop.cancelled() => return,
            () = core.closed() => return,
            received = detached.recv() => match received {
                Ok(client_id) => CoreMsg::ClientDetached { client_id },
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        event = "sessions.queue_holds",
                        subsystem = "sessions",
                        outcome = "lagged",
                        "missed {missed} client detaches, so every queue hold ends"
                    );
                    CoreMsg::HoldsLost
                }
                Err(RecvError::Closed) => return,
            },
        };
        if core.send(message).await.is_err() {
            return;
        }
    }
}

impl SessionCore {
    pub(super) async fn drain(&mut self, session_id: &str) {
        while super::boxed(|| self.drain_head(session_id)).await {}
    }

    async fn drain_head(&mut self, session_id: &str) -> bool {
        if self.load(session_id).await.is_err() {
            return false;
        }
        if self.settle_deferred(session_id) {
            return false;
        }
        if self.rotation_waits_for_admission(session_id) {
            return false;
        }
        self.reconcile_session_usage_limit(session_id).await;
        let pending = match self.deliveries(session_id).await {
            Ok(deliveries) => deliveries,
            Err(_) => return false,
        };
        if let Some(state) = self.state.sessions.get(session_id)
            && state.value.status == SessionStatus::Running
            && !switching_turn(&state.value)
            && self
                .state
                .safe_inputs
                .contains(&state.value.session.harness)
            && !self.state.native_safe_disabled.contains(session_id)
        {
            self.drain_safe_inputs(session_id).await;
            return false;
        }
        if self.deliveries_wait(session_id, &pending) {
            return false;
        }
        let Some(ctx) = self.drain_context(session_id).await else {
            return false;
        };
        if ctx.update_reserved {
            self.drain_on_release();
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return false;
        };
        let action = drain_decision(&state.value, &ctx);
        let owner = state.value.app;
        let command = match self.refresh_drain(session_id, action).await {
            Ok(Some(DrainAction::Send(head))) if self.queued_report_can_wait(session_id, &head) => {
                return self.return_passive(session_id, &[head.id]).await;
            }
            Ok(Some(action)) => drain_command(session_id, owner, action),
            Ok(None) => return true,
            Err(error) => Some(Err(error)),
        };
        let Some(command) = command else {
            return false;
        };
        let admitted = match command {
            Ok((command, mut ctx)) => {
                if matches!(command, ParsedCommand::Steer(_)) {
                    ctx.steer_block_id = pending
                        .iter()
                        .find(|delivery| {
                            delivery.explicit
                                && ctx.queued_message_id.as_deref()
                                    == Some(delivery.queue_id.as_str())
                        })
                        .map(|delivery| delivery.block_id.clone());
                }
                super::boxed(|| self.command(command, ctx)).await.map(drop)
            }
            Err(error) => Err(error),
        };
        let error = match admitted {
            Ok(()) => return false,
            Err(error) if update_reserved(&error) => {
                self.drain_on_release();
                return false;
            }
            Err(SessionError::BackgroundWorkRunning(tasks)) => {
                tracing::info!(
                    event = "sessions.drain",
                    subsystem = "sessions",
                    outcome = "held",
                    reason = "background_work_running",
                    tasks,
                    session_id,
                );
                return false;
            }
            Err(error) => error,
        };
        tracing::warn!(
            error_kind = %error.cause(),
            event = "sessions.drain",
            subsystem = "sessions",
            outcome = "error",
            session = %session_id,
            "cannot send the queued message, so the queue is paused: {error}"
        );
        let decision = drain_refused(&self.state, session_id);
        let _ = self.apply(session_id, decision).await;
        false
    }

    pub(super) async fn drain_sends(&self, session_id: &str) -> bool {
        if self
            .state
            .sessions
            .get(session_id)
            .is_none_or(|state| self.rotation_admission_held(&state.value))
        {
            return false;
        }
        match self.deliveries(session_id).await {
            Ok(pending) if !self.deliveries_wait(session_id, &pending) => {}
            _ => return false,
        }
        let Some(ctx) = self.drain_context(session_id).await else {
            return false;
        };
        self.state
            .sessions
            .get(session_id)
            .is_some_and(|state| matches!(drain_decision(&state.value, &ctx), DrainAction::Send(_)))
    }

    fn deliveries_wait(&self, session_id: &str, pending: &[super::safe_input::Delivery]) -> bool {
        !pending.is_empty()
            && !(self.state.native_safe_disabled.contains(session_id)
                && pending
                    .iter()
                    .all(|delivery| delivery.phase == super::safe_input::Phase::Waiting))
    }

    async fn drain_context(&self, session_id: &str) -> Option<DrainContext> {
        let (running, switching, harness) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| &state.value)
            .filter(|value| !value.session.queued_messages.is_empty())
            .map(|value| {
                let harness = turn_harness(&value.session).unwrap_or(value.session.harness);
                let running = value.status == SessionStatus::Running;
                (running, switching_turn(value), harness)
            })?;
        let follow_up = if running {
            self.follow_up().await
        } else {
            FollowUpBehavior::default()
        };
        Some(DrainContext {
            closing: self.state.closing,
            update_reserved: self.fence.reserved().await,
            retiring: self.lifecycle.retiring.contains(session_id),
            switching_turn: switching,
            can_steer: self
                .state
                .harnesses
                .get(&harness)
                .is_some_and(|harness| harness.capabilities.steer),
            native_off: self.state.safe_inputs.contains(&harness)
                && self.state.native_safe_disabled.contains(session_id),
            follow_up,
            held_queue_id: self
                .state
                .holds
                .get(session_id)
                .map(|hold| hold.queue_id.clone()),
        })
    }

    pub(super) fn drain_on_release(&mut self) {
        if self.awaiting_release {
            return;
        }
        self.awaiting_release = true;
        let (fence, outbox) = (self.fence.clone(), self.outbox.clone());
        tokio::spawn(async move {
            let mut changes = fence.changes();
            loop {
                if !fence.reserved().await {
                    let _ = outbox.send(CoreMsg::FenceReleased).await;
                    return;
                }
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() {
                        return;
                    },
                    () = outbox.closed() => return,
                }
            }
        });
    }

    pub(super) async fn fence_released(&mut self) {
        self.awaiting_release = false;
        let ids = match drainable(&self.store).await {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.drain",
                    subsystem = "sessions",
                    outcome = "error",
                    "cannot list the queues an update reservation held back: {error}"
                );
                return;
            }
        };
        for session_id in ids {
            self.drain(&session_id).await;
            self.release_if_idle(&session_id);
        }
    }

    pub(super) async fn end_holds(&mut self, client_id: Option<&ClientId>) {
        let ended: Vec<String> = self
            .state
            .holds
            .iter()
            .filter(|(_, hold)| client_id.is_none_or(|client| hold.client_id == *client))
            .map(|(session_id, _)| session_id.clone())
            .collect();
        for session_id in ended {
            self.state.holds.remove(&session_id);
            if self.load(&session_id).await.is_ok() && self.flush(&session_id).await.is_ok() {
                let decision = hold_ended(&self.state, &session_id);
                if self.apply(&session_id, decision).await.is_ok() {
                    self.drain(&session_id).await;
                }
            }
            self.release_if_idle(&session_id);
        }
    }

    pub(super) fn set_hold(&mut self, session_id: &str, hold: Option<QueueHold>) {
        match hold {
            Some(hold) => {
                self.state.holds.insert(session_id.to_owned(), hold);
            }
            None => {
                self.state.holds.remove(session_id);
            }
        }
    }

    pub(super) async fn follow_up(&self) -> FollowUpBehavior {
        match self
            .settings
            .values(vec![SettingKey::SessionsFollowUpBehavior])
            .await
        {
            Ok(values) => values
                .into_iter()
                .find_map(|value| match value {
                    SettingChange::SessionsFollowUpBehavior(behavior) => Some(behavior),
                    _ => None,
                })
                .unwrap_or_default(),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.drain",
                    subsystem = "sessions",
                    outcome = "error",
                    "cannot read sessions.followUpBehavior, so its default applies: {error}"
                );
                FollowUpBehavior::default()
            }
        }
    }
}

pub(super) fn update_reserved(error: &SessionError) -> bool {
    match error {
        SessionError::UpdateReserved => true,
        SessionError::Wire(error) => error.reason.as_deref() == Some("update_reserved"),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
