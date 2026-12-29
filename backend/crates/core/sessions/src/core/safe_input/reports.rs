use super::*;
use crate::agents::reports::{batch_part_text, delivery_text};
use crate::ports::AgentLedger;
use minicode_protocol::{AppId, sessions::QueuedMessage};
use minicode_transcript::agent_app::BatchPart;
use rusqlite::Transaction;

fn eligible(value: &HostSession, row: &QueuedMessage) -> bool {
    let session = &value.session;
    let messages = &row.agent_messages;
    value.app == AppId::MINICODE
        && session.editing_queued_message_id.as_deref() != Some(&row.id)
        && row.attachments.is_empty()
        && row.note_card.is_none()
        && row.ci_context.is_none()
        && row.wake.is_none()
        && !row.actor.as_deref().is_some_and(Actor::is_user)
        && super::super::report_dispatch::batched_report(session, messages)
        && messages
            .iter()
            .all(|m| m.from != session.id && m.to == session.id)
        && (row.text == delivery_text(messages)
            || [BatchPart::End, BatchPart::More, BatchPart::Later]
                .into_iter()
                .any(|part| row.text == batch_part_text(messages, "", Some(part), 0)))
}

pub(super) fn report(value: &HostSession, d: &Delivery) -> bool {
    value
        .session
        .queued_messages
        .iter()
        .any(|row| row.id == d.queue_id && eligible(value, row))
}

fn block_id(process: Option<u64>, id: &str) -> String {
    format!("uncertain-input:{}:{id}", process.unwrap_or_default())
}

pub(crate) fn move_reports(
    tx: &Transaction<'_>,
    value: &mut HostSession,
    ledger: &dyn AgentLedger,
    now: i64,
) -> Result<ChangedBlocks, SessionError> {
    let mut changed = ChangedBlocks::default();
    if value.session.uncertain_queue_ids.is_empty() || value.app != AppId::MINICODE {
        return Ok(changed);
    }
    let deliveries = SessionStore::queued_deliveries(tx, &value.session.id)?;
    for d in deliveries.iter().filter(|d| d.phase == Phase::Uncertain) {
        if !report(value, d) {
            continue;
        }
        let session = &mut value.session;
        let Some(row) = session
            .queued_messages
            .iter()
            .find(|row| row.id == d.queue_id)
        else {
            continue;
        };
        let mut messages = Vec::new();
        for m in &row.agent_messages {
            if ledger.uncertain_report(tx, &session.id, m)? {
                messages.push(m.clone());
            }
        }
        let pause = session.queue_pause;
        dequeue_queued_message(session, &d.queue_id);
        if pause.is_some() {
            session.queue_status = Some(QueueStatus::Paused);
        }
        changed.fields = true;
        if let Some(primary) = crate::provenance::primary_message(&messages) {
            let id = block_id(d.process, &d.id);
            let block = UserBlock {
                id: id.clone(),
                actor: Some(Box::new(crate::provenance::sender(primary))),
                text: delivery_text(&messages),
                agent_messages: messages,
                dispatched_at: Some(now),
                ..UserBlock::default()
            };
            session.blocks.push(Arc::new(Block::User(block)));
            changed.ids.push(id);
        }
    }
    if changed.fields {
        queue::tidy(&mut value.session);
    }
    Ok(changed)
}

impl SessionCore {
    pub(super) async fn late_report(&mut self, session_id: &str, process: u64, id: &str) {
        let Some(ledger) = self.agents.clone() else {
            return;
        };
        if self.load(session_id).await.is_err() {
            return;
        }
        let now = self.clock.now_ms();
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        let key = block_id(Some(process), id);
        let Some(block) = state
            .value
            .session
            .blocks
            .iter_mut()
            .find(|b| b.id() == key)
        else {
            return;
        };
        let Block::User(user) = Arc::make_mut(block) else {
            return;
        };
        if user.accepted_at.is_some()
            || user.turn.is_some()
            || user.dispatched_at.is_none()
            || user.agent_messages.is_empty()
        {
            return;
        }
        user.accepted_at = Some(now);
        let ids = user
            .agent_messages
            .iter()
            .filter_map(|m| m.delivery_id.clone())
            .collect::<Vec<_>>();
        let mut changed = state.pending.clone();
        changed.ids.push(key);
        let also: effects::AlsoWrite = Box::new(move |tx| {
            ledger.accepted(tx, &ids)?;
            Ok(Vec::new())
        });
        match effects::persist_with(&self.store, state, &changed, now, &self.agents, also).await {
            Ok(_) => effects::publish(&self.events, state),
            Err(error) => self.save_failed(session_id, &error),
        }
    }
}

#[test]
fn a_mixed_user_message_or_task_must_never_be_replaced_by_a_report_pointer() {
    use minicode_protocol::sessions::{AgentMessage, AgentMessageKind};
    let value = crate::core::fixtures::value("parent", vec![]);
    let mut row = QueuedMessage {
        agent_messages: vec![AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            delivery_id: Some("id".into()),
            from: "child".into(),
            to: "parent".into(),
            body: "report".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    row.text = delivery_text(&row.agent_messages);
    assert!(eligible(&value, &row));
    row.text.push_str("\nuser text");
    assert!(!eligible(&value, &row));
    row.agent_messages[0].kind = AgentMessageKind::Task;
    row.text = delivery_text(&row.agent_messages);
    assert!(!eligible(&value, &row));
}
