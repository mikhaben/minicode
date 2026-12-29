use super::report_batches::cut_packet;
use super::*;
use crate::agents::interactions::pending_interaction;
use crate::agents::reports::{delivery_text, exceeds_packet, refresh_attempts};
use crate::ports::{ClaimedReport, PendingReport};
use minicode_harness::api::TurnInput;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Coordination, DeliveryPolicy, HostSession, QueueStatus,
    UserBlock,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_transcript::agent_app::is_partial_batch_text;
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::handoff::split_handoff;
use minicode_transcript::message_queue::dequeue_queued_message;
use minicode_transcript::turns::{last_turn_block, recorded_turn_block};

pub(super) const REPORT_WAKE_PREFIX: &str = "report-wake:";

pub(super) enum PrimarySubmit {
    Ready,
    Reprepare,
    Aborted,
}

pub(super) fn filter_deliverable_messages(
    conn: &rusqlite::Connection,
    ledger: Option<&dyn crate::ports::AgentLedger>,
    recipient: &str,
    messages: Vec<AgentMessage>,
) -> Result<Vec<AgentMessage>, SessionError> {
    let mut kept = deliverable_messages(conn, ledger, recipient, messages)?;
    refresh_attempts(conn, &mut kept)?;
    Ok(kept)
}

pub(super) fn deliverable_messages(
    conn: &rusqlite::Connection,
    ledger: Option<&dyn crate::ports::AgentLedger>,
    recipient: &str,
    messages: Vec<AgentMessage>,
) -> Result<Vec<AgentMessage>, SessionError> {
    let mut kept = Vec::with_capacity(messages.len());
    for entry in messages {
        if let Some(ledger) = ledger
            && !ledger.report_still_deliverable(conn, recipient, &entry)?
        {
            continue;
        }
        kept.push(entry);
    }
    Ok(kept)
}

pub(super) fn context_report_ids(reports: Vec<PendingReport>, quota_resume: bool) -> Vec<String> {
    let mut selected = Vec::new();
    let mut selected_ids = HashSet::new();
    for report in reports {
        if (report.passive
            || report.delivery_id.starts_with("uncertain:")
            || (quota_resume && !report.assignment))
            && report
                .prior_findings
                .iter()
                .all(|finding| selected_ids.contains(finding.as_str()))
        {
            selected_ids.insert(report.delivery_id.clone());
            selected.push(report.delivery_id);
        }
    }
    selected
}

pub(super) fn has_report(messages: &[AgentMessage]) -> bool {
    messages.iter().any(|message| message.delivery_id.is_some())
}

fn interaction_holds_report(session: &Session) -> bool {
    matches!(
        session.queue_status,
        Some(QueueStatus::Paused | QueueStatus::Resuming)
    ) || pending_interaction(session).is_some()
}

fn child_report(value: &HostSession, message: &AgentMessage) -> bool {
    value.app == AppId::MINICODE
        && message.delivery_id.is_some()
        && message.attempt_id.is_some()
        && matches!(
            message.kind,
            AgentMessageKind::Message | AgentMessageKind::Outcome
        )
        && value.session.parent_session_id.as_deref() != Some(&message.from)
}

fn finding_attempts<'a>(
    messages: impl Iterator<Item = &'a AgentMessage>,
) -> HashSet<(String, String)> {
    messages
        .filter(|message| {
            message.delivery_id.is_some()
                && (message.kind == AgentMessageKind::Message
                    || message.coordination == Some(Coordination::Finding))
        })
        .filter_map(|message| Some((message.from.clone(), message.attempt_id.clone()?)))
        .collect()
}

fn outcome_follows(report: &ClaimedReport, findings: &HashSet<(String, String)>) -> bool {
    report.messages.iter().any(|message| {
        message.kind == AgentMessageKind::Outcome
            && findings.iter().any(|(from, attempt)| {
                message.from == *from && message.attempt_id.as_ref() == Some(attempt)
            })
    })
}

