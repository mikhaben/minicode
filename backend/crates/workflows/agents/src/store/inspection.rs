use super::*;
use minicode_protocol::sessions::QueueStatus;
use minicode_sessions::agents::interactions::pending_interaction;
use minicode_transcript::session::session_needs_input;
use serde_json::{Value, json};

struct RecoveryInput<'a> {
    value: &'a HostSession,
    viewer: &'a str,
    turn: Option<&'a TurnRecord>,
    current_assignment: Option<&'a RequestRef>,
    latest_assignment: Option<Value>,
    queued: &'a [Value],
    questions: &'a [AgentMessage],
    previous_result_ref: Option<Value>,
}

impl AgentStore<'_> {
    pub(crate) fn inspection(&self, value: &HostSession, viewer: &str) -> rusqlite::Result<Value> {
        let session = &value.session;
        let id = session.id.as_str();
        let active_teammates = if viewer == id {
            self.active_teammates_json(id)?
        } else {
            "[]".to_owned()
        };
        let mut open = self.conn.prepare_cached(
            "SELECT q.messages FROM agent_batches q WHERE (q.watcher_id = ?1 OR q.target_id = ?1)
             AND q.kind = 'coordination' AND q.state NOT IN ('superseded','closed','answered')
             AND json_extract(q.messages, '$[0].coordination') = 'question'
             AND NOT EXISTS (SELECT 1 FROM agent_batches a WHERE a.delivery_id = 'answer:' || q.delivery_id)
             AND (
               (q.route != 'team' AND (?1 = ?2 OR q.watcher_id = ?2 OR q.target_id = ?2))
               OR (
                 ?1 = ?2 AND q.route = 'team'
                 AND EXISTS (SELECT 1 FROM json_each(?3) m
                             WHERE m.value = CASE WHEN q.watcher_id = ?1 THEN q.target_id ELSE q.watcher_id END)
               )
             )
             ORDER BY q.rowid",
        )?;
        let mut questions = Vec::new();
        for row in open.query_map(params![id, viewer, &active_teammates], |r| {
            r.get::<_, String>(0)
        })? {
            questions.extend(self.decode_messages(&row?)?);
        }
        let mut closed = self.conn.prepare_cached(
            "SELECT delivery_id,json_extract(messages,'$[0].from'),json_extract(messages,'$[0].to')
             FROM agent_batches WHERE watcher_id=?1 AND state='closed'
             AND (?1=?2 OR (route != 'team' AND target_id=?2)) ORDER BY rowid",
        )?;
        let closed_questions = closed
            .query_map(params![id, viewer], |r| {
                Ok(json!({
                    "questionId": r.get::<_, String>(0)?,
                    "from": r.get::<_, String>(1)?,
                    "to": r.get::<_, String>(2)?,
                    "reason": "participantDeleted",
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let latest = self
            .conn
            .prepare_cached(
                "SELECT created_at, messages FROM agent_batches WHERE (watcher_id = ?1 OR target_id = ?1)
             AND kind IN ('coordination','assignment')
             AND (
               (route != 'team' AND (?1 = ?2 OR watcher_id = ?2 OR target_id = ?2))
               OR (
                 ?1 = ?2 AND route = 'team' AND state NOT IN ('superseded','closed')
                 AND EXISTS (SELECT 1 FROM json_each(?3) m
                             WHERE m.value = CASE WHEN watcher_id = ?1 THEN target_id ELSE watcher_id END)
               )
             )
             ORDER BY rowid DESC LIMIT 1",
            )?
            .query_row(params![id, viewer, &active_teammates], |r| {
                Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        let legacy = session.blocks.iter().rev().find_map(|block| {
            let Block::User(user) = &**block else {
                return None;
            };
            let sent = user.agent_messages.iter().rev().find(|m| {
                m.coordination.is_none()
                    && matches!(m.kind, AgentMessageKind::Task | AgentMessageKind::Message)
                    && (viewer == id || m.from == viewer || m.to == viewer)
            })?;
            let received = user
                .accepted_at
                .or_else(|| user.turn.as_ref().and_then(|t| t.accepted_at))
                .or(user.started_at);
            Some((received, sent))
        });
        let latest = match (latest, legacy) {
            (Some((created, _)), Some((received, message))) if received > created => {
                Some(message.clone())
            }
            (Some((_, raw)), _) => self.decode_messages(&raw)?.pop(),
            (None, legacy) => legacy.map(|(_, message)| message.clone()),
        };
        let latest_evidence = match latest.as_ref() {
            Some(message) => {
                let status = self.delivery_status(message, None)?;
                let mut evidence = json!({
                    "answered": status.answered,
                    "deliveryState": status.delivery_state,
                    "reason": status.reason,
                    "observingRunId": status.observing_run_id,
                    "nextAction": status.next_action,
                });
                if let Some(delivery_id) = &message.delivery_id {
                    evidence["deliveryId"] = json!(delivery_id);
                }
                if let Some(answer) = status.answer {
                    evidence["answer"] = answer;
                }
                Some(evidence)
            }
            None => None,
        };
        let previous_row = self
            .conn
            .prepare_cached(
                "SELECT anchor_id, state, messages FROM agent_batches
                 WHERE target_id = ?1 AND (?1 = ?2 OR watcher_id = ?2) AND kind = 'outcome' \
                 ORDER BY rowid DESC LIMIT 1",
            )?
            .query_row(params![id, viewer], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()?;
        let mut previous_ref = None;
        let previous = match previous_row {
            Some((anchor, state, raw)) => {
                let result = self.decode_messages(&raw)?.pop();
                let turn = turn_record(value, &anchor);
                let attempt_id = turn.map(|t| t.run_id.as_str());
                let (delivery_state, reason, observed, next_action) = match &result {
                    Some(message) => {
                        let status = self.delivery_status(message, None)?;
                        previous_ref = Some(json!({
                            "deliveryId": message.delivery_id,
                            "requestId": message.request_id,
                            "attemptId": attempt_id,
                            "status": message.status,
                            "deliveryState": status.delivery_state,
                            "observingRunId": status.observing_run_id,
                            "reason": status.reason,
                        }));
                        (
                            status.delivery_state,
                            status.reason,
                            status.observing_run_id,
                            status.next_action,
                        )
                    }
                    None => (
                        "unknown",
                        "unknown",
                        None,
                        "Inspect the session transcript for outcome details.".to_owned(),
                    ),
                };
                Some(json!({
                    "result": result,
                    "attemptId": attempt_id,
                    "batchState": state,
                    "deliveryState": delivery_state,
                    "reason": reason,
                    "observingRunId": observed,
                    "nextAction": next_action,
                }))
            }
            None => None,
        };
        let turn = session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) => user.turn.as_ref(),
                _ => None,
            });
        let latest_task = session.blocks.iter().rev().find_map(|block| {
            let Block::User(user) = &**block else {
                return None;
            };
            let turn = user.turn.as_ref()?;
            let task = turn.provenance.as_ref()?.task.as_ref()?;
            if viewer != id && task.sender_session_id != viewer {
                return None;
            }
            Some(json!({
                "senderSessionId": task.sender_session_id,
                "requestId": task.request_id,
                "generation": task.generation,
                "exchangeId": task.exchange_id,
                "runId": turn.run_id,
                "state": turn.state,
            }))
        });
        let waiting =
            questions.iter().any(|q| q.from == id) && value.status != SessionStatus::Running;
        let queued: Vec<_> = session
            .queued_messages
            .iter()
            .flat_map(|q| {
                q.agent_messages
                    .iter()
                    .filter(|m| {
                        m.kind == AgentMessageKind::Task && (viewer == id || m.from == viewer)
                    })
                    .map(|m| {
                        let mut item = json!({
                            "queueId": q.id,
                            "requestId": m.request_id,
                            "from": m.from,
                        });
                        if let Some(delivery_id) = &m.delivery_id {
                            item["deliveryId"] = json!(delivery_id);
                        }
                        item
                    })
            })
            .collect();
        let current_assignment = turn
            .filter(|_| value.status == SessionStatus::Running)
            .and_then(|t| t.provenance.as_ref())
            .and_then(|p| p.task.as_ref());
        let recovery_summary = self.recovery_summary(RecoveryInput {
            value,
            viewer,
            turn,
            current_assignment,
            latest_assignment: latest_task,
            queued: &queued,
            questions: &questions,
            previous_result_ref: previous_ref,
        })?;
        Ok(json!({
            "latestAttempt": turn,
            "currentAssignment": current_assignment,
            "openQuestions": questions,
            "closedQuestions": closed_questions,
            "waitingForAnswer": waiting,
            "queuedAssignments": queued,
            "latestMaterialMessage": latest,
            "latestDelivery": latest_evidence,
            "previousResult": previous,
            "usageLimit": session.usage_limit,
            "recoverySummary": recovery_summary,
            "recovery": {
                "fallbackDisabled": session.fallback_disabled,
                "sessionFallbackModels": session.fallback_models,
                "usesMachineFallbacks": !session.fallback_disabled && session.fallback_models.is_empty(),
            },
        }))
    }

    fn recovery_summary(&self, input: RecoveryInput<'_>) -> rusqlite::Result<Value> {
        let RecoveryInput {
            value,
            viewer,
            turn,
            current_assignment,
            latest_assignment,
            queued,
            questions,
            previous_result_ref,
        } = input;
        let session = &value.session;
        let id = session.id.as_str();
        let needs_input = session_needs_input(session);
        let work = self.work_status(value, needs_input, viewer)?;
        let mut blockers = Vec::new();
        if let Some(pending) = pending_interaction(session) {
            blockers.push(json!({
                "kind": "human_input",
                "reason": pending.kind.as_str(),
                "label": pending.label,
            }));
        }
        if !session.uncertain_queue_ids.is_empty() {
            blockers.push(json!({
                "kind": "queue_paused",
                "reason": "uncertain_delivery",
                "uncertainCount": session.uncertain_queue_ids.len(),
            }));
        } else if session.queue_status == Some(QueueStatus::Paused) {
            blockers.push(json!({
                "kind": "queue_paused",
                "reason": work.reason,
            }));
        }
        if let Some(limit) = &session.usage_limit {
            blockers.push(json!({
                "kind": "usage_limit",
                "resetsAt": limit.resets_at,
                "resumeAtReset": limit.resume_at_reset,
                "accountBlock": limit.account_block,
            }));
        }
        let mut open_question_refs = Vec::with_capacity(questions.len());
        for question in questions {
            let status = self.delivery_status(question, None)?;
            let item = json!({
                "questionId": question.question_id,
                "deliveryId": question.delivery_id,
                "from": question.from,
                "to": question.to,
                "deliveryState": status.delivery_state,
                "reason": status.reason,
            });
            blockers.push(json!({
                "kind": "open_question",
                "questionId": question.question_id,
                "deliveryId": question.delivery_id,
                "from": question.from,
                "to": question.to,
            }));
            open_question_refs.push(item);
        }
        for blocked in self.blocked_deliveries(id, viewer, value.app)? {
            blockers.push(blocked);
        }
        if viewer == id {
            for child_id in self.children(id)? {
                if let Some((work_state, work_reason)) =
                    self.blocked_child_summary(&child_id, id)?
                {
                    blockers.push(json!({
                        "kind": "child",
                        "sessionId": child_id,
                        "workState": work_state,
                        "workReason": work_reason,
                    }));
                }
            }
        }
        let mut summary = json!({
            "workState": work.state,
            "workReason": work.reason,
            "nextAction": work.next_action,
            "blockers": blockers,
            "assignments": {
                "current": current_assignment,
                "latest": latest_assignment,
                "queued": queued,
            },
            "openQuestions": open_question_refs,
        });
        if let Some(previous) = previous_result_ref {
            summary["previousResultRef"] = previous;
        }
        if let Some(turn) = turn {
            summary["latestAttempt"] = json!({
                "runId": turn.run_id,
                "state": turn.state,
                "endedAt": turn.ended_at,
            });
        }
        if let Some(checkpoint) = value
            .checkpoint
            .as_ref()
            .filter(|cp| !cp.files.is_empty() || !cp.revision.is_empty())
        {
            summary["editCheckpoint"] = json!({
                "kind": "edit_undo_state",
                "revision": checkpoint.revision,
                "captureState": checkpoint.capture_state,
                "sharedTurn": checkpoint.shared_turn,
                "fileCount": checkpoint.files.len(),
            });
        }
        if viewer == id {
            let teams = self.parent_teams_summary(id)?;
            if !teams.is_empty() {
                summary["teams"] = json!(teams);
            }
        }
        Ok(summary)
    }

    fn blocked_deliveries(
        &self,
        session_id: &str,
        viewer: &str,
        app: minicode_protocol::AppId,
    ) -> rusqlite::Result<Vec<Value>> {
        let active_teammates = if viewer == session_id {
            self.active_teammates_json(session_id)?
        } else {
            "[]".to_owned()
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT delivery_id, watcher_id, target_id, messages, state, COALESCE(wake, 0), route \
             FROM agent_batches \
             WHERE (watcher_id = ?1 OR target_id = ?1) \
             AND state IN ('uncertain', 'held', 'pending', 'claimed') \
             AND ( \
               (route != 'team' AND (?1 = ?2 OR watcher_id = ?2 OR target_id = ?2)) \
               OR ( \
                 ?1 = ?2 AND route = 'team' \
                 AND EXISTS (SELECT 1 FROM json_each(?3) m \
                             WHERE m.value = CASE WHEN watcher_id = ?1 THEN target_id ELSE watcher_id END) \
               ) \
             ) \
             ORDER BY rowid DESC LIMIT 10",
        )?;
        let rows = stmt.query_map(params![session_id, viewer, &active_teammates], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, bool>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (delivery_id, watcher_id, target_id, raw, state_name, wake, route_name) = row?;
            let Some(messages) = crate::report_rows::readable(&delivery_id, &raw) else {
                continue;
            };
            let Some(message) = messages.last() else {
                continue;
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
                continue;
            }
            let status = self.delivery_status(
                message,
                Some(super::deliveries::BatchMeta { state, wake, route }),
            )?;
            if matches!(status.delivery_state, "uncertain" | "refused" | "held") {
                found.push(json!({
                    "kind": "blocked_delivery",
                    "deliveryId": delivery_id,
                    "from": message.from,
                    "to": message.to,
                    "deliveryState": status.delivery_state,
                    "reason": status.reason,
                }));
            }
        }
        Ok(found)
    }

    fn decode_messages(&self, raw: &str) -> rusqlite::Result<Vec<AgentMessage>> {
        serde_json::from_str(raw)
            .map_err(|error| decode_failed("coordination batch".to_owned(), error))
    }
}
