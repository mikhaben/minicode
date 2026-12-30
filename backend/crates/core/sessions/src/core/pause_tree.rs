use super::*;
use crate::agents::grants::TurnGrant;
use minicode_platform::store::StoreError;
use minicode_protocol::sessions::{Actor, AgentMessageKind};
use rusqlite::Transaction;

type Save = Box<dyn FnOnce(&Transaction<'_>, &Value) -> Result<(), StoreError> + Send + Sync>;

pub(crate) struct Pause {
    grant: TurnGrant,
    save: Save,
    reply: oneshot::Sender<Result<Value, SessionError>>,
}

impl SessionCoreHandle {
    pub(crate) async fn pause_tree(
        &self,
        grant: TurnGrant,
        save: Save,
    ) -> Result<Value, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Agents(AgentsMsg::Pause(Pause {
                grant,
                save,
                reply,
            })))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
}

pub(super) type Releases = Vec<(String, Option<StopHold>)>;

pub(super) fn save_releases(tx: &Transaction<'_>, releases: &Releases) -> Result<(), SessionError> {
    for (id, hold) in releases {
        match hold {
            Some(hold) => hold.write(tx, id)?,
            None => stop_all::write_hold(tx, id, None)?,
        }
    }
    Ok(())
}

impl SessionCore {
    pub(super) fn tree_paused(&self, id: &str) -> bool {
        self.held_reports
            .get(id)
            .is_some_and(|hold| !hold.pauses.is_empty())
    }