fn carries_only_messages(entry: &QueuedMessage) -> bool {
    entry.attachments.is_empty()
        && entry.note_card.is_none()
        && entry.ci_context.is_none()
        && entry.wake.is_none()
}

fn reports_to(session: &Session, message: &AgentMessage) -> bool {
    message.delivery_id.is_some()
        && !message.queue_after_turn
        && message.coordination != Some(Coordination::Followup)
        && session.parent_session_id.as_deref() != Some(&message.from)
        && match message.kind {
            AgentMessageKind::Outcome | AgentMessageKind::Attention | AgentMessageKind::Notice => {
                true
            }
            AgentMessageKind::Message => {
                message.attempt_id.is_some() && message.automation.is_none()
            }
            AgentMessageKind::Task | AgentMessageKind::Unknown => false,
        }
}

pub(super) fn only_reports_queued(session: &Session) -> bool {
    !session.queued_messages.is_empty()
        && session.queued_messages.iter().all(|entry| {
            carries_only_messages(entry)
                && !entry.agent_messages.is_empty()
                && entry
                    .agent_messages
                    .iter()
                    .all(|message| reports_to(session, message))
        })
}

fn queued_report_eligible(value: &HostSession, entry: &QueuedMessage) -> bool {
    value.app == AppId::MINICODE
        && entry.follow_up != Some(FollowUpBehavior::Steer)
        && plain_report_row(&value.session, entry)
}

pub(super) fn plain_report_row(session: &Session, entry: &QueuedMessage) -> bool {
    !session.uncertain_queue_ids.contains(&entry.id)
        && session.editing_queued_message_id.as_deref() != Some(&entry.id)
        && carries_only_messages(entry)
        && !entry.agent_messages.is_empty()
}

pub(super) fn batched_report(session: &Session, messages: &[AgentMessage]) -> bool {
    !messages.is_empty()
        && messages
            .iter()
            .all(|message| reports_to(session, message) && message.automation.is_none())
}

pub(super) fn remove_report(session: &mut Session, id: &str) {
    let was_paused = session.queue_status == Some(QueueStatus::Paused);
    dequeue_queued_message(session, id);
    if was_paused {
        session.queue_status = Some(QueueStatus::Paused);
    }
    queue::tidy(session);
}

pub(super) fn pure_queued_report(value: &HostSession, entry: &QueuedMessage) -> bool {
    queued_report_eligible(value, entry) && batched_report(&value.session, &entry.agent_messages)
}

pub(super) fn legacy_same_attempt<'a>(
    value: &HostSession,
    entry: &'a QueuedMessage,
) -> Option<(&'a str, &'a str)> {
    if !queued_report_eligible(value, entry) {
        return None;
    }
    let first = entry.agent_messages.first()?;
    let attempt = first.attempt_id.as_deref()?;
    entry
        .agent_messages
        .iter()
        .all(|message| {
            child_report(value, message)
                && message.from == first.from
                && message.attempt_id.as_deref() == Some(attempt)
        })
        .then_some((first.from.as_str(), attempt))
}

pub(super) fn remove_projected(messages: &mut Vec<AgentMessage>, transferred: &[String]) {
    let transferred: HashSet<&str> = transferred.iter().map(String::as_str).collect();
    messages.retain(|message| {
        message
            .delivery_id
            .as_deref()
            .is_none_or(|id| !transferred.contains(id))
    });
}

pub(crate) fn passive_reports(messages: &[AgentMessage]) -> bool {
    !messages.is_empty()
        && messages.iter().all(|message| {
            message.delivery_id.is_some() && message.policy == Some(DeliveryPolicy::Passive)
        })
}

pub(super) fn waits_for_independent_turn(head: &QueuedMessage) -> bool {
    passive_reports(&head.agent_messages) && !head.id.starts_with(REPORT_WAKE_PREFIX)
}

