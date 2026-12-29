use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use minicode_harness::api::{InputWrite, SteerInput};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::sessions::{
    Actor, Block, HostSession, NoticeKind, QueuePause, QueueStatus, Session, SessionStatus,
    SystemBlock, UserBlock,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::message_queue::dequeue_queued_message;
use minicode_transcript::note_prompt::compose_note_message;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{CoreMsg, SessionCore, queue};
use crate::command::ParsedCommand;
use crate::decide::{self, is_draft};
use crate::effects;
use crate::errors::SessionError;
use crate::ports::ActionFact;
use crate::store::SessionStore;

mod pump;
mod reports;
pub(crate) use reports::{move_reports, resolve_report};

pub(super) fn can_steer(
    state: &crate::decide::CoreState,
    harness: minicode_harness::api::HarnessId,
    id: &str,
) -> bool {
    state
        .harnesses
        .get(&harness)
        .is_some_and(|h| h.capabilities.steer)
        && !(state.receipt_required.contains(&harness) && state.native_safe_disabled.contains(id))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UncertainPause {
    pub auto_paused: bool,
    pub notices: Vec<UncertainNotice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UncertainNotice {
    pub block_id: String,
    pub deliveries: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delivery {
    pub queue_id: String,
    pub id: String,
    pub block_id: String,
    pub process: Option<u64>,
    pub run_id: String,
    pub explicit: bool,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Waiting,
    Preparing,
    Writing,
    Sent,
    Queued,
    Stopping,
    Uncertain,
}

const RETURN_PASSIVE_FAULT: &str = "agents.return_passive";
static RETURN_FAULTED: AtomicBool = AtomicBool::new(false);

const UNCERTAIN: &str = "Delivery of a queued message is uncertain; the harness may already have consumed it or may still consume it. It will not be sent again automatically. The queue is paused.";

const UNCERTAIN_REST: &str = "is uncertain; the harness may already have consumed it or may still consume it. It will not be sent again automatically. The queue is paused.";

fn notice_text(value: &HostSession, uncertain: &[Delivery]) -> String {
    let sent = uncertain
        .iter()
        .filter(|delivery| delivery.phase == Phase::Uncertain)
        .filter_map(|delivery| {
            value
                .session
                .queued_messages
                .iter()
                .find(|queued| queued.id == delivery.queue_id)
        })
        .find_map(|queued| queued.agent_messages.first());
    let Some(message) = sent else {
        return UNCERTAIN.to_owned();
    };
    let mut named = Vec::new();
    if let Some(request) = &message.request_id {
        named.push(format!("request {request}"));
    }
    if let Some(generation) = message.generation {
        named.push(format!("generation {generation}"));
    }
    let named = if named.is_empty() {
        String::new()
    } else {
        format!(" ({})", named.join(", "))
    };
    format!(
        "Delivery of a message from {}{named} {UNCERTAIN_REST}",
        message.from
    )
}

fn is_uncertain_notice(text: &str) -> bool {
    text == UNCERTAIN
        || (text.starts_with("Delivery of a message from ") && text.ends_with(UNCERTAIN_REST))
}

fn notice(value: &mut HostSession, uncertain: &[Delivery]) -> ChangedBlocks {
    let text = notice_text(value, uncertain);
    value.session.queue_status = Some(QueueStatus::Paused);
    let block = SystemBlock {
        id: Uuid::new_v4().to_string(),
        text,
        notice: Some(NoticeKind::Error),
        interjection: None,
        auth_required: false,
        start_timed_out: false,
        question_answer: None,
    };
    let changed = ChangedBlocks {
        ids: vec![block.id.clone()],
        fields: true,
    };
    value.session.blocks.push(Arc::new(Block::System(block)));
    changed
}

fn mark_uncertain(value: &mut HostSession, deliveries: &[Delivery]) -> bool {
    let ids: Vec<String> = deliveries
        .iter()
        .filter(|d| d.phase == Phase::Uncertain)
        .map(|d| d.queue_id.clone())
        .collect();
    let marked = value.session.uncertain_queue_ids != ids;
    value.session.uncertain_queue_ids = ids;
    marked
}

pub(crate) fn recover(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    value: &mut HostSession,
    ledger: Option<&dyn crate::ports::AgentLedger>,
    now: i64,
) -> Result<ChangedBlocks, SessionError> {
    let mut deliveries = SessionStore::queued_deliveries(tx, id)?;
    let mut unknown = false;
    deliveries.retain_mut(|delivery| {
        if matches!(delivery.phase, Phase::Waiting | Phase::Preparing) {
            return false;
        }
        if delivery.phase != Phase::Uncertain {
            unknown = true;
        }
        delivery.phase = Phase::Uncertain;
        delivery.process = None;
        true
    });
    SessionStore::set_queued_deliveries(tx, id, &deliveries)?;
    let marked = mark_uncertain(value, &deliveries);
    let mut moved = ChangedBlocks::default();
    if let Some(ledger) = ledger {
        moved = move_reports(tx, value, ledger, now)?;
        deliveries.retain(|d| value.session.uncertain_queue_ids.contains(&d.queue_id));
        unknown &= !deliveries.is_empty();
    }
    unknown |= !deliveries.is_empty()
        && !value.session.blocks.iter().any(
            |block| matches!(&**block, Block::System(system) if is_uncertain_notice(&system.text)),
        );
    moved.merge(if unknown {
        notice(value, &deliveries)
    } else {
        ChangedBlocks {
            ids: Vec::new(),
            fields: marked,
        }
    });
    Ok(moved)
}

fn queued_user_steer(session: &Session, delivery: &Delivery) -> Option<ActionFact> {
    let message = session
        .queued_messages
        .iter()
        .find(|message| message.id == delivery.queue_id)?;
    if !message.agent_messages.is_empty() {
        return None;
    }
    let actor = message
        .actor
        .as_deref()
        .cloned()
        .unwrap_or_else(Actor::user);
    decide::user_steer_fact(session, actor, &message.text, &delivery.block_id)
}

fn consumed(value: &mut HostSession, delivery: &Delivery, now: i64) -> ChangedBlocks {
    let Some(message) = value
        .session
        .queued_messages
        .iter()
        .find(|m| m.id == delivery.queue_id)
        .cloned()
    else {
        return ChangedBlocks::default();
    };
    let mut changed = ChangedBlocks::default();
    for event in [
        minicode_harness::api::HarnessEvent::MessageCompleted,
        minicode_harness::api::HarnessEvent::ReasoningCompleted,
    ] {
        changed.merge(minicode_transcript::apply::apply_harness_event(
            &mut value.session,
            &event,
        ));
    }
    let actor = message.actor.clone().unwrap_or_else(|| {
        Box::new(match message.agent_messages.first() {
            Some(sent) => crate::provenance::sender(sent),
            None => Actor::user(),
        })
    });
    let user = UserBlock {
        id: delivery.block_id.clone(),
        actor: Some(actor),
        text: message.text,
        attachments: message.attachments,
        note_card: message.note_card.map(|note| note.card()),
        ci_context: message.ci_context,
        agent_messages: message.agent_messages,
        dispatched_at: Some(now),
        accepted_at: Some(now),
        ..UserBlock::default()
    };
    dequeue_queued_message(&mut value.session, &delivery.queue_id);
    value.session.blocks.push(Arc::new(Block::User(user)));
    changed.merge(ChangedBlocks {
        ids: vec![delivery.block_id.clone()],
        fields: true,
    });
    changed
}

pub(crate) fn pending_sessions(conn: &Connection) -> Result<Vec<String>, SessionError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id FROM sessions WHERE CASE WHEN json_valid(body) THEN json_array_length(body, '$.queuedDeliveries') ELSE 0 END > 0",
    )?;
    Ok(stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

impl SessionCore {
    pub(super) async fn safe_inputs_settled(&mut self, session_id: &str) {
        if self.state.sessions.get(session_id).is_some_and(|state| {
            self.state
                .retained_steers
                .contains(&state.value.session.harness)
        }) {
            super::boxed(|| self.safe_inputs_lost(session_id)).await;
            return;
        }
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        let before = deliveries.len();
        deliveries.retain(|delivery| !matches!(delivery.phase, Phase::Waiting | Phase::Preparing));
        if deliveries.len() != before {
            let _ = self.save_deliveries(session_id, deliveries).await;
        }
    }

    pub(super) async fn safe_inputs_stopping(&mut self, session_id: &str) {
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        if deliveries.is_empty() {
            return;
        }
        deliveries.retain_mut(|delivery| {
            if matches!(delivery.phase, Phase::Waiting | Phase::Preparing) {
                return false;
            }
            if delivery.phase != Phase::Uncertain {
                delivery.phase = Phase::Stopping;
            }
            true
        });
        let _ = self.save_deliveries(session_id, deliveries).await;
    }

    pub(super) async fn safe_input_capability(&mut self, session_id: &str, supported: bool) {
        if supported {
            self.state.native_safe_ready.insert(session_id.to_owned());
            self.state.native_safe_disabled.remove(session_id);
            self.pump_safe_input(session_id).await;
        } else {
            self.state.native_safe_ready.remove(session_id);
            self.state
                .native_safe_disabled
                .insert(session_id.to_owned());
            let next_turn = self.agent_steers_wait(session_id).await;
            if let Ok(mut deliveries) = self.deliveries(session_id).await {
                let before = deliveries.len();
                deliveries.retain(|delivery| {
                    (delivery.explicit && !next_turn.contains(&delivery.queue_id))
                        || !matches!(delivery.phase, Phase::Waiting | Phase::Preparing)
                });
                let mut changed = deliveries.len() != before;
                for delivery in &mut deliveries {
                    if delivery.phase == Phase::Preparing {
                        delivery.phase = Phase::Waiting;
                        changed = true;
                    }
                }
                if changed && self.save_deliveries(session_id, deliveries).await.is_err() {
                    return;
                }
            }
        }
        super::boxed(|| self.drain(session_id)).await;
    }

    async fn agent_steers_wait(&mut self, session_id: &str) -> Vec<String> {
        let Ok(deliveries) = self.deliveries(session_id).await else {
            return Vec::new();
        };
        let unwritten = |queue_id: &str| {
            !deliveries.iter().any(|d| {
                d.queue_id == queue_id && !matches!(d.phase, Phase::Waiting | Phase::Preparing)
            })
        };
        let passive: Vec<String> = self
            .state
            .sessions
            .get(session_id)
            .map(|state| {
                state
                    .value
                    .session
                    .queued_messages
                    .iter()
                    .filter(|message| {
                        message.follow_up == Some(FollowUpBehavior::Steer)
                            && unwritten(&message.id)
                            && super::report_dispatch::waits_for_independent_turn(message)
                    })
                    .map(|message| message.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.return_passive(session_id, &passive).await;
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for message in &mut state.value.session.queued_messages {
            if unwritten(&message.id)
                && (!message.agent_messages.is_empty()
                    || self
                        .state
                        .receipt_required
                        .contains(&state.value.session.harness))
                && message.follow_up == Some(FollowUpBehavior::Steer)
            {
                message.follow_up = Some(FollowUpBehavior::Queue);
                ids.push(message.id.clone());
            }
        }
        if !ids.is_empty() {
            state.pending.fields = true;
            let _ = self.apply(session_id, decide::saves_now()).await;
        }
        ids
    }

    pub(super) async fn deliveries(&self, session_id: &str) -> Result<Vec<Delivery>, SessionError> {
        let id = session_id.to_owned();
        SessionStore::read(&self.store, move |conn| {
            SessionStore::queued_deliveries(conn, &id)
        })
        .await
    }

    async fn save_deliveries(
        &mut self,
        session_id: &str,
        deliveries: Vec<Delivery>,
    ) -> Result<(), SessionError> {
        let id = session_id.to_owned();
        let stored = deliveries.clone();
        let saved = SessionStore::write(&self.store, move |tx| {
            SessionStore::set_queued_deliveries(tx, &id, &stored)
        })
        .await;
        if let Err(error) = &saved {
            self.save_failed(session_id, error);
        } else if let Some(state) = self.state.sessions.get_mut(session_id)
            && mark_uncertain(&mut state.value, &deliveries)
        {
            state.pending.fields = true;
            let _ = super::boxed(|| self.apply(session_id, decide::saves_now())).await;
        }
        saved
    }

    pub(super) async fn return_passive(&mut self, session_id: &str, queue_ids: &[String]) -> bool {
        let (Some(agents), Some(state)) =
            (self.agents.clone(), self.state.sessions.get(session_id))
        else {
            return false;
        };
        let taken: Vec<&minicode_protocol::sessions::QueuedMessage> = state
            .value
            .session
            .queued_messages
            .iter()
            .filter(|message| {
                queue_ids.contains(&message.id)
                    && super::report_dispatch::waits_for_independent_turn(message)
            })
            .collect();
        if taken.is_empty() {
            return false;
        }
        let mut reports: Vec<String> = taken
            .iter()
            .flat_map(|message| &message.agent_messages)
            .filter_map(|message| message.delivery_id.clone())
            .collect();
        reports.dedup();
        let taken: Vec<String> = taken.iter().map(|message| message.id.clone()).collect();
        let now = self.clock.now_ms();
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return false;
        };
        let queued = state.value.session.queued_messages.clone();
        for id in &taken {
            dequeue_queued_message(&mut state.value.session, id);
        }
        let mut changed = state.pending.clone();
        changed.fields = true;
        let (id, returned, dequeued) = (session_id.to_owned(), reports.clone(), taken.clone());
        let also: effects::AlsoWrite = Box::new(move |tx| {
            let mut deliveries = SessionStore::queued_deliveries(tx, &id)?;
            deliveries.retain(|delivery| !dequeued.contains(&delivery.queue_id));
            SessionStore::set_queued_deliveries(tx, &id, &deliveries)?;
            if testing::fault(RETURN_PASSIVE_FAULT) && !RETURN_FAULTED.swap(true, Ordering::SeqCst)
            {
                return Err(SessionError::Wire(BackendError::new(
                    ErrorCode::Internal,
                    format!("test fault {RETURN_PASSIVE_FAULT}"),
                )));
            }
            agents.returned(tx, &returned)?;
            Ok(Vec::new())
        });
        let saved = Box::pin(effects::persist_with(
            &self.store,
            state,
            &changed,
            now,
            &self.agents,
            also,
        ))
        .await;
        if let Err(error) = saved {
            state.value.session.queued_messages = queued;
            tracing::warn!(
                error_kind = %minicode_kernel::LogCause::cause(&error),
                event = "agents.notice",
                subsystem = "sessions",
                outcome = "error",
                session_id,
                "cannot return passive reports that no turn took"
            );
            return false;
        }
        effects::publish(&self.events, state);
        self.reports_dirty = true;
        for delivery in &reports {
            tracing::info!(
                event = "agents.notice",
                subsystem = "sessions",
                outcome = "returned",
                delivery = delivery.as_str(),
                session_id,
            );
        }
        true
    }

    pub(super) async fn safe_input_boundary_closed(
        &mut self,
        session_id: &str,
        queue_ids: &[String],
        same_run: bool,
    ) {
        if self.load(session_id).await.is_err() {
            return;
        }
        self.return_passive(session_id, queue_ids).await;
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            let mut changed = false;
            for message in &mut state.value.session.queued_messages {
                if queue_ids.contains(&message.id)
                    && !message.agent_messages.is_empty()
                    && message.follow_up == Some(FollowUpBehavior::Steer)
                {
                    message.follow_up = Some(FollowUpBehavior::Queue);
                    changed = true;
                }
            }
            if changed {
                state.pending.fields = true;
                let _ = self.apply(session_id, decide::saves_now()).await;
            }
        }
        if same_run {
            return;
        }
        if self.running(session_id).is_some() {
            self.pump_safe_input(session_id).await;
            super::boxed(|| self.drain_safe_inputs(session_id)).await;
        } else if self
            .state
            .sessions
            .get(session_id)
            .is_some_and(|state| state.value.status == SessionStatus::Idle)
        {
            super::boxed(|| self.drain(session_id)).await;
        }
    }

    async fn safe_input_refused(&mut self, session_id: &str, queue_id: &str, reason: &str) {
        if self
            .return_passive(session_id, &[queue_id.to_owned()])
            .await
        {
            return;
        }
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            let session = &mut state.value.session;
            if let Some(message) = session
                .queued_messages
                .iter_mut()
                .find(|m| m.id == queue_id && !m.agent_messages.is_empty())
            {
                message.follow_up = Some(FollowUpBehavior::Queue);
            }
            session.queue_status = Some(QueueStatus::Paused);
            session.queue_pause = Some(QueuePause::Refused);
            let block = SystemBlock {
                id: Uuid::new_v4().to_string(),
                text: format!(
                    "The harness did not accept a queued message; it remains queued: {reason}"
                ),
                notice: Some(NoticeKind::Error),
                interjection: None,
                auth_required: false,
                start_timed_out: false,
                question_answer: None,
            };
            state.pending.merge(ChangedBlocks {
                ids: vec![block.id.clone()],
                fields: true,
            });
            state
                .value
                .session
                .blocks
                .push(Arc::new(Block::System(block)));
            let _ = self.apply(session_id, decide::saves_now()).await;
        }
    }

    pub(super) async fn check_safe_input_command(
        &self,
        command: &ParsedCommand,
    ) -> Result<(), SessionError> {
        let Some(id) = command.session_id() else {
            return Ok(());
        };
        if matches!(
            command,
            ParsedCommand::QueueResume(_) | ParsedCommand::QueueForceSteer(_)
        ) && self
            .deliveries(id)
            .await?
            .iter()
            .any(|d| d.phase == Phase::Uncertain)
        {
            return Err(
                BackendError::new(minicode_kernel::error::ErrorCode::Busy, UNCERTAIN)
                    .with_reason("session_busy")
                    .into(),
            );
        }
        if let ParsedCommand::QueueMove(params) = command
            && self
                .deliveries(id)
                .await?
                .iter()
                .any(|delivery| delivery.queue_id == params.queue_id)
        {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("queued message {} is steering", params.queue_id),
            )
            .into());
        }
        let queued = match command {
            ParsedCommand::QueueUpdate(p) => Some(p.queue_id.as_str()),
            ParsedCommand::QueueRemove(p) => Some(p.queue_id.as_str()),
            ParsedCommand::QueueHold(p) | ParsedCommand::QueueSteer(p) => Some(p.queue_id.as_str()),
            _ => None,
        };
        if let Some(queued) = queued {
            for delivery in self.deliveries(id).await? {
                let steered_again = matches!(command, ParsedCommand::QueueSteer(_))
                    && !matches!(delivery.phase, Phase::Stopping | Phase::Uncertain);
                if delivery.queue_id == queued
                    && !steered_again
                    && !(matches!(command, ParsedCommand::QueueRemove(_))
                        && delivery.phase == Phase::Uncertain)
                {
                    let message = if delivery.phase == Phase::Uncertain {
                        UNCERTAIN
                    } else {
                        "this queued message is being prepared or delivered to the harness; wait for its delivery result"
                    };
                    return Err(BackendError::new(
                        minicode_kernel::error::ErrorCode::Busy,
                        message,
                    )
                    .with_reason("session_busy")
                    .into());
                }
            }
        }
        Ok(())
    }

    async fn safe_allowed(&mut self, session_id: &str, explicit: bool) -> bool {
        if self.rotation_waits_for_admission(session_id) {
            return false;
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return false;
        };
        let value = &state.value;
        value.status == SessionStatus::Running
            && (self.state.safe_inputs.contains(&value.session.harness)
                || (explicit && self.state.retained_steers.contains(&value.session.harness)))
            && !self.state.native_safe_disabled.contains(session_id)
            && !queue::switching_turn(value)
            && !self.state.closing
            && !self.lifecycle.retiring.contains(session_id)
            && value.session.usage_limit.is_none()
            && (explicit
                || !matches!(
                    value.session.queue_status,
                    Some(QueueStatus::Paused | QueueStatus::Resuming)
                ))
            && self
                .running(session_id)
                .is_some_and(|run| !run.cancelled && !run.compacting && !run.safe_input_closed)
            && !self.settle_deferred(session_id)
            && !self.fence.reserved().await
    }

    pub(super) async fn drain_safe_inputs(&mut self, session_id: &str) {
        let Ok(deliveries) = self.deliveries(session_id).await else {
            return;
        };
        let steer = self.state.sessions.get(session_id).and_then(|state| {
            state
                .value
                .session
                .queued_messages
                .iter()
                .find(|m| {
                    !m.agent_messages.is_empty()
                        && m.follow_up == Some(FollowUpBehavior::Steer)
                        && !deliveries.iter().any(|d| d.queue_id == m.id)
                })
                .map(|m| m.id.clone())
        });
        if let Some(id) = steer {
            self.begin_safe_input(session_id, &id, Some(id.clone()))
                .await;
            return;
        }
        if !self.safe_allowed(session_id, false).await {
            return;
        }
        if deliveries.iter().any(|d| {
            matches!(
                d.phase,
                Phase::Waiting | Phase::Preparing | Phase::Writing | Phase::Sent | Phase::Uncertain
            )
        }) {
            return;
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return;
        };
        let next = state
            .value
            .session
            .queued_messages
            .iter()
            .find(|m| !deliveries.iter().any(|d| d.queue_id == m.id));
        let Some(message) = next else {
            return;
        };
        let follow_up = match message.follow_up {
            Some(follow_up) => follow_up,
            None => self.follow_up().await,
        };
        if follow_up != FollowUpBehavior::Steer
            || self
                .state
                .holds
                .get(session_id)
                .is_some_and(|h| h.queue_id == message.id)
            || (message
                .agent_messages
                .iter()
                .any(|m| m.delivery_id.is_some())
                && state.value.session.blocks.iter().any(|b| is_draft(b)))
        {
            return;
        }
        let queue_id = message.id.clone();
        self.begin_safe_input(session_id, &queue_id, None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fixtures::value;
    use crate::store::SaveEvent;
    use minicode_protocol::sessions::QueuedMessage;

    fn queued_value() -> HostSession {
        let mut value = value("safe", vec![]);
        value.session.queued_messages.push(QueuedMessage {
            id: "queued".into(),
            text: "Keep me".into(),
            attachments: vec![serde_json::from_value(serde_json::json!({
                "path":"/fixture/image.png","name":"image.png","mimeType":"image/png","kind":"image","size":4
            })).unwrap()],
            note_card: None,
            ci_context: None,
            follow_up: Some(minicode_protocol::settings::FollowUpBehavior::Queue),
            agent_messages: vec![serde_json::from_value(serde_json::json!({
                "version":1,"kind":"outcome","from":"child","to":"parent","generation":7,
                "requestId":"request","deliveryId":"delivery","status":"settled","truncated":false,"body":"Exact report body"
            })).unwrap()],
            ..QueuedMessage::default()
        });
        value.session.queue_status = Some(QueueStatus::Active);
        value
    }

    fn delivery(phase: Phase) -> Delivery {
        Delivery {
            queue_id: "queued".into(),
            id: "native-id".into(),
            block_id: "block-id".into(),
            process: Some(9),
            run_id: "run".into(),
            explicit: false,
            phase,
        }
    }

    #[test]
    fn consumption_keeps_report_attribution_and_is_idempotent() {
        let mut value = queued_value();
        let report = serde_json::from_value(serde_json::json!({
            "version":1,"kind":"outcome","from":"child","to":"parent","generation":7,
            "requestId":"request","deliveryId":"delivery","status":"settled","truncated":false,"body":"Exact report body"
        })).unwrap();
        value.session.queued_messages[0].agent_messages = vec![report];
        let original = value.session.queued_messages[0].clone();
        let changed = consumed(&mut value, &delivery(Phase::Queued), 42);
        assert!(!changed.is_empty());
        assert!(value.session.queued_messages.is_empty());
        let Block::User(user) = &*value.session.blocks[0] else {
            panic!("consumed report has no user block")
        };
        assert_eq!(user.agent_messages, original.agent_messages);
        assert_eq!(user.text, original.text);
        assert_eq!(user.id, "block-id");
        assert_eq!(user.accepted_at, Some(42));
        assert!(consumed(&mut value, &delivery(Phase::Queued), 43).is_empty());
        assert_eq!(value.session.blocks.len(), 1);
    }

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        conn.execute(
            "INSERT INTO projects (id, cwd, name) VALUES ('p1', '/test', 'test')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn pending_scan_does_not_break_recovery_of_an_unrelated_invalid_session() {
        let mut conn = database();
        let value = queued_value();
        let tx = conn.transaction().unwrap();
        SessionStore::save(
            &tx,
            &value,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
        .unwrap();
        tx.execute(
            "UPDATE sessions SET body = 'not-json' WHERE id = 'safe'",
            [],
        )
        .unwrap();
        assert!(pending_sessions(&tx).unwrap().is_empty());
    }

    #[test]
    fn ordinary_saves_preserve_pending_identity_and_queue_removal_clears_it_atomically() {
        let mut conn = database();
        let mut value = queued_value();
        let tx = conn.transaction().unwrap();
        SessionStore::save(
            &tx,
            &value,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
        .unwrap();
        SessionStore::set_queued_deliveries(&tx, "safe", &[delivery(Phase::Writing)]).unwrap();
        tx.commit().unwrap();
        let original = value.clone();
        value.revision += 1;
        value.session.title = "Unrelated save".into();
        let tx = conn.transaction().unwrap();
        SessionStore::save(
            &tx,
            &value,
            Some(&original),
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
        .unwrap();
        assert_eq!(
            SessionStore::queued_deliveries(&tx, "safe").unwrap(),
            [delivery(Phase::Writing)]
        );
        tx.commit().unwrap();
        let original = value.clone();
        value.session.queued_messages.clear();
        let tx = conn.transaction().unwrap();
        SessionStore::save(
            &tx,
            &value,
            Some(&original),
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
        .unwrap();
        assert!(
            SessionStore::queued_deliveries(&tx, "safe")
                .unwrap()
                .is_empty()
        );
        tx.rollback().unwrap();
        assert_eq!(
            SessionStore::queued_deliveries(&conn, "safe").unwrap(),
            [delivery(Phase::Writing)],
            "rollback cannot acknowledge delivery"
        );
    }

    #[test]
    fn restart_distinguishes_unwritten_intent_from_possible_native_delivery_without_replay() {
        for phase in [
            Phase::Waiting,
            Phase::Preparing,
            Phase::Writing,
            Phase::Sent,
            Phase::Queued,
            Phase::Stopping,
            Phase::Uncertain,
        ] {
            let mut conn = database();
            let mut value = queued_value();
            let tx = conn.transaction().unwrap();
            SessionStore::save(
                &tx,
                &value,
                None,
                &ChangedBlocks::default(),
                &SaveEvent::Changed,
                None,
            )
            .unwrap();
            SessionStore::set_queued_deliveries(&tx, "safe", &[delivery(phase)]).unwrap();
            recover(&tx, "safe", &mut value, None, 0).unwrap();
            let pending = SessionStore::queued_deliveries(&tx, "safe").unwrap();
            let unwritten = matches!(phase, Phase::Waiting | Phase::Preparing);
            assert_eq!(pending.is_empty(), unwritten);
            assert_eq!(
                value.session.queued_messages,
                queued_value().session.queued_messages
            );
            if !unwritten {
                assert_eq!(pending[0].phase, Phase::Uncertain);
                assert_eq!(
                    pending[0].process, None,
                    "a restarted process counter cannot inherit native delivery ownership"
                );
                if phase != Phase::Uncertain {
                    assert_eq!(value.session.queue_status, Some(QueueStatus::Paused));
                }
            }
            let blocks = value.session.blocks.len();
            recover(&tx, "safe", &mut value, None, 0).unwrap();
            assert_eq!(
                value.session.blocks.len(),
                blocks,
                "recovery must not repeat the uncertainty notice"
            );
        }
    }

    fn notice_of(value: &HostSession) -> Vec<&str> {
        value
            .session
            .blocks
            .iter()
            .filter_map(|block| match &**block {
                Block::System(system) if is_uncertain_notice(&system.text) => {
                    Some(system.text.as_str())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_uncertain_notice_names_the_agent_message_it_holds() {
        let mut value = queued_value();
        notice(&mut value, &[delivery(Phase::Uncertain)]);
        assert_eq!(
            notice_of(&value),
            [
                "Delivery of a message from child (request request, generation 7) is uncertain; \
              the harness may already have consumed it or may still consume it. It will not be \
              sent again automatically. The queue is paused."
            ]
        );
        let mut own = queued_value();
        own.session.queued_messages[0].agent_messages.clear();
        notice(&mut own, &[delivery(Phase::Uncertain)]);
        assert_eq!(notice_of(&own), [UNCERTAIN]);
    }
}