    pub(super) fn check_tree_admission(
        &self,
        command: &ParsedCommand,
        ctx: &CommandContext,
        creator: Option<&str>,
    ) -> Result<(), SessionError> {
        let assignment = ctx
            .messages
            .iter()
            .any(|m| m.kind == AgentMessageKind::Task);
        if creator.is_some_and(|id| self.tree_paused(id))
            || (assignment || matches!(command, ParsedCommand::Draft(_)) && ctx.grant.is_some())
                && (command.session_id().is_some_and(|id| self.tree_paused(id))
                    || ctx
                        .grant
                        .as_ref()
                        .is_some_and(|g| self.tree_paused(&g.session_id)))
        {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "The user must resume the paused tree before assigning work",
            )
            .with_reason("tree_paused")
            .into());
        }
        Ok(())
    }

    pub(super) fn pause_releases(
        &self,
        command: &ParsedCommand,
        ctx: &CommandContext,
        outcome: &decide::AdmitOutcome,
    ) -> Releases {
        let root = &outcome.next.session.id;
        if !ctx.user_origin || self.stopping_all || self.held_reports.is_empty() {
            return vec![];
        }
        let turn = outcome
            .effects
            .iter()
            .any(|e| matches!(e, Effect::StartRun { .. }));
        let resume = turn
            || matches!(command, ParsedCommand::QueueResume(_))
            || outcome
                .effects
                .iter()
                .any(|e| matches!(e, Effect::Steer(_) | Effect::SafeInput { .. }));
        let stop = matches!(command, ParsedCommand::Cancel(_));
        if !resume && !stop {
            return vec![];
        }
        self.held_reports
            .iter()
            .filter_map(|(id, hold)| {
                let mut next = hold.clone();
                if stop && id == root {
                    next.paused = false;
                }
                if resume {
                    next.pauses.remove(root);
                }
                if turn && next.root == *root {
                    next.root.clear();
                    next.users = false;
                }
                if next == *hold {
                    return None;
                }
                let keep = !next.root.is_empty() || !next.pauses.is_empty();
                Some((id.clone(), keep.then_some(next)))
            })
            .collect()
    }

    pub(super) fn apply_pause_releases(
        &mut self,
        releases: Releases,
    ) -> (Vec<String>, Vec<String>) {
        let mut drain = Vec::new();
        let mut timers = Vec::new();
        for (id, hold) in releases {
            if self.tree_paused(&id) && hold.as_ref().is_none_or(|next| next.pauses.is_empty()) {
                timers.push(id.clone());
            }
            if let Some(hold) = hold {
                self.held_reports.insert(id, hold);
            } else if let Some(previous) = self.held_reports.remove(&id) {
                if previous.paused {
                    self.released_stops.push(id.clone());
                }
                if !previous.pauses.is_empty() {
                    drain.push(id.clone());
                }
            }
        }
        (drain, timers)
    }

    pub(super) async fn release_queue(&mut self, id: &str) {
        if self.load(id).await.is_err() {
            return;
        }
        if let Some(state) = self.state.sessions.get_mut(id)
            && state.run.as_ref().is_none_or(|run| run.cancelled)
            && state.value.session.queue_pause.is_none()
        {
            state.drain_after_pause = !state.value.session.queued_messages.is_empty()
                || self
                    .runtime
                    .get(id)
                    .is_some_and(|r| r.steers.offering_report());
        }
        boxed(|| self.drain(id)).await;
    }

    pub(super) async fn resume_released_queue(&mut self, id: &str) {
        if self.reports_held(id) || self.state.closing {
            return;
        }
        if self.report_answer_due(id) {
            return;
        }
        let Some(state) = self.state.sessions.get_mut(id) else {
            return;
        };
        if !state.drain_after_pause || state.run.is_some() {
            return;
        }
        if state.value.session.queued_messages.is_empty() {
            if self
                .runtime
                .get(id)
                .is_none_or(|r| !r.steers.offering_report())
            {
                state.drain_after_pause = false;
            }
            return;
        }
        boxed(|| self.drain(id)).await;
    }

    pub(super) async fn pause_tree(&mut self, request: Pause) -> Option<String> {
        let Pause { grant, save, reply } = request;
        let result = self.hold_tree(&grant, save).await;
        let _ = reply.send(result);
        Some(grant.session_id)
    }

    async fn hold_tree(&mut self, grant: &TurnGrant, save: Save) -> Result<Value, SessionError> {
        self.check_grant(grant).await?;
        if grant.app != AppId::MINICODE || grant.mode != AgentMode::Orchestrate {
            return Err(SessionError::NoAgentTurn);
        }
        let root = &grant.session_id;
        let below = self.attached_below(root).await?;
        let mut changes = Vec::new();
        let mut stopping = Vec::new();
        let mut settled = Vec::new();
        for id in below.iter().chain(std::iter::once(root)) {
            self.load(id).await?;
            self.flush(id).await?;
            let current = &self.state.sessions[id];
            let mut next = current.clone();
            let mut hold = self.held_reports.get(id).cloned().unwrap_or_default();
            hold.pauses.insert(root.clone());
            let mut interrupt = false;
            if id != root {
                if current.run.is_some() || current.background_work() > 0 {
                    stopping.push(id.clone());
                    interrupt = !current.run.as_ref().is_some_and(|run| run.cancelled);
                    if let Some(anchor) = decide::stamp_stopped_by(
                        &mut next.value.session,
                        current,
                        Actor::agent(root),
                    ) {
                        next.pending.ids.push(anchor);
                    }
                } else {
                    settled.push(id.clone());
                }
            }
            changes.push((next, hold, interrupt));
        }
        let (root, mut tree) = (root.clone(), below);
        tree.push(root.clone());
        let command = format!("pause:{}", uuid::Uuid::new_v4());
        let agents = self.agents.clone().ok_or(SessionError::NoAgentTurn)?;
        let (changes, result, remote) = SessionStore::write(&self.store, move |tx| {
            let mut committed = Vec::new();
            for (mut next, hold, interrupt) in changes {
                let id = next.value.session.id.clone();
                let forgotten = return_unsent(tx, &mut next, &*agents)?;
                if !next.pending.is_empty() {
                    next.value.revision += 1;
                    next.stored = Some(SessionStore::save(
                        tx,
                        &next.value,
                        Some(&next.saved),
                        &next.pending,
                        &SaveEvent::Changed,
                        Some(&*agents),
                    )?);
                    next.saved = next.value.clone();
                    next.pending = ChangedBlocks::default();
                }
                hold.write(tx, &id)?;
                if interrupt && let Some(run) = &next.run {
                    SessionStore::request_user_stop(tx, &id, &run.id)?;
                }
                committed.push((id, next, hold, interrupt, forgotten));
            }
            let remote = agents.stop_remote(tx, &tree, &command)?;
            stopping.extend(remote.iter().map(|(_, child)| child.clone()));
            let result = serde_json::json!({
                "sessionId": root,
                "settled": settled,
                "stopping": stopping,
                "held": true,
            });
            save(tx, &result)?;
            Ok((committed, result, remote))
        })
        .await?;
        self.announce_remote_stops(&remote);
        let mut interrupts = Vec::new();
        for (id, next, hold, interrupt, forgotten) in changes {
            self.held_reports.insert(id.clone(), hold);
            if let Some(runtime) = self.runtime.get_mut(&id) {
                runtime.steers.forget_unsent_reports(&forgotten);
            }
            if self.state.sessions[&id].value.revision != next.value.revision {
                effects::publish(&self.events, &next);
            }
            self.state.sessions.insert(id.clone(), next);
            if interrupt {
                interrupts.push(id);
            }
        }
        for id in interrupts {
            self.run_effects(&id, vec![Effect::Interrupt]).await?;
        }
        self.reports_dirty = true;
        Ok(result)
    }
}