impl SessionCore {
    pub(super) async fn report_offer_pending(&self, watcher: &str) -> bool {
        if self
            .runtime
            .get(watcher)
            .is_some_and(|runtime| runtime.steers.offering_report())
        {
            return true;
        }
        let Some(state) = self.state.sessions.get(watcher) else {
            return false;
        };
        let queue = &state.value.session.queued_messages;
        if !queue.iter().any(|entry| has_report(&entry.agent_messages)) {
            return false;
        }
        self.deliveries(watcher).await.is_ok_and(|deliveries| {
            deliveries.iter().any(|delivery| {
                queue.iter().any(|entry| {
                    entry.id == delivery.queue_id
                        && has_report(&entry.agent_messages)
                        && delivery.phase != super::safe_input::Phase::Uncertain
                })
            })
        })
    }

    pub(super) fn report_can_steer(&self, watcher: &str, messages: &[AgentMessage]) -> bool {
        self.state.sessions.get(watcher).is_some_and(|state| {
            let session = &state.value.session;
            state.value.status == SessionStatus::Running
                && !interaction_holds_report(session)
                && (!messages
                    .iter()
                    .any(|message| child_report(&state.value, message))
                    || (!queue::passive_waits(&self.state, &state.value)
                        && session.queued_messages.is_empty()
                        && !self.report_refused(watcher)))
        })
    }

    fn report_refused(&self, id: &str) -> bool {
        self.runtime
            .get(id)
            .is_some_and(|runtime| runtime.steers.refused_report())
    }

