use super::*;
use crate::agents::reports::{routine, self_stop};
use crate::ports::{ClaimedReport, PendingReport};
use minicode_protocol::sessions::AgentMessage;
use minicode_transcript::turns::last_turn_block;

const ROUTINE_STEERS: usize = 2;

#[derive(Clone, Copy)]
pub(super) enum ReportPolicy {
    Unrestricted,
    Normal,
    Mandatory,
}

impl ReportPolicy {
    pub(super) fn waits<'a>(self, messages: impl Iterator<Item = &'a AgentMessage>) -> bool {
        if matches!(self, Self::Unrestricted) {
            return false;
        }
        let mut routine_only = false;
        for message in messages {
            if !self_stop(message) {
                if !routine(message) {
                    return false;
                }
                routine_only = true;
            }
        }
        !routine_only || matches!(self, Self::Mandatory)
    }
}

impl SessionCore {
    pub(super) fn report_policy(&self, id: &str) -> ReportPolicy {
        let Some(state) = self
            .state
            .sessions
            .get(id)
            .filter(|s| s.value.app == AppId::MINICODE)
        else {
            return ReportPolicy::Unrestricted;
        };
        let blocks = &state.value.session.blocks;
        if state.value.status == SessionStatus::Running
            && let Some(at) = last_turn_block(blocks)
        {
            let count = blocks[at + 1..]
                .iter()
                .filter(|block| {
                    matches!(&***block,Block::User(user) if user.dispatched_at.is_some()
                    && !user.id.ends_with(":context") && !user.agent_messages.is_empty()
                    && user.agent_messages.iter().all(|m|routine(m)||self_stop(m)))
                })
                .take(ROUTINE_STEERS)
                .count();
            if count == ROUTINE_STEERS {
                return ReportPolicy::Mandatory;
            }
        }
        ReportPolicy::Normal
    }

    pub(super) async fn claim_packet(
        &self,
        id: &str,
        reports: Vec<PendingReport>,
        ledger: Arc<dyn crate::ports::AgentLedger>,
    ) -> Result<Vec<ClaimedReport>, SessionError> {
        let policy = self.report_policy(id);
        let id = id.to_owned();
        SessionStore::write(&self.store, move |tx| {
            let offered = reports.len();
            let mut ids: Vec<_> = reports.iter().map(|r| r.delivery_id.clone()).collect();
            let packet = ledger.claim(tx, &id, &ids, None)?;
            if packet.is_empty() || !policy.waits(packet.iter().flat_map(|r| &r.messages)) {
                return Ok(packet);
            }
            let taken: Vec<_> = packet.into_iter().map(|r| r.delivery_id).collect();
            ledger.unclaim(tx, &taken)?;
            ids.clear();
            ids.extend(
                reports
                    .into_iter()
                    .filter(|r| !r.passive || !r.messages.iter().all(self_stop))
                    .map(|r| r.delivery_id),
            );
            if ids.len() == offered || ids.is_empty() {
                return Ok(vec![]);
            }
            let retry = ledger.claim(tx, &id, &ids, None)?;
            if policy.waits(retry.iter().flat_map(|r| &r.messages)) {
                let taken: Vec<_> = retry.into_iter().map(|r| r.delivery_id).collect();
                ledger.unclaim(tx, &taken)?;
                return Ok(vec![]);
            }
            Ok(retry)
        })
        .await
    }

    pub(super) async fn defer_report_input(&mut self, id: &str, message: &QueuedMessage) -> bool {
        if !report_dispatch::has_report(&message.agent_messages)
            || !(self.tree_paused(id)
                || self.report_policy(id).waits(message.agent_messages.iter()))
        {
            return false;
        }
        if !self.state.sessions.get(id).is_some_and(|state| {
            report_dispatch::plain_report_row(&state.value.session, message)
                && report_dispatch::batched_report(&state.value.session, &message.agent_messages)
        }) {
            return false;
        }
        self.return_report_input(id, message).await
    }

    pub(super) async fn return_report_input(&mut self, id: &str, message: &QueuedMessage) -> bool {
        let (Some(agents), Some(state)) = (self.agents.clone(), self.state.sessions.get(id)) else {
            return true;
        };
        let mut next = state.clone();
        let entry = message.id.clone();
        let session = &mut next.value.session;
        report_dispatch::remove_report(session, &entry);
        session.blocks.retain(|block| block.id() != entry);
        let ids: Vec<_> = message
            .agent_messages
            .iter()
            .filter_map(|m| m.delivery_id.clone())
            .collect();
        let watcher = id.to_owned();
        let also: effects::AlsoWrite = Box::new(move |tx| {
            SessionStore::delete_steer_envelope(tx, &watcher, &entry)?;
            agents.returned(tx, &ids)?;
            Ok(Vec::new())
        });
        let mut changed = next.pending.clone();
        changed.fields = true;
        if let Err(error) = boxed(|| {
            effects::persist_with(
                &self.store,
                &mut next,
                &changed,
                self.clock.now_ms(),
                &self.agents,
                also,
            )
        })
        .await
        {
            self.save_failed(id, &error);
        } else {
            effects::publish(&self.events, &next);
            self.state.sessions.insert(id.to_owned(), next);
            self.reports_dirty = true;
        }
        true
    }
}
