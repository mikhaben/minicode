use super::*;
use crate::agents::reports::{batch_part_text, delivery_text, fit_reports};
use crate::ports::AgentLedger;
use minicode_protocol::{
    AppId,
    sessions::{AgentMessage, QueuedMessage},
};
use minicode_transcript::agent_app::{
    BatchPart, is_batch_text, is_partial_batch_text, is_waiting_batch_text,
};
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
        && messages.iter().all(|m| {
            m.to == session.id
                && (m.from != session.id
                    || m.delivery_id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("uncertain:") || id.starts_with("close:")))
        })
        && (row.text == delivery_text(messages)
            || [BatchPart::End, BatchPart::More, BatchPart::Later]
                .into_iter()
                .any(|part| row.text == batch_part_text(messages, "", Some(part), 0))
            || (row.text.contains("minicode-cli sessions read")
                && [
                    None,
                    Some(BatchPart::End),
                    Some(BatchPart::More),
                    Some(BatchPart::Later),
                ]
                .into_iter()
                .any(|part| {
                    fit_reports(messages, part, row.text.chars().count()).as_deref()
                        == Some(&row.text)
                })))
}

pub(super) fn report(value: &HostSession, d: &Delivery) -> bool {
    report_row(value, d).is_some()
}

pub(super) fn report_row<'a>(value: &'a HostSession, d: &Delivery) -> Option<&'a QueuedMessage> {
    value
        .session
        .queued_messages
        .iter()
        .find(|row| row.id == d.queue_id && eligible(value, row))
}

fn retained_text(offered: &str, count: usize, messages: &[AgentMessage]) -> String {
    if messages.len() == count {
        return offered.to_owned();
    }
    let part = if is_waiting_batch_text(offered) {
        BatchPart::More
    } else if is_partial_batch_text(offered) {
        BatchPart::Later
    } else if is_batch_text(offered) {
        BatchPart::End
    } else {
        return delivery_text(messages);
    };
    if offered.contains("minicode-cli sessions read")
        && let Some(short) = fit_reports(messages, Some(part), offered.chars().count())
        && short.chars().count() <= crate::command::PROMPT_CHARS as usize
    {
        return short;
    }
    batch_part_text(messages, "", Some(part), 0)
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
        let text = retained_text(&row.text, row.agent_messages.len(), &messages);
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
                text,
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

pub(crate) fn resolve_report(
    tx: &Transaction<'_>,
    value: &mut HostSession,
    ledger: &dyn AgentLedger,
    key: &str,
    delivered: bool,
    now: i64,
) -> Result<ChangedBlocks, SessionError> {
    let session = &mut value.session;
    let Some(at) = session.blocks.iter().position(|b| b.id() == key) else {
        return Ok(ChangedBlocks::default());
    };
    let Block::User(user) = Arc::make_mut(&mut session.blocks[at]) else {
        return Ok(ChangedBlocks::default());
    };
    if user.accepted_at.is_some()
        || user.turn.is_some()
        || user.dispatched_at.is_none()
        || user.agent_messages.is_empty()
    {
        return Ok(ChangedBlocks::default());
    }
    let original_count = user.agent_messages.len();
    let mut kept = Vec::new();
    for message in std::mem::take(&mut user.agent_messages) {
        if ledger.resolve_report(tx, &session.id, &message, delivered)? {
            kept.push(message);
        }
    }
    if let Some(primary) = crate::provenance::primary_message(&kept) {
        if delivered {
            user.accepted_at = Some(now);
        }
        user.actor = Some(Box::new(crate::provenance::sender(primary)));
        user.text = retained_text(&user.text, original_count, &kept);
        user.agent_messages = kept;
    } else {
        session.blocks.remove(at);
    }
    Ok(ChangedBlocks {
        fields: true,
        ids: vec![key.to_owned()],
    })
}

impl SessionCore {
    pub(in crate::core) fn defer_uncertain_pointers(
        &self,
        watcher: &str,
        reports: &mut Vec<crate::ports::PendingReport>,
    ) {
        if !reports
            .iter()
            .any(|r| r.delivery_id.starts_with("uncertain:"))
        {
            return;
        }
        let Some(state) = self.state.sessions.get(watcher) else {
            return;
        };
        let session = &state.value.session;
        let wait = !session.queued_messages.is_empty()
            || session.queue_status == Some(QueueStatus::Paused)
            || self.reports_held(watcher);
        reports.retain(|report| {
            let Some(original) = report.delivery_id.strip_prefix("uncertain:") else {
                return true;
            };
            !wait
                && !self.report_writes.iter().any(|(id, (owner, process))| {
                    if owner != watcher {
                        return false;
                    }
                    let key = block_id(Some(*process), id);
                    session.blocks.iter().rev().any(|b| {
                        let Block::User(user) = &**b else {
                            return false;
                        };
                        user.id == key
                            && user
                                .agent_messages
                                .iter()
                                .any(|m| m.delivery_id.as_deref() == Some(original))
                    })
                })
        })
    }

    pub(super) async fn late_report(
        &mut self,
        session_id: &str,
        process: u64,
        id: &str,
        delivered: bool,
    ) {
        if self.agents.is_none() || self.load(session_id).await.is_err() {
            return;
        }
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        let key = block_id(Some(process), id);
        if !state.value.session.blocks.iter().any(|b| b.id() == key) {
            return;
        }
        let changed = state.pending.clone();
        let write = effects::ExtraWrite::Report { key, delivered };
        match effects::persist_extra(
            &self.store,
            state,
            &changed,
            self.clock.now_ms(),
            &self.agents,
            write,
        )
        .await
        {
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
    row.agent_messages[0].body = "&".repeat(20_000);
    row.agent_messages[0].status = Some(minicode_protocol::sessions::AgentMessageStatus::Settled);
    row.text = fit_reports(&row.agent_messages, None, 16_000).unwrap();
    assert!(eligible(&value, &row));
    row.text.push_str("\nuser text");
    assert!(!eligible(&value, &row));
    row.agent_messages[0].kind = AgentMessageKind::Task;
    row.text = delivery_text(&row.agent_messages);
    assert!(!eligible(&value, &row));
}