fn return_unsent(
    tx: &Transaction<'_>,
    next: &mut SessionState,
    agents: &dyn crate::ports::AgentLedger,
) -> Result<HashSet<String>, SessionError> {
    let session = &mut next.value.session;
    let deliveries = SessionStore::queued_deliveries(tx, &session.id)?;
    let mut reports = Vec::new();
    let mut queue = Vec::new();
    for entry in &session.queued_messages {
        if report_dispatch::plain_report_row(session, entry)
            && report_dispatch::batched_report(session, &entry.agent_messages)
            && !deliveries.iter().any(|delivery| {
                delivery.queue_id == entry.id
                    && !matches!(
                        delivery.phase,
                        safe_input::Phase::Waiting | safe_input::Phase::Preparing
                    )
            })
        {
            queue.push(entry.id.clone());
            reports.extend(
                entry
                    .agent_messages
                    .iter()
                    .filter_map(|m| m.delivery_id.clone()),
            );
        }
    }
    for id in queue {
        report_dispatch::remove_report(session, &id);
        next.pending.fields = true;
    }
    let mut forgotten = HashSet::new();
    let envelopes = SessionStore::steer_envelopes(tx, &session.id)?;
    for block in &session.blocks {
        if let Block::User(user) = &**block
            && user.turn.is_none()
            && user.dispatched_at.is_none()
            && user.accepted_at.is_none()
            && envelopes.contains_key(&user.id)
            && report_dispatch::batched_report(session, &user.agent_messages)
            && user.attachments.is_empty()
            && user.note_card.is_none()
            && user.ci_context.is_none()
            && user.wake.is_none()
        {
            forgotten.insert(user.id.clone());
            SessionStore::delete_steer_envelope(tx, &session.id, &user.id)?;
            reports.extend(
                user.agent_messages
                    .iter()
                    .filter_map(|m| m.delivery_id.clone()),
            );
        }
    }
    if !forgotten.is_empty() {
        session
            .blocks
            .retain(|block| !forgotten.contains(block.id()));
        next.pending.fields = true;
    }
    if !reports.is_empty() {
        agents.returned(tx, &reports)?;
    }
    Ok(forgotten)
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::sessions::{QueuePause, QueueStatus};

    #[test]
    fn returning_the_last_report_preserves_an_independent_queue_pause() {
        for reason in [QueuePause::Edit, QueuePause::Refused] {
            let mut session = fixtures::value("parent", vec![]).session;
            session.queue_status = Some(QueueStatus::Paused);
            session.queue_pause = Some(reason);
            session.queued_messages.push(QueuedMessage {
                id: "report".into(),
                ..Default::default()
            });
            report_dispatch::remove_report(&mut session, "report");
            assert!(session.queued_messages.is_empty());
            assert_eq!(session.queue_status, Some(QueueStatus::Paused));
            assert_eq!(session.queue_pause, Some(reason));
        }
    }
}
