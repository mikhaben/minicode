use super::*;

mod pointers;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{Coordination, UsageLimit};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(crate) struct DeliveryStatus {
    pub delivery_state: &'static str,
    pub reason: &'static str,
    pub observing_run_id: Option<String>,
    pub answered: bool,
    pub answer: Option<Value>,
    pub next_action: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BatchMeta {
    pub state: BatchState,
    pub wake: bool,
    pub route: Route,
}

#[derive(Debug, Clone)]
pub(super) struct RecipientSnapshot {
    pub running: bool,
    pub archived: bool,
    pub needs_input: bool,
    pub is_draft: bool,
    pub stopped_by_user: bool,
    pub queue_paused: bool,
    pub queue_pause: Option<String>,
    pub uncertain_count: i64,
    pub usage_limit: Option<UsageLimit>,
    pub background_tasks: i64,
    pub background_agents: i64,
    pub active_sending: bool,
    pub turn_state: Option<String>,
    pub is_minicode: bool,
}

struct QueuedMatch {
    follow_up: Option<String>,
    uncertain: bool,
}

impl AgentStore<'_> {
    fn report_policy(
        &self,
        recipient: &str,
        message: &AgentMessage,
        id: &str,
    ) -> rusqlite::Result<Option<DeliveryPolicy>> {
        let Some((route, target, policy)) = self
            .conn
            .prepare_cached(
                "SELECT route,target_id,policy FROM agent_batches WHERE delivery_id=?1 AND watcher_id=?2
             AND state IN ('claimed','accepted','uncertain','pending') AND kind != 'assignment'",
            )?
            .query_row(params![id, recipient], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })
            .optional()?
        else {
            return Ok(None);
        };
        let authorized =
            match Route::parse(&route) {
                Route::Linked => self.attached_pair(recipient, &target)?,
                Route::Team => self.same_active_team(recipient, &target)?.is_some(),
                Route::Watch => self.can_deliver(recipient, &target)?
                    && (message.action == Some(AgentAction::Discard)
                        || self
                            .conn
                            .prepare_cached(
                                "SELECT 1 FROM agent_watches WHERE watcher_id=?1 AND session_id=?2",
                            )?
                            .exists(params![recipient, target])?),
                Route::Native => recipient == target,
                Route::Remote => self.remote_link(recipient, &target)?,
                Route::Deleted => self
                    .conn
                    .prepare_cached(
                        "SELECT 1 FROM agent_subject_history WHERE watcher_id=?1 AND subject_id=?2",
                    )?
                    .exists(params![recipient, target])?,
            };
        if !authorized
            || !self.report_still_deliverable(recipient, message)?
            || (id.starts_with("close:") && !self.close_due(recipient, id)?)
        {
            return Ok(None);
        }
        Ok(Some(if policy == "passive" {
            DeliveryPolicy::Passive
        } else {
            DeliveryPolicy::Wake
        }))
    }

    pub(crate) fn resolve_report(
        &mut self,
        recipient: &str,
        message: &AgentMessage,
        delivered: bool,
    ) -> rusqlite::Result<bool> {
        let Some(id) = message.delivery_id.as_deref() else {
            return Ok(false);
        };
        let pointer = format!("uncertain:{id}");
        let handed_off = self.retire_pointer(recipient, &pointer)?;
        let permitted = self.report_policy(recipient, message, id)?.is_some();
        if delivered {
            self.set_state(&[id.to_owned()], BatchState::Accepted)?;
            return Ok(permitted);
        }
        if !permitted {
            return Ok(false);
        }
        if handed_off {
            return Ok(true);
        }
        self.conn.prepare_cached(
            "UPDATE agent_batches SET state='pending' WHERE watcher_id=?1 AND delivery_id=?2 AND state='uncertain'"
        )?.execute(params![recipient,id])?;
        Ok(false)
    }

    pub(crate) fn uncertain_report(
        &mut self,
        recipient: &str,
        message: &AgentMessage,
    ) -> rusqlite::Result<bool> {
        let Some(id) = message.delivery_id.as_deref() else {
            return Ok(false);
        };
        let Some(policy) = self.report_policy(recipient, message, id)? else {
            return Ok(false);
        };
        self.set_one(id, BatchState::Uncertain)?;
        if id.starts_with("uncertain:") || id.starts_with("close:") {
            return Ok(true);
        }
        let pointer = format!("uncertain:{id}");
        let quote = minicode_platform::service::shell_quote;
        let notice = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: recipient.to_owned(),
            to: recipient.to_owned(),
            delivery_id: Some(pointer.clone()),
            policy: Some(policy),
            body: format!(
                "Delivery of a report from {} is uncertain. Check it before acting with\nminicode-cli sessions read --sessionId {} --deliveryId {} --offset 0",
                message.from,
                quote(recipient),
                quote(id)
            ),
            ..AgentMessage::default()
        };
        self.insert(ReportBatch {
            delivery_id: &pointer,
            watcher: recipient,
            target: recipient,
            anchor: None,
            kind: BatchKind::Notice,
            messages: &[notice],
            state: BatchState::Pending,
            wake: false,
            route: Route::Native,
        })?;
        Ok(true)
    }

    pub(super) fn recipient_snapshot(
        &self,
        session_id: &str,
    ) -> rusqlite::Result<Option<RecipientSnapshot>> {
        self.conn
            .prepare_cached(
                "SELECT s.status = 'running', \
                        s.archived != 0, \
                        s.needs_input != 0, \
                        s.is_draft != 0, \
                        s.turn_state = 'stopped' \
                            AND json_extract(t.body, '$.turn.stoppedBy.kind') = 'user', \
                        CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.session.queueStatus') END = 'paused', \
                        CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.session.queuePause') END, \
                        COALESCE(CASE WHEN json_valid(s.body) THEN json_array_length(s.body, '$.session.uncertainQueueIds') END, 0), \
                        CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.session.usageLimit') END, \
                        COALESCE(CASE WHEN json_valid(s.body) THEN json_array_length(s.body, '$.session.backgroundTasks') END, 0), \
                        COALESCE(CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.session.backgroundAgents') END, 0), \
                        EXISTS(SELECT 1 FROM json_each(CASE WHEN json_valid(s.body) THEN s.body ELSE '{}' END, '$.session.sending') sm \
                               WHERE json_extract(sm.value, '$.refused') IS NULL), \
                        s.turn_state, \
                        s.app = 'minicode' \
                 FROM sessions s \
                 LEFT JOIN session_blocks t ON t.session_id = s.id AND t.block_id = s.turn_block_id \
                 WHERE s.id = ?1",
            )?
            .query_row([session_id], |row| {
                let raw_limit: Option<String> = row.get(8)?;
                let usage_limit = raw_limit
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<UsageLimit>(raw).ok());
                Ok(RecipientSnapshot {
                    running: row.get(0)?,
                    archived: row.get(1)?,
                    needs_input: row.get(2)?,
                    is_draft: row.get(3)?,
                    stopped_by_user: row.get::<_, Option<bool>>(4)?.unwrap_or(false),
                    queue_paused: row.get::<_, Option<bool>>(5)?.unwrap_or(false),
                    queue_pause: row.get(6)?,
                    uncertain_count: row.get(7)?,
                    usage_limit,
                    background_tasks: row.get(9)?,
                    background_agents: row.get(10)?,
                    active_sending: row.get(11)?,
                    turn_state: row.get(12)?,
                    is_minicode: row.get(13)?,
                })
            })
            .optional()
    }

    pub(crate) fn still_queued_note(
        &self,
        recipient: &str,
        sender: &str,
    ) -> rusqlite::Result<Option<String>> {
        let waiting = self
            .conn
            .prepare_cached(
                "SELECT COALESCE(json_extract(m.value, '$.requestId'), \
                                 json_extract(m.value, '$.deliveryId')) \
                 FROM sessions s, \
                      json_each(CASE WHEN json_valid(s.body) THEN s.body ELSE '{}' END, '$.session.queuedMessages') q, \
                      json_each(q.value, '$.agentMessages') m \
                 WHERE s.id = ?1 AND json_extract(m.value, '$.from') = ?2 \
                 ORDER BY q.key, m.key",
            )?
            .query_map(params![recipient, sender], |row| {
                row.get::<_, Option<String>>(0)
            })?
            .filter_map(Result::transpose)
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((!waiting.is_empty()).then(|| {
            format!(
                "The recipient's queue still holds {} earlier message(s) from you: {}. Their \
                 receipt is unconfirmed and this one can arrive first, so do not refer to them \
                 as received.",
                waiting.len(),
                waiting.join(", ")
            )
        }))
    }

    fn queued_delivery_match(
        &self,
        message: &AgentMessage,
    ) -> rusqlite::Result<Option<QueuedMatch>> {
        self.conn
            .prepare_cached(
                "SELECT json_extract(q.value, '$.followUp'), \
                        EXISTS(SELECT 1 FROM json_each(s.body, '$.session.uncertainQueueIds') u \
                               WHERE u.value = json_extract(q.value, '$.id')) \
                 FROM sessions s, \
                      json_each(CASE WHEN json_valid(s.body) THEN s.body ELSE '{}' END, '$.session.queuedMessages') q, \
                      json_each(q.value, '$.agentMessages') m \
                 WHERE s.id = ?1 \
                 AND (json_extract(m.value, '$.deliveryId') = ?2 \
                      OR (?2 IS NULL AND json_extract(m.value, '$.from') = ?3 \
                          AND json_extract(m.value, '$.requestId') = ?4)) \
                 LIMIT 1",
            )?
            .query_row(
                params![
                    message.to,
                    message.delivery_id,
                    message.from,
                    message.request_id
                ],
                |row| {
                    Ok(QueuedMatch {
                        follow_up: row.get(0)?,
                        uncertain: row.get(1)?,
                    })
                },
            )
            .optional()
    }

    pub(crate) fn inspect_delivery_by_id(
        &self,
        delivery_id: &str,
        viewer: &str,
        app: AppId,
    ) -> rusqlite::Result<Option<Value>> {
        let row = self
            .conn
            .prepare_cached(
                "SELECT watcher_id, target_id, messages, state, COALESCE(wake, 0), policy, route \
                 FROM agent_batches WHERE delivery_id = ?1",
            )?
            .query_row([delivery_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .optional()?;
        let Some((watcher_id, target_id, raw_messages, state_name, wake, policy_name, route_name)) =
            row
        else {
            return Ok(None);
        };
        let Some(messages) = crate::report_rows::readable(delivery_id, &raw_messages) else {
            return Ok(None);
        };
        let Some(message) = messages
            .iter()
            .find(|message| message.delivery_id.as_deref() == Some(delivery_id))
            .or_else(|| messages.last())
        else {
            return Ok(None);
        };
        let state = BatchState::parse(&state_name);
        let route = Route::parse(&route_name);
        if !self.can_inspect_delivery(&super::coordination::DeliveryAuth {
            viewer,
            app,
            watcher_id: &watcher_id,
            target_id: &target_id,
            from: &message.from,
            to: &message.to,
            route,
            state,
        })? {
            return Ok(None);
        }
        let status = self.delivery_status(message, Some(BatchMeta { state, wake, route }))?;
        let mut out = json!({
            "deliveryId": delivery_id,
            "kind": message.kind,
            "from": message.from,
            "to": message.to,
            "policy": policy_name,
            "deliveryState": status.delivery_state,
            "reason": status.reason,
            "observingRunId": status.observing_run_id,
            "answered": status.answered,
            "nextAction": status.next_action,
        });
        if let Some(request_id) = &message.request_id {
            out["requestId"] = json!(request_id);
        }
        if let Some(coordination) = message.coordination {
            out["coordination"] = json!(coordination);
        }
        if let Some(question_id) = &message.question_id {
            out["questionId"] = json!(question_id);
        }
        if let Some(answer) = status.answer {
            out["answer"] = answer;
        }
        Ok(Some(out))
    }

    pub(crate) fn delivery_status(
        &self,
        message: &AgentMessage,
        hint: Option<BatchMeta>,
    ) -> rusqlite::Result<DeliveryStatus> {
        let is_question = message.coordination == Some(Coordination::Question)
            || (message.question_id.is_some()
                && message.coordination != Some(Coordination::Answer));
        let (answered, answer_summary) = if is_question {
            match message.question_id.as_deref() {
                Some(qid) => self.answer_evidence(qid)?,
                None => (false, None),
            }
        } else {
            (false, None)
        };

        let keys = params![
            message.to,
            message.delivery_id,
            message.from,
            message.request_id
        ];
        let observed = self
            .conn
            .prepare_cached(
                "SELECT COALESCE(json_extract(b.body, '$.acceptedAt'), json_extract(b.body, '$.turn.acceptedAt')) IS NOT NULL,
                        COALESCE(json_extract(b.body, '$.dispatchedAt'), json_extract(b.body, '$.turn.dispatchedAt')) IS NOT NULL,
                        (SELECT json_extract(t.body, '$.turn.runId') FROM session_blocks t
                         WHERE t.session_id=b.session_id AND t.ord<=b.ord AND json_type(t.body, '$.turn')='object'
                         ORDER BY t.ord DESC LIMIT 1)
                 FROM session_blocks b, json_each(b.body, '$.agentMessages') m WHERE b.session_id=?1
                 AND (json_extract(m.value, '$.deliveryId')=?2 OR (?2 IS NULL AND json_extract(m.value, '$.from')=?3 AND json_extract(m.value, '$.requestId')=?4))
                 ORDER BY b.ord DESC LIMIT 1",
            )?
            .query_row(keys, |row| {
                Ok((
                    row.get::<_, bool>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .optional()?;
        match observed {
            Some((true, _, run)) => {
                let (reason, next_action) = if answered {
                    (
                        "answered",
                        "Question is already answered; do not retry.".to_owned(),
                    )
                } else if is_question {
                    (
                        "harness_accepted_awaiting_answer",
                        "Recipient harness accepted the question, but no explicit answer is \
                         recorded yet; wait for sessions answer rather than retrying."
                            .to_owned(),
                    )
                } else {
                    let action = match &run {
                        Some(run_id) => format!(
                            "Accepted by the recipient's harness in run {run_id}; do not resend."
                        ),
                        None => "Accepted by the recipient's harness; do not resend.".to_owned(),
                    };
                    ("harness_accepted", action)
                };
                return Ok(DeliveryStatus {
                    delivery_state: "harnessAccepted",
                    reason,
                    observing_run_id: run,
                    answered,
                    answer: answer_summary,
                    next_action,
                });
            }
            Some((false, true, _)) => {
                return Ok(DeliveryStatus {
                    delivery_state: "uncertain",
                    reason: "dispatched_unconfirmed",
                    observing_run_id: None,
                    answered,
                    answer: answer_summary,
                    next_action: "Delivery is uncertain (dispatched without harness acceptance); \
                                  wait for resolution and do not retry blindly."
                        .to_owned(),
                });
            }
            Some((false, false, _)) => {
                return Ok(DeliveryStatus {
                    delivery_state: "queued",
                    reason: "admitted_not_dispatched",
                    observing_run_id: None,
                    answered,
                    answer: answer_summary,
                    next_action: "Admitted to the recipient session and awaiting harness \
                                  dispatch; wait rather than resending."
                        .to_owned(),
                });
            }
            None => {}
        }

        let recipient = self.recipient_snapshot(&message.to)?;
        if let Some(queued) = self.queued_delivery_match(message)? {
            if queued.uncertain {
                return Ok(DeliveryStatus {
                    delivery_state: "uncertain",
                    reason: "delivery_uncertain",
                    observing_run_id: None,
                    answered,
                    answer: answer_summary,
                    next_action: "Delivery is uncertain in the recipient's queue; wait for the \
                                  user to inspect or discard it and do not retry blindly."
                        .to_owned(),
                });
            }
            if let Some(recipient) = &recipient
                && let Some((delivery_state, reason, next_action)) =
                    recipient_blocker(recipient, None)
            {
                return Ok(DeliveryStatus {
                    delivery_state,
                    reason,
                    observing_run_id: None,
                    answered,
                    answer: answer_summary,
                    next_action,
                });
            }
            let running = recipient.as_ref().is_some_and(|r| r.running);
            let (reason, next_action) = if queued.follow_up.as_deref() == Some("steer") && running {
                (
                    "steer_pending_acceptance",
                    "Steer is queued for the recipient's running turn; wait for harness \
                     acceptance."
                        .to_owned(),
                )
            } else if queued.follow_up.as_deref() == Some("queue") && running {
                (
                    "queued_after_active_turn",
                    "Queued to run after the recipient's active turn settles; do not resend."
                        .to_owned(),
                )
            } else if message.policy == Some(DeliveryPolicy::Passive) && !running {
                let route = hint.map(|meta| meta.route).or_else(|| {
                    message
                        .delivery_id
                        .as_deref()
                        .and_then(|id| self.batch_meta(id).ok().flatten())
                        .map(|meta| meta.route)
                });
                let next_action = if route == Some(Route::Linked)
                    && recipient.as_ref().is_some_and(|r| r.is_minicode)
                    && message.coordination == Some(Coordination::Finding)
                {
                    "Passive FYI queued for the recipient's next turn; the idle recipient will \
                     not be woken. Omit --mode passive on sessions send if action or review is \
                     needed now."
                } else {
                    "Passive update queued to ride the recipient's next turn without waking it."
                };
                ("passive_waiting_for_next_turn", next_action.to_owned())
            } else {
                (
                    "queued_for_next_turn",
                    "Queued for the recipient's next turn; wait rather than resending.".to_owned(),
                )
            };
            return Ok(DeliveryStatus {
                delivery_state: "queued",
                reason,
                observing_run_id: None,
                answered,
                answer: answer_summary,
                next_action,
            });
        }

        let batch_meta = match hint {
            Some(meta) => Some(meta),
            None => match message.delivery_id.as_deref() {
                Some(id) => self.batch_meta(id)?,
                None => None,
            },
        };

        if let Some(meta) = batch_meta {
            match meta.state {
                BatchState::Uncertain => {
                    return Ok(DeliveryStatus {
                        delivery_state: "uncertain",
                        reason: "delivery_uncertain",
                        observing_run_id: None,
                        answered,
                        answer: answer_summary,
                        next_action: "Delivery is uncertain (the recipient harness may already \
                                      have received it); do not send a duplicate."
                            .to_owned(),
                    });
                }
                BatchState::Closed => {
                    return Ok(DeliveryStatus {
                        delivery_state: "closed",
                        reason: "participant_deleted",
                        observing_run_id: None,
                        answered,
                        answer: answer_summary,
                        next_action: "The other session was deleted; do not retry.".to_owned(),
                    });
                }
                BatchState::Answered => {
                    return Ok(DeliveryStatus {
                        delivery_state: "closed",
                        reason: "answered",
                        observing_run_id: None,
                        answered: true,
                        answer: answer_summary,
                        next_action: "Question is already answered; do not retry.".to_owned(),
                    });
                }
                BatchState::Superseded => {
                    let (reason, next_action) = if answered {
                        (
                            "answered_before_delivery",
                            "Question was already answered before delivery; do not retry.",
                        )
                    } else {
                        (
                            "superseded",
                            "This delivery was superseded by a newer update or state change; do \
                             not retry.",
                        )
                    };
                    return Ok(DeliveryStatus {
                        delivery_state: "superseded",
                        reason,
                        observing_run_id: None,
                        answered,
                        answer: answer_summary,
                        next_action: next_action.to_owned(),
                    });
                }
                BatchState::Held => {
                    if message.kind == AgentMessageKind::Task
                        && self.waiting(&message.to)?.is_some()
                    {
                        return Ok(DeliveryStatus {
                            delivery_state: "held",
                            reason: "waiting_for_prerequisites",
                            observing_run_id: None,
                            answered,
                            answer: answer_summary,
                            next_action: "Wait for prerequisites, release this task or stop it."
                                .into(),
                        });
                    }
                    let reason = if meta.wake {
                        "waiting_for_harness_wake"
                    } else {
                        "waiting_for_subtree"
                    };
                    return Ok(DeliveryStatus {
                        delivery_state: "held",
                        reason,
                        observing_run_id: None,
                        answered,
                        answer: answer_summary,
                        next_action: "Held until the source session's background wake or attached \
                                      children settle; do not retry."
                            .to_owned(),
                    });
                }
                BatchState::Accepted => {
                    return Ok(DeliveryStatus {
                        delivery_state: "discarded",
                        reason: "removed_or_edited",
                        observing_run_id: None,
                        answered,
                        answer: answer_summary,
                        next_action: "No longer in the recipient's transcript or queue (discarded \
                                      or edited); check notices before sending a new request."
                            .to_owned(),
                    });
                }
                BatchState::Pending | BatchState::Claimed | BatchState::Unknown => {
                    if let Some(recipient) = &recipient {
                        if let Some((delivery_state, reason, next_action)) =
                            recipient_blocker(recipient, Some(meta.route))
                        {
                            return Ok(DeliveryStatus {
                                delivery_state,
                                reason,
                                observing_run_id: None,
                                answered,
                                answer: answer_summary,
                                next_action,
                            });
                        }
                        if message.policy == Some(DeliveryPolicy::Passive) && !recipient.running {
                            let next_action = if meta.route == Route::Linked
                                && recipient.is_minicode
                                && message.coordination == Some(Coordination::Finding)
                            {
                                "Stored as a passive FYI; the idle recipient will not be woken \
                                 until its next turn. Omit --mode passive on sessions send if \
                                 action or review is needed now."
                            } else if meta.route == Route::Team {
                                "Stored as a passive team update; it will ride the peer's next \
                                 turn without waking an idle teammate."
                            } else {
                                "Stored as a passive update; it will ride the recipient's next \
                                 turn without waking an idle session."
                            };
                            return Ok(DeliveryStatus {
                                delivery_state: "stored",
                                reason: "passive_waiting_for_next_turn",
                                observing_run_id: None,
                                answered,
                                answer: answer_summary,
                                next_action: next_action.to_owned(),
                            });
                        }
                        if message.queue_after_turn && recipient.running {
                            return Ok(DeliveryStatus {
                                delivery_state: "queued",
                                reason: "queued_after_active_turn",
                                observing_run_id: None,
                                answered,
                                answer: answer_summary,
                                next_action: "Queued to run after the recipient's active turn \
                                              settles; do not resend."
                                    .to_owned(),
                            });
                        }
                        if meta.state == BatchState::Claimed {
                            return Ok(DeliveryStatus {
                                delivery_state: "queued",
                                reason: "delivery_in_flight",
                                observing_run_id: None,
                                answered,
                                answer: answer_summary,
                                next_action: "Delivery is in flight to the recipient; wait for \
                                              harness acceptance."
                                    .to_owned(),
                            });
                        }
                        if recipient.running {
                            return Ok(DeliveryStatus {
                                delivery_state: "stored",
                                reason: "recipient_running",
                                observing_run_id: None,
                                answered,
                                answer: answer_summary,
                                next_action: "Stored while the recipient runs; it will steer or \
                                              follow once the recipient can accept it."
                                    .to_owned(),
                            });
                        }
                    }
                }
            }
        }

        Ok(DeliveryStatus {
            delivery_state: "stored",
            reason: "pending_delivery",
            observing_run_id: None,
            answered,
            answer: answer_summary,
            next_action: "Stored and pending daemon delivery; wait rather than resending."
                .to_owned(),
        })
    }

    pub(crate) fn admission_hint_for_route(
        &self,
        recipient_id: &str,
        delivery_id: &str,
        policy: DeliveryPolicy,
        queued_assignment: bool,
        route: Route,
    ) -> rusqlite::Result<(&'static str, String)> {
        let recipient = self.recipient_snapshot(recipient_id)?;
        if let Some(recipient) = &recipient {
            if let Some((_, reason, next_action)) = recipient_blocker(recipient, Some(route)) {
                return Ok((
                    reason,
                    format!(
                        "{next_action} Inspect with minicode-cli deliveries get --id \
                         {delivery_id}."
                    ),
                ));
            }
            if policy == DeliveryPolicy::Passive && !recipient.running {
                let extra = if route == Route::Team {
                    format!(
                        "Stored as a passive team update (idle peers are not woken). Inspect with \
                         minicode-cli deliveries get --id {delivery_id} or team read --id \
                         {delivery_id}."
                    )
                } else if route == Route::Linked && recipient.is_minicode {
                    format!(
                        "Stored as a passive FYI: the idle recipient will not be woken until its \
                         next turn (omit --mode passive on sessions send if action or review is \
                         needed now). Inspect with minicode-cli deliveries get --id {delivery_id}."
                    )
                } else {
                    format!(
                        "Stored as a passive update for the recipient's next turn. Inspect with \
                         minicode-cli deliveries get --id {delivery_id}."
                    )
                };
                return Ok(("passive_waiting_for_next_turn", extra));
            }
            if queued_assignment && recipient.running {
                return Ok((
                    "queued_after_active_turn",
                    format!(
                        "Queued after the recipient's active turn. Inspect with minicode-cli \
                         deliveries get --id {delivery_id}."
                    ),
                ));
            }
            if recipient.running {
                let extra = if policy == DeliveryPolicy::Passive
                    && route == Route::Linked
                    && recipient.is_minicode
                {
                    format!(
                        "Stored as a passive FYI for the recipient's running turn (rides next \
                         turn without waking if idle). Inspect with minicode-cli deliveries get \
                         --id {delivery_id}."
                    )
                } else {
                    format!(
                        "Stored for the recipient's running turn. Inspect with minicode-cli \
                         deliveries get --id {delivery_id}."
                    )
                };
                return Ok(("recipient_running", extra));
            }
        }
        let next_action = if policy == DeliveryPolicy::Wake && route == Route::Linked {
            format!(
                "Stored to wake the idle recipient for delivery. Inspect with minicode-cli \
                 deliveries get --id {delivery_id}."
            )
        } else {
            format!(
                "Stored for delivery. Inspect with minicode-cli deliveries get --id {delivery_id}."
            )
        };
        Ok(("pending_delivery", next_action))
    }

    fn batch_meta(&self, delivery_id: &str) -> rusqlite::Result<Option<BatchMeta>> {
        self.conn
            .prepare_cached(
                "SELECT state, COALESCE(wake, 0), route FROM agent_batches WHERE delivery_id = ?1",
            )?
            .query_row([delivery_id], |row| {
                let state: String = row.get(0)?;
                let wake: bool = row.get(1)?;
                let route: String = row.get(2)?;
                Ok(BatchMeta {
                    state: BatchState::parse(&state),
                    wake,
                    route: Route::parse(&route),
                })
            })
            .optional()
    }

    fn answer_evidence(&self, question_id: &str) -> rusqlite::Result<(bool, Option<Value>)> {
        let answer_id = format!("answer:{question_id}");
        let row = self
            .conn
            .prepare_cached(
                "SELECT messages, state, COALESCE(wake, 0), route FROM agent_batches \
                 WHERE delivery_id = ?1",
            )?
            .query_row([&answer_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .optional()?;
        let Some((raw, state, wake, route)) = row else {
            return Ok((false, None));
        };
        let Some(messages) = crate::report_rows::readable(&answer_id, &raw) else {
            return Ok((true, Some(json!({ "deliveryId": answer_id }))));
        };
        let Some(message) = messages.last() else {
            return Ok((true, Some(json!({ "deliveryId": answer_id }))));
        };
        let status = self.delivery_status(
            message,
            Some(BatchMeta {
                state: BatchState::parse(&state),
                wake,
                route: Route::parse(&route),
            }),
        )?;
        Ok((
            true,
            Some(json!({
                "deliveryId": answer_id,
                "deliveryState": status.delivery_state,
                "observingRunId": status.observing_run_id,
            })),
        ))
    }
}

fn recipient_blocker(
    recipient: &RecipientSnapshot,
    pending_route: Option<Route>,
) -> Option<(&'static str, &'static str, String)> {
    if recipient.needs_input {
        return Some((
            "held",
            "recipient_waiting_for_input",
            "Held while the recipient waits for user input (approval or question).".to_owned(),
        ));
    }
    if pending_route.is_some() && recipient.uncertain_count > 0 {
        return Some((
            "held",
            "recipient_uncertain_queue",
            "Held because the recipient's queue has an uncertain delivery; wait for the user to \
             resolve it and do not retry blindly."
                .to_owned(),
        ));
    }
    if recipient.queue_paused {
        return Some(match recipient.queue_pause.as_deref() {
            Some("refused") => (
                "refused",
                "recipient_queue_refused",
                "The recipient's queue is paused after a refused message; wait for the user to \
                 resume instead of retrying."
                    .to_owned(),
            ),
            Some("stopped") => (
                "held",
                "recipient_user_stopped",
                "Held in the recipient's paused queue after a user stop; wait for the user to \
                 resume or send a new message."
                    .to_owned(),
            ),
            Some("edit") => (
                "held",
                "recipient_queue_editing",
                "Held while the user edits a queued message in the recipient session.".to_owned(),
            ),
            _ => (
                "held",
                "recipient_queue_paused",
                "Held in the recipient's paused queue; wait for the user to resume.".to_owned(),
            ),
        });
    }
    if matches!(pending_route, Some(Route::Linked | Route::Team)) && recipient.stopped_by_user {
        return Some((
            "held",
            "recipient_user_stopped",
            "Held because the user stopped the recipient session; wait for the user to resume or \
             send a new message."
                .to_owned(),
        ));
    }
    if matches!(pending_route, Some(Route::Linked | Route::Team)) && recipient.is_draft {
        return Some((
            "held",
            "recipient_draft_exists",
            "Held because the recipient session has an unsent draft; wait for the user to send \
             or remove it."
                .to_owned(),
        ));
    }
    if let Some(limit) = &recipient.usage_limit {
        let (reason, action) = if limit.account_block.is_some() {
            (
                "recipient_account_blocked",
                "Held because the recipient's account is blocked; wait for user recovery.",
            )
        } else if limit.resume_at_reset {
            (
                "recipient_quota_resume_scheduled",
                "Held by a usage limit on the recipient; automatic resume is scheduled after reset.",
            )
        } else {
            (
                "recipient_quota_limited",
                "Held by a usage limit on the recipient; wait for reset or user recovery.",
            )
        };
        return Some(("held", reason, action.to_owned()));
    }
    None
}