    pub(super) async fn steer_queued_reports(&mut self, id: &str) {
        let Some(state) = self.state.sessions.get(id) else {
            return;
        };
        let session = &state.value.session;
        if state.value.status != SessionStatus::Running
            || session.usage_limit.is_some()
            || interaction_holds_report(session)
            || queue::passive_waits(&self.state, &state.value)
            || !only_reports_queued(session)
            || !self
                .state
                .harnesses
                .get(&session.harness)
                .is_some_and(|harness| harness.capabilities.steer)
        {
            return;
        }
        let owner = state.value.app;
        let waiting: Vec<String> = session
            .queued_messages
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        for queue_id in waiting {
            if self.report_refused(id) {
                return;
            }
            let Some(entry) = self.state.sessions.get(id).and_then(|state| {
                let queue = &state.value.session.queued_messages;
                queue.iter().find(|entry| entry.id == queue_id).cloned()
            }) else {
                continue;
            };
            if let Err(error) = self.steer_queued_report(id, owner, entry).await {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.report_steer",
                    subsystem = "sessions",
                    outcome = "queued",
                    session_id = id,
                    "a report the running turn didn't take as a steer waits in the queue"
                );
                return;
            }
        }
    }

    async fn steer_queued_report(
        &mut self,
        id: &str,
        owner: AppId,
        entry: QueuedMessage,
    ) -> Result<(), SessionError> {
        let steer = queue::DrainAction::Steer(entry);
        let Some(steer) = self.refresh_drain(id, steer).await? else {
            return Ok(());
        };
        let Some(command) = queue::drain_command(id, owner, steer) else {
            return Ok(());
        };
        let (command, ctx) = command?;
        super::boxed(|| self.command(command, ctx)).await.map(drop)
    }

    pub(super) fn report_handoff_held(&self, id: &str) -> bool {
        self.reports_held(id)
            || self
                .running(id)
                .is_some_and(|run| run.cancelled && !run.forced)
            || self
                .state
                .sessions
                .get(id)
                .is_some_and(|state| interaction_holds_report(&state.value.session))
            || self
                .runtime
                .get(id)
                .and_then(|runtime| runtime.process.as_ref())
                .is_some_and(|process| process.responses_pending != 0)
    }

    pub(super) async fn retry_report_handoffs(&mut self, id: &str) {
        if !self.report_handoff_held(id) {
            self.pump_steers(id).await;
            self.pump_safe_input(id).await;
            self.reports_dirty = true;
        }
    }

    pub(super) fn ready_report_group(&self, watcher: &str, reports: &[PendingReport]) -> bool {
        let Some(state) = self.state.sessions.get(watcher) else {
            return false;
        };
        if self
            .report_policy(watcher)
            .waits(reports.iter().flat_map(|report| &report.messages))
        {
            return false;
        }
        let running = state.value.status == SessionStatus::Running;
        let held = self.reports_held(watcher);
        let queue = running && !held && reports.iter().any(|r| r.queue_after_turn);
        reports.iter().any(|r| !r.passive)
            || (running && !held && (queue || !queue::passive_waits(&self.state, &state.value)))
    }

    pub(super) fn pending_projection_watchers(&self, mut watchers: Vec<String>) -> Vec<String> {
        for id in &self.pending_recipients {
            if !watchers.contains(id) {
                watchers.push(id.clone());
            }
        }
        watchers
    }

    pub(super) async fn refresh_pending_addressed(
        &mut self,
        recipient: &str,
    ) -> Result<(), SessionError> {
        let Some(ledger) = self.agents.clone() else {
            return Ok(());
        };
        let id = recipient.to_owned();
        let pending = SessionStore::read(&self.store, move |conn| {
            Ok(ledger.pending_addressed(conn, &id)?)
        })
        .await?;
        if pending.is_empty() && !self.pending_recipients.contains(recipient) {
            return Ok(());
        }
        if let Err(error) = self.load(recipient).await {
            if matches!(error, SessionError::SessionNotFound(_)) {
                self.pending_recipients.remove(recipient);
            }
            return Err(error);
        }
        let state = self
            .state
            .sessions
            .get_mut(recipient)
            .ok_or_else(|| SessionError::SessionNotFound(recipient.to_owned()))?;
        let empty = pending.is_empty();
        if state.saved.session.pending_agent_messages != pending {
            state.value.session.pending_agent_messages = pending;
            state.pending.fields = true;
            let next = state.clone();
            Box::pin(self.apply(recipient, crate::decide::save_now(next))).await?;
        }
        if empty {
            self.pending_recipients.remove(recipient);
        } else {
            self.pending_recipients.insert(recipient.to_owned());
        }
        Ok(())
    }

    pub(super) async fn return_paused_decline(&mut self, id: &str, queue_id: &str) -> bool {
        if !self.tree_paused(id) || self.load(id).await.is_err() {
            return false;
        }
        let Some(entry) = self.state.sessions[id]
            .value
            .session
            .queued_messages
            .iter()
            .find(|row| row.id == queue_id)
            .cloned()
        else {
            return false;
        };
        self.defer_report_input(id, &entry).await
    }

    pub(super) async fn refresh_drain(
        &mut self,
        recipient: &str,
        action: queue::DrainAction,
    ) -> Result<Option<queue::DrainAction>, SessionError> {
        use queue::DrainAction::{Nothing, Send, Steer};
        if self.tree_paused(recipient)
            && matches!(&action, Send(entry) | Steer(entry) if !entry.agent_messages.is_empty())
        {
            return Ok(Some(Nothing));
        }
        Ok(match action {
            Send(message) => self
                .refresh_queue_report(recipient, message)
                .await?
                .map(Send),
            Steer(message) => self
                .refresh_queue_report(recipient, message)
                .await?
                .map(Steer),
            Nothing => Some(Nothing),
        })
    }
    pub(super) async fn refresh_queue_report(
        &mut self,
        recipient: &str,
        mut message: QueuedMessage,
    ) -> Result<Option<QueuedMessage>, SessionError> {
        if message
            .agent_messages
            .iter()
            .all(|m| m.delivery_id.is_none())
        {
            return Ok(Some(message));
        }
        let current = message.agent_messages.clone();
        let ledger = self.agents.clone();
        let watcher = recipient.to_owned();
        let updated = SessionStore::read(&self.store, move |conn| {
            filter_deliverable_messages(conn, ledger.as_deref(), &watcher, current)
        })
        .await?;
        if updated.is_empty() {
            self.remove_expired_report(recipient, message.id).await?;
            return Ok(None);
        }
        let expected_actor = crate::provenance::primary_message(&updated)
            .map(|entry| Box::new(crate::provenance::sender(entry)));
        let unchanged = updated == message.agent_messages
            && message.actor == expected_actor
            && message.text.chars().count() as u64 <= crate::command::PROMPT_CHARS;
        let text = if unchanged {
            message.text.clone()
        } else {
            delivery_text(&updated)
        };
        let steered = message.follow_up == Some(FollowUpBehavior::Steer);
        let chosen = if steered { message.text.as_str() } else { "" };
        let cut = cut_packet(&message.id, chosen, &updated);
        let text = self.batch_text(recipient, &updated, &text, 0, cut).await;
        if unchanged && message.text == text {
            return Ok(Some(message));
        }
        message.text = text;
        message.agent_messages = updated;
        message.actor = expected_actor;
        let mut next = self
            .state
            .sessions
            .get(recipient)
            .ok_or(SessionError::SessionNotFound(recipient.to_owned()))?
            .clone();
        let queued = next
            .value
            .session
            .queued_messages
            .iter_mut()
            .find(|q| q.id == message.id)
            .ok_or_else(|| queue::not_queued(&message.id))?;
        queued.clone_from(&message);
        next.pending.fields = true;
        Box::pin(self.apply(recipient, crate::decide::save_now(next))).await?;
        Ok(Some(message))
    }

    async fn remove_expired_report(
        &mut self,
        recipient: &str,
        queue_id: String,
    ) -> Result<(), SessionError> {
        let mut next = self
            .state
            .sessions
            .get(recipient)
            .ok_or_else(|| SessionError::SessionNotFound(recipient.to_owned()))?
            .clone();
        let session = &mut next.value.session;
        remove_report(session, &queue_id);
        let mut changed = next.pending.clone();
        changed.fields = true;
        let id = recipient.to_owned();
        let also: effects::AlsoWrite = Box::new(move |tx| {
            let mut deliveries = SessionStore::queued_deliveries(tx, &id)?;
            deliveries.retain(|delivery| delivery.queue_id != queue_id);
            SessionStore::set_queued_deliveries(tx, &id, &deliveries)?;
            Ok(Vec::new())
        });
        Box::pin(effects::persist_with(
            &self.store,
            &mut next,
            &changed,
            self.clock.now_ms(),
            &self.agents,
            also,
        ))
        .await?;
        effects::publish(&self.events, &next);
        self.state.sessions.insert(recipient.to_owned(), next);
        Ok(())
    }

    pub(super) async fn context_into(
        &mut self,
        session_id: &str,
        run_id: &str,
        input: &mut TurnInput,
    ) {
        let Some(mut context) = self
            .runtime
            .get_mut(session_id)
            .and_then(|r| r.context.take_if(|c| c.run_id == run_id))
        else {
            return;
        };
        if self.tree_paused(session_id) {
            self.context_waits(
                session_id,
                context.reports.into_iter().map(|r| r.delivery_id).collect(),
            )
            .await;
            return;
        }
        let native = self.state.sessions.get(session_id).is_some_and(|s| {
            super::intents::raw_command(&self.state, &s.value.session, &input.text)
        });
        let (current_findings, queued_findings) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| {
                let session = &state.value.session;
                let current = last_turn_block(&session.blocks)
                    .and_then(|index| match &*session.blocks[index] {
                        Block::User(user) => Some(user.agent_messages.as_slice()),
                        _ => None,
                    })
                    .unwrap_or_default();
                (
                    finding_attempts(current.iter()),
                    finding_attempts(
                        session
                            .queued_messages
                            .iter()
                            .flat_map(|entry| &entry.agent_messages),
                    ),
                )
            })
            .unwrap_or_default();
        let ids: Vec<_> = context
            .reports
            .iter()
            .map(|r| r.delivery_id.clone())
            .collect();
        let reports = context.reports;
        let ledger = self.agents.clone();
        let watcher = session_id.to_owned();
        let used = input.text.chars().count() + 2;
        let room = (crate::command::PROMPT_CHARS as usize).saturating_sub(used);
        let budgeted = self
            .state
            .sessions
            .get(session_id)
            .is_some_and(|s| s.value.app == AppId::MINICODE);
        let selected = SessionStore::read(&self.store, move |conn| {
            let mut kept: Vec<ClaimedReport> = Vec::new();
            let mut size = minicode_transcript::agent_app::AgentTextSize::default();
            if !native {
                for mut report in reports {
                    if outcome_follows(&report, &queued_findings) {
                        continue;
                    }
                    report.messages = filter_deliverable_messages(
                        conn,
                        ledger.as_deref(),
                        &watcher,
                        report.messages,
                    )?;
                    if report.messages.is_empty() {
                        continue;
                    }
                    for message in &report.messages {
                        size.push(message);
                    }
                    let fits = match size.single_chars() {
                        Some(chars) => chars <= room,
                        None => !exceeds_packet(&size, used),
                    };
                    if !fits
                        && (!kept.is_empty()
                            || delivery_text(&report.messages).chars().count() > room)
                    {
                        if !budgeted {
                            break;
                        }
                        let mut compact = minicode_transcript::agent_app::AgentTextSize::default();
                        for entry in kept.iter().chain(std::iter::once(&report)) {
                            crate::agents::reports::compact_capacity(&mut compact, &entry.messages);
                        }
                        if exceeds_packet(&compact, used) {
                            break;
                        }
                    }
                    kept.push(report);
                }
            }
            Ok(kept)
        })
        .await;
        let kept = match selected {
            Ok(kept) => kept,
            Err(error) => {
                self.save_failed(session_id, &error);
                self.context_waits(session_id, ids).await;
                return;
            }
        };
        if kept.len() < ids.len() {
            let taken: HashSet<_> = kept.iter().map(|r| r.delivery_id.as_str()).collect();
            let waiting = ids
                .into_iter()
                .filter(|id| !taken.contains(id.as_str()))
                .collect();
            self.context_waits(session_id, waiting).await;
        }
        if kept.is_empty() {
            return;
        }
        let messages: Vec<AgentMessage> = kept
            .iter()
            .flat_map(|r| r.messages.iter().cloned())
            .collect();
        let text = self
            .batch_text(
                session_id,
                &messages,
                &delivery_text(&messages),
                used,
                false,
            )
            .await;
        if text.chars().count() > room {
            let waiting = kept.into_iter().map(|r| r.delivery_id).collect();
            self.context_waits(session_id, waiting).await;
            return;
        }
        context.text.clone_from(&text);
        input.text = if kept
            .iter()
            .any(|report| outcome_follows(report, &current_findings))
        {
            format!("{}\n\n{text}", input.text)
        } else {
            match split_handoff(&input.text) {
                Some((handoff, rest)) => format!("{handoff}{text}\n\n{rest}"),
                None => format!("{text}\n\n{}", input.text),
            }
        };
        context.reports = kept;
        self.runtime
            .entry(session_id.to_owned())
            .or_default()
            .context = Some(context);
    }

    pub(super) fn has_unaccepted_report_turn(&self, session_id: &str, run_id: &str) -> bool {
        self.state.sessions.get(session_id).is_some_and(|state| {
            recorded_turn_block(&state.value.session.blocks, run_id).is_some_and(|index| {
                matches!(&*state.value.session.blocks[index], Block::User(user)
                    if user.turn.as_ref().is_none_or(|t| t.accepted_at.is_none())
                        && has_report(&user.agent_messages))
            })
        })
    }

    pub(super) async fn revalidate_primary_submit(
        &mut self,
        session_id: &str,
        run_id: &str,
        input: &mut TurnInput,
    ) -> PrimarySubmit {
        let Some((current, shown, index)) = self.state.sessions.get(session_id).and_then(|state| {
            let index = recorded_turn_block(&state.value.session.blocks, run_id)?;
            let Block::User(user) = &*state.value.session.blocks[index] else {
                return None;
            };
            if user.turn.as_ref().is_some_and(|t| t.accepted_at.is_some())
                || !has_report(&user.agent_messages)
            {
                return None;
            }
            Some((user.agent_messages.clone(), user.text.clone(), index))
        }) else {
            return PrimarySubmit::Ready;
        };
        let ledger = self.agents.clone();
        let watcher = session_id.to_owned();
        let offered = current.clone();
        let updated = match SessionStore::read(&self.store, move |conn| {
            filter_deliverable_messages(conn, ledger.as_deref(), &watcher, offered)
        })
        .await
        {
            Ok(updated) => updated,
            Err(error) => {
                self.save_failed(session_id, &error);
                return PrimarySubmit::Aborted;
            }
        };
        let cut = is_partial_batch_text(&shown);
        let used = input
            .text
            .chars()
            .count()
            .saturating_sub(shown.chars().count());
        let text = if updated == current {
            shown
        } else {
            delivery_text(&updated)
        };
        let new_text = self
            .batch_text(session_id, &updated, &text, used, cut)
            .await;
        let Some(state) = self.state.sessions.get(session_id) else {
            return PrimarySubmit::Aborted;
        };
        if !self.running(session_id).is_some_and(|run| run.id == run_id)
            || recorded_turn_block(&state.value.session.blocks, run_id) != Some(index)
        {
            return PrimarySubmit::Aborted;
        }
        let Block::User(user) = &*state.value.session.blocks[index] else {
            return PrimarySubmit::Aborted;
        };
        if self.tree_paused(session_id) && batched_report(&state.value.session, &current) {
            let waiting = updated.into_iter().filter_map(|m| m.delivery_id).collect();
            boxed(|| self.abort_primary_submit(session_id, run_id, index, waiting)).await;
            return PrimarySubmit::Aborted;
        }
        if updated == user.agent_messages && new_text == user.text {
            return PrimarySubmit::Ready;
        }
        let expected_actor =
            crate::provenance::primary_message(&updated).map(crate::provenance::sender);
        let report_only = user.attachments.is_empty()
            && user.note_card.is_none()
            && user.ci_context.is_none()
            && user.wake.is_none();
        if report_only
            && (updated.is_empty() || self.wake_withdrawn(session_id, &current, &updated))
        {
            let waiting = updated.into_iter().filter_map(|m| m.delivery_id).collect();
            boxed(|| self.abort_primary_submit(session_id, run_id, index, waiting)).await;
            return PrimarySubmit::Aborted;
        }
        let mut rebuilt = new_text.clone();
        if user.compaction.is_none()
            && let Some(ask) = &state.value.session.inbox_ask
        {
            rebuilt = minicode_transcript::inbox_ask::inbox_ask_prompt(ask, &rebuilt);
        }
        if user.handoff.is_some()
            && let Some((handed, _)) = split_handoff(&input.text)
        {
            rebuilt = format!("{handed}{rebuilt}");
        }
        input.text = rebuilt;
        let mut next = Box::new(state.clone());
        let fallback_actor = expected_actor
            .clone()
            .or_else(|| user.actor.as_deref().cloned());
        let block_id = {
            let Block::User(updated_user) = Arc::make_mut(&mut next.value.session.blocks[index])
            else {
                return PrimarySubmit::Aborted;
            };
            let block_id = updated_user.id.clone();
            updated_user.text = new_text.clone();
            updated_user.agent_messages = updated.clone();
            updated_user.actor = expected_actor.clone().map(Box::new);
            block_id
        };
        let provenance = fallback_actor.map(|actor| {
            Box::new(crate::provenance::turn_provenance(
                &next.value.session,
                index,
                actor,
                crate::provenance::Continues::No,
            ))
        });
        if let Block::User(updated_user) = Arc::make_mut(&mut next.value.session.blocks[index])
            && let Some(turn) = updated_user.turn.as_mut()
        {
            turn.provenance = provenance;
        }
        if let Some(requeue) = next.run.as_mut().and_then(|run| run.requeue.as_mut())
            && has_report(&requeue.agent_messages)
        {
            requeue.text = new_text.clone();
            requeue.agent_messages = updated.clone();
            requeue.actor = expected_actor.clone().map(Box::new);
        }
        let mut changed = next.pending.clone();
        changed.merge(ChangedBlocks {
            ids: vec![block_id],
            fields: false,
        });
        let id = session_id.to_owned();
        let db_requeue = next.run.as_ref().and_then(|run| run.requeue.clone());
        let requeue_text = new_text;
        let requeue_messages = updated;
        let requeue_actor = expected_actor.map(Box::new);
        let also: effects::AlsoWrite = Box::new(move |tx| {
            let current = db_requeue.or(SessionStore::turn_requeue(tx, &id)?);
            if let Some(mut entry) = current
                && has_report(&entry.agent_messages)
            {
                entry.text = requeue_text;
                entry.agent_messages = requeue_messages;
                entry.actor = requeue_actor;
                SessionStore::set_turn_requeue(tx, &id, Some(&entry))?;
            }
            Ok(Vec::new())
        });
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
            self.save_failed(session_id, &error);
            return PrimarySubmit::Aborted;
        }
        effects::publish(&self.events, &next);
        let reprepare = self.preparer.is_some();
        if reprepare {
            self.preparations
                .started(session_id, run_id, &next.value.session);
        }
        self.state.sessions.insert(session_id.to_owned(), *next);
        if reprepare {
            PrimarySubmit::Reprepare
        } else {
            PrimarySubmit::Ready
        }
    }

    async fn abort_primary_submit(
        &mut self,
        session_id: &str,
        run_id: &str,
        index: usize,
        waiting: Vec<String>,
    ) {
        self.context_lost(session_id).await;
        self.preparations.release(session_id);
        self.end_stale_grant(session_id);
        self.end_wake(session_id);
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.lease = None;
            runtime.prepared = None;
            runtime.kickoff = None;
            runtime.submit_stop = None;
            if runtime.relaunched.as_deref() == Some(run_id) {
                runtime.relaunched = None;
            }
        }
        self.requeue_undelivered(session_id);
        let Some(mut next) = self.state.sessions.get(session_id).cloned().map(Box::new) else {
            return;
        };
        if recorded_turn_block(&next.value.session.blocks, run_id) != Some(index) {
            return;
        }
        next.value.session.blocks.remove(index);
        next.value.run_id =
            next.value
                .session
                .blocks
                .iter()
                .rev()
                .find_map(|block| match &**block {
                    Block::User(UserBlock {
                        turn: Some(turn), ..
                    }) => Some(turn.run_id.clone()),
                    _ => None,
                });
        next.value.status = SessionStatus::Idle;
        next.value.session.busy = false;
        next.run = None;
        let mut changed = next.pending.clone();
        changed.fields = true;
        let (id, agents) = (session_id.to_owned(), self.agents.clone());
        let also: effects::AlsoWrite = Box::new(move |tx| {
            SessionStore::set_turn_requeue(tx, &id, None)?;
            if let Some(agents) = agents.filter(|_| !waiting.is_empty()) {
                agents.returned(tx, &waiting)?;
            }
            Ok(Vec::new())
        });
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
            self.save_failed(session_id, &error);
            return;
        }
        effects::publish(&self.events, &next);
        self.state.sessions.insert(session_id.to_owned(), *next);
        self.reports_dirty = true;
        self.safe_inputs_settled(session_id).await;
        self.arm_park(session_id, HARNESS_IDLE_PARK);
        boxed(|| self.drain(session_id)).await;
    }
}
