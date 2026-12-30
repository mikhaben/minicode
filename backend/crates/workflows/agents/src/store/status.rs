use super::*;
use minicode_protocol::sessions::{QueuePause, QueueStatus};
use minicode_sessions::agents::interactions::{InteractionKind, pending_interaction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkStatus {
    pub state: &'static str,
    pub reason: &'static str,
    pub next_action: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildrenStatus {
    None,
    Running,
    Unsettled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnWakeKind {
    None,
    Assignment,
    Report,
}

impl AgentStore<'_> {
    pub(crate) fn subtree_settled(&self, id: &str) -> Result<bool, rusqlite::Error> {
        Ok(self.descendants_status(id, false)? == ChildrenStatus::None
            && !self.has_waking_queued_report(id)?
            && !self.has_own_pending_routable_batch(id)?)
    }

    #[cfg(test)]
    pub(crate) fn work_state(
        &self,
        value: &HostSession,
        needs_input: bool,
    ) -> Result<&'static str, rusqlite::Error> {
        Ok(self
            .work_status(value, needs_input, &value.session.id)?
            .state)
    }

    pub(crate) fn work_status(
        &self,
        value: &HostSession,
        needs_input: bool,
        viewer: &str,
    ) -> Result<WorkStatus, rusqlite::Error> {
        let session = &value.session;
        let id = session.id.as_str();
        let is_self = viewer == id;

        if needs_input {
            let reason = match pending_interaction(session).map(|item| item.kind) {
                Some(InteractionKind::Approval) => "pending_approval",
                Some(InteractionKind::Question) => "pending_question",
                None => "pending_interaction",
            };
            return Ok(WorkStatus {
                state: "waiting_for_input",
                reason,
                next_action: "Wait for the user to resolve the pending approval or question; \
                              agents cannot answer it."
                    .to_owned(),
            });
        }

        if value.status == SessionStatus::Running {
            return Ok(WorkStatus {
                state: "working",
                reason: "running_turn",
                next_action: if is_self {
                    "Continue the active turn.".to_owned()
                } else {
                    "Wait for the active turn to settle; do not poll.".to_owned()
                },
            });
        }

        if session.background_agents > 0 && !session.background_tasks.is_empty() {
            return Ok(WorkStatus {
                state: "working",
                reason: "running_native_agents",
                next_action: "Wait for background subagents or workflows to finish; outcomes \
                              arrive automatically."
                    .to_owned(),
            });
        }

        if session
            .sending
            .iter()
            .any(|message| message.refused.is_none())
        {
            return Ok(WorkStatus {
                state: "working",
                reason: "user_message_sending",
                next_action: "Wait for the user's pending message to commit.".to_owned(),
            });
        }

        if value.archived {
            return Ok(WorkStatus {
                state: "idle",
                reason: "archived",
                next_action: "Session is archived; unarchive it before sending follow-up work."
                    .to_owned(),
            });
        }

        if !session.uncertain_queue_ids.is_empty() {
            return Ok(WorkStatus {
                state: "paused",
                reason: "uncertain_delivery",
                next_action: "Wait for the user to inspect or discard the uncertain queued \
                              message and resume; do not retry blindly."
                    .to_owned(),
            });
        }

        if session.queue_status == Some(QueueStatus::Paused) {
            let (reason, next_action) = match session.queue_pause {
                Some(QueuePause::Refused) => (
                    "queue_refused",
                    "Wait for the user to resume the queue paused after a refused message; \
                     do not retry blindly.",
                ),
                Some(QueuePause::Edit) => (
                    "queue_editing",
                    "Wait for the user to finish editing the queued message.",
                ),
                Some(QueuePause::Stopped) => (
                    "user_stopped",
                    "Wait for the user to resume or send a new message.",
                ),
                _ => (
                    "queue_paused",
                    "Wait for the user to resume the paused queue.",
                ),
            };
            return Ok(WorkStatus {
                state: "paused",
                reason,
                next_action: next_action.to_owned(),
            });
        }

        let latest_turn = session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) => user.turn.as_ref(),
                _ => None,
            });
        let stopped_by_user = latest_turn.is_some_and(|turn| {
            turn.state == TurnState::Stopped
                && turn
                    .stopped_by
                    .as_ref()
                    .is_some_and(|actor| actor.kind == ActorKind::User)
        });
        let has_draft = session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.draft));

        if stopped_by_user && self.has_pending_linked_wake(id)? {
            return Ok(WorkStatus {
                state: "paused",
                reason: "user_stopped",
                next_action: "Pending delivery is held after the user stopped this session; \
                              wait for the user to resume or send a new message."
                    .to_owned(),
            });
        }

        if has_draft && self.has_pending_linked_wake(id)? {
            return Ok(WorkStatus {
                state: "paused",
                reason: "draft_exists",
                next_action: "Pending delivery is held by an unsent draft; wait for the user \
                              to send or remove the draft."
                    .to_owned(),
            });
        }

        if let Some(limit) = &session.usage_limit {
            let (reason, next_action) = if limit.account_block.is_some() {
                (
                    "account_blocked",
                    "Wait for the user to resolve the account block or switch accounts/models.",
                )
            } else if limit.resume_at_reset {
                (
                    "quota_resume_scheduled",
                    "Wait for automatic resume after the usage window resets.",
                )
            } else {
                (
                    "usage_limit",
                    "Wait for the usage window to reset or for the user to arm resume or switch \
                     models.",
                )
            };
            return Ok(WorkStatus {
                state: "quota_limited",
                reason,
                next_action: next_action.to_owned(),
            });
        }

        if let Some(waiting) = self.waiting(id)? {
            return Ok(WorkStatus {
                state: "queued",
                reason: "waiting_for_prerequisites",
                next_action: format!(
                    "Waiting for {}. The parent can release or drop the assignment.",
                    waiting.sessions().join(", ")
                ),
            });
        }
        match self.own_pending_wake(id, session)? {
            OwnWakeKind::Assignment => {
                return Ok(WorkStatus {
                    state: "queued",
                    reason: "queued_assignment",
                    next_action: "A queued assignment is ready to start; wait for its turn \
                                  rather than resending."
                        .to_owned(),
                });
            }
            OwnWakeKind::Report => {
                return Ok(WorkStatus {
                    state: "queued",
                    reason: "queued_report",
                    next_action: "A queued report or coordination message is ready to wake this \
                                  session; wait for it to start rather than resending."
                        .to_owned(),
                });
            }
            OwnWakeKind::None => {}
        }

        if let Some(reason) = own_non_passive_queue_reason(session) {
            return Ok(WorkStatus {
                state: "queued",
                reason,
                next_action: "A queued message is waiting to run; wait for the turn to start."
                    .to_owned(),
            });
        }

        match self.descendants_status(id, true)? {
            ChildrenStatus::Running => {
                return Ok(WorkStatus {
                    state: "waiting_for_children",
                    reason: "children_running",
                    next_action: "Wait for attached child sessions to finish; outcomes arrive \
                                  automatically."
                        .to_owned(),
                });
            }
            ChildrenStatus::Unsettled => {
                return Ok(WorkStatus {
                    state: "waiting_for_children",
                    reason: "children_unsettled",
                    next_action: "Wait for attached child sessions to report and settle."
                        .to_owned(),
                });
            }
            ChildrenStatus::None => {}
        }

        if let Some(question_id) =
            self.open_parent_question(id, session.parent_session_id.as_deref())?
        {
            return Ok(WorkStatus {
                state: "waiting_for_parent",
                reason: "open_question_to_parent",
                next_action: if is_self {
                    format!("Wait for your parent to answer question {question_id}.")
                } else {
                    format!(
                        "Answer open question {question_id} with sessions answer --questionId \
                         {question_id} --prompt <answer>."
                    )
                },
            });
        }

        if !session.background_tasks.is_empty() {
            return Ok(WorkStatus {
                state: "background",
                reason: "background_commands",
                next_action: "Background commands are still running; wait for completion or stop \
                              the session if no longer needed."
                    .to_owned(),
            });
        }

        if let Some(turn) = latest_turn {
            match turn.state {
                TurnState::Stopped => {
                    return Ok(WorkStatus {
                        state: "stopped",
                        reason: if stopped_by_user {
                            "stopped_by_user"
                        } else {
                            "stopped_by_agent"
                        },
                        next_action: if stopped_by_user {
                            "Stopped by the user; wait for the user to resume or send a new \
                             message."
                                .to_owned()
                        } else {
                            "Stopped by an agent; send a follow-up if more work is needed."
                                .to_owned()
                        },
                    });
                }
                TurnState::Failed => {
                    return Ok(WorkStatus {
                        state: "idle",
                        reason: "last_turn_failed",
                        next_action: "Inspect the failure before retrying or reassigning."
                            .to_owned(),
                    });
                }
                TurnState::Interrupted => {
                    return Ok(WorkStatus {
                        state: "idle",
                        reason: "last_turn_interrupted",
                        next_action: "Inspect latestAttempt or sessions read; send a follow-up if \
                                      work did not finish."
                            .to_owned(),
                    });
                }
                TurnState::Settled => {
                    return Ok(WorkStatus {
                        state: "idle",
                        reason: "settled",
                        next_action: "No active work.".to_owned(),
                    });
                }
                _ => {}
            }
        }

        if value.status == SessionStatus::Interrupted {
            return Ok(WorkStatus {
                state: "idle",
                reason: "last_turn_interrupted",
                next_action: "Inspect latestAttempt or sessions read; send a follow-up if work \
                              did not finish."
                    .to_owned(),
            });
        }

        Ok(WorkStatus {
            state: "idle",
            reason: "idle",
            next_action: "No active work.".to_owned(),
        })
    }

    pub(super) fn blocked_child_summary(
        &self,
        child_id: &str,
        parent_id: &str,
    ) -> rusqlite::Result<Option<(&'static str, &'static str)>> {
        let Some(snap) = self.recipient_snapshot(child_id)? else {
            return Ok(None);
        };
        if snap.archived {
            return Ok(None);
        }
        if snap.needs_input {
            return Ok(Some(("waiting_for_input", "pending_interaction")));
        }
        if snap.running
            || (snap.background_agents > 0 && snap.background_tasks > 0)
            || snap.active_sending
        {
            return Ok(None);
        }
        if snap.uncertain_count > 0 {
            return Ok(Some(("paused", "uncertain_delivery")));
        }
        if snap.queue_paused {
            let reason = match snap.queue_pause.as_deref() {
                Some("refused") => "queue_refused",
                Some("edit") => "queue_editing",
                Some("stopped") => "user_stopped",
                _ => "queue_paused",
            };
            return Ok(Some(("paused", reason)));
        }
        if snap.stopped_by_user && self.has_pending_linked_wake(child_id)? {
            return Ok(Some(("paused", "user_stopped")));
        }
        if snap.is_draft && self.has_pending_linked_wake(child_id)? {
            return Ok(Some(("paused", "draft_exists")));
        }
        if let Some(limit) = &snap.usage_limit {
            let reason = if limit.account_block.is_some() {
                "account_blocked"
            } else if limit.resume_at_reset {
                "quota_resume_scheduled"
            } else {
                "usage_limit"
            };
            return Ok(Some(("quota_limited", reason)));
        }
        if self
            .open_parent_question(child_id, Some(parent_id))?
            .is_some()
        {
            return Ok(Some(("waiting_for_parent", "open_question_to_parent")));
        }
        if snap.turn_state.as_deref() == Some("stopped") {
            let reason = if snap.stopped_by_user {
                "stopped_by_user"
            } else {
                "stopped_by_agent"
            };
            return Ok(Some(("stopped", reason)));
        }
        Ok(None)
    }

    pub(super) fn descendants_status(
        &self,
        id: &str,
        include_held_outcomes: bool,
    ) -> Result<ChildrenStatus, rusqlite::Error> {
        if let Some(remote) = self.remote
            && remote.has_working_child(self.conn, id)?
        {
            return Ok(ChildrenStatus::Running);
        }
        let mut descendants = self.descendants(id)?;
        let mut live = Vec::with_capacity(descendants.len());
        for descendant in descendants.drain(..) {
            if !self.archived(&descendant)? {
                live.push(descendant);
            }
        }
        if live.is_empty() {
            return Ok(ChildrenStatus::None);
        }
        if SessionStore::any_working(self.conn, &live).map_err(engine_failed)? {
            return Ok(ChildrenStatus::Running);
        }
        let mut unsettled = false;
        let mut held_outcome = self.conn.prepare_cached(
            "SELECT 1 FROM agent_batches WHERE target_id = ?1 AND kind = 'outcome' \
             AND state = 'held' LIMIT 1",
        )?;
        for child in &live {
            if let Some(turn) = self.latest_turn(child)? {
                if matches!(turn.state, TurnState::Submitted | TurnState::Running) {
                    return Ok(ChildrenStatus::Running);
                }
                if is_terminal(turn.state) {
                    let watches = self.watches_of(child)?;
                    let mut watchers: Vec<String> = watches
                        .iter()
                        .map(|watch| watch.watcher_id.clone())
                        .collect();
                    if let Some(parent) = self.creation(child)?.and_then(|c| c.parent_id)
                        && !watchers.contains(&parent)
                    {
                        watchers.push(parent);
                    }
                    for watcher in watchers {
                        let skipped = watches.iter().any(|watch| {
                            watch.watcher_id == watcher
                                && watch.skip_anchor.as_deref() == Some(turn.anchor.as_str())
                        });
                        if !skipped && !self.reported(child, &watcher, &turn.anchor)? {
                            unsettled = true;
                        }
                    }
                }
            }
            if include_held_outcomes && held_outcome.exists([child])? {
                unsettled = true;
            }
        }
        if unsettled {
            return Ok(ChildrenStatus::Unsettled);
        }
        let desc_set: HashSet<String> = live.into_iter().collect();
        for child in &desc_set {
            if self.has_waking_queued_report(child)?
                || self.has_own_pending_routable_batch(child)?
            {
                return Ok(ChildrenStatus::Unsettled);
            }
        }
        Ok(ChildrenStatus::None)
    }

    pub(super) fn has_waking_queued_report(&self, id: &str) -> Result<bool, rusqlite::Error> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM sessions AS s, \
                 json_each(s.body, '$.session.queuedMessages') AS q, \
                 json_each(q.value, '$.agentMessages') AS m \
                 WHERE s.id = ?1 AND json_extract(m.value, '$.deliveryId') IS NOT NULL \
                 AND COALESCE(json_extract(m.value, '$.policy'), 'wake') != 'passive'",
            )?
            .exists([id])
    }

    pub(super) fn has_own_pending_routable_batch(&self, id: &str) -> Result<bool, rusqlite::Error> {
        for batch in self.batches_for_watcher(id, &[BatchState::Pending, BatchState::Claimed])? {
            if !batch.passive && self.routes(&batch)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn own_pending_wake(
        &self,
        id: &str,
        session: &minicode_protocol::sessions::Session,
    ) -> Result<OwnWakeKind, rusqlite::Error> {
        let mut found = OwnWakeKind::None;
        for entry in &session.queued_messages {
            for message in &entry.agent_messages {
                if message.delivery_id.is_some() && message.policy != Some(DeliveryPolicy::Passive)
                {
                    if message.kind == AgentMessageKind::Task {
                        return Ok(OwnWakeKind::Assignment);
                    }
                    found = OwnWakeKind::Report;
                }
            }
        }
        if found != OwnWakeKind::None {
            return Ok(found);
        }
        for batch in self.batches_for_watcher(id, &[BatchState::Pending, BatchState::Claimed])? {
            if !batch.passive && self.routes(&batch)? {
                if batch.kind == BatchKind::Assignment {
                    return Ok(OwnWakeKind::Assignment);
                }
                found = OwnWakeKind::Report;
            }
        }
        Ok(found)
    }

    fn has_pending_linked_wake(&self, id: &str) -> Result<bool, rusqlite::Error> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM agent_batches WHERE watcher_id = ?1 AND route = 'linked' \
                 AND state IN ('pending', 'claimed') AND policy != 'passive' LIMIT 1",
            )?
            .exists([id])
    }

    fn open_parent_question(
        &self,
        id: &str,
        known_parent: Option<&str>,
    ) -> Result<Option<String>, rusqlite::Error> {
        let parent = match known_parent {
            Some(parent) => parent.to_owned(),
            None => match self.parent(id)? {
                Some(parent) => parent,
                None => return Ok(None),
            },
        };
        self.conn
            .prepare_cached(
                "SELECT q.delivery_id FROM agent_batches q \
                 WHERE q.watcher_id = ?1 AND q.target_id = ?2 \
                 AND q.kind = 'coordination' \
                 AND q.state NOT IN ('superseded', 'closed', 'answered') \
                 AND json_extract(q.messages, '$[0].coordination') = 'question' \
                 AND NOT EXISTS (SELECT 1 FROM agent_batches a WHERE a.delivery_id = 'answer:' || q.delivery_id) \
                 ORDER BY q.rowid LIMIT 1",
            )?
            .query_row(params![parent, id], |row| row.get(0))
            .optional()
    }
}

fn own_non_passive_queue_reason(
    session: &minicode_protocol::sessions::Session,
) -> Option<&'static str> {
    let mut has_message = false;
    for entry in &session.queued_messages {
        let passive_only = !entry.agent_messages.is_empty()
            && entry
                .agent_messages
                .iter()
                .all(|m| m.delivery_id.is_some() && m.policy == Some(DeliveryPolicy::Passive));
        if passive_only {
            continue;
        }
        if entry
            .agent_messages
            .iter()
            .any(|m| m.kind == AgentMessageKind::Task)
        {
            return Some("queued_assignment");
        }
        has_message = true;
    }
    has_message.then_some("queued_message")
}
