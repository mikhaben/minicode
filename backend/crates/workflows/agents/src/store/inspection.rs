use super::*;
use serde_json::{Value, json};

impl AgentStore<'_> {
    pub(crate) fn inspection(&self, value: &HostSession, viewer: &str) -> rusqlite::Result<Value> {
        let session = &value.session;
        let id = session.id.as_str();
        let mut open = self.conn.prepare_cached(
            "SELECT q.messages FROM agent_batches q WHERE (q.watcher_id = ?1 OR q.target_id = ?1)
             AND (?1 = ?2 OR q.watcher_id = ?2 OR q.target_id = ?2)
             AND q.kind = 'coordination' AND q.state NOT IN ('superseded','closed','answered')
             AND json_extract(q.messages, '$[0].coordination') = 'question'
             AND NOT EXISTS (SELECT 1 FROM agent_batches a WHERE a.delivery_id = 'answer:' || q.delivery_id)
             ORDER BY q.rowid")?;
        let mut questions = Vec::new();
        for row in open.query_map(params![id, viewer], |r| r.get::<_, String>(0))? {
            questions.extend(self.decode_messages(&row?)?);
        }
        let mut closed = self.conn.prepare_cached(
            "SELECT delivery_id,json_extract(messages,'$[0].from'),json_extract(messages,'$[0].to')
             FROM agent_batches WHERE watcher_id=?1 AND state='closed'
             AND (?1=?2 OR target_id=?2) ORDER BY rowid",
        )?;
        let closed_questions = closed
            .query_map(params![id, viewer], |r| {
                Ok(json!({
                    "questionId":r.get::<_,String>(0)?, "from":r.get::<_,String>(1)?,
                    "to":r.get::<_,String>(2)?, "reason":"participantDeleted",
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let latest = self
            .conn
            .prepare_cached(
                "SELECT created_at, messages FROM agent_batches WHERE (watcher_id = ?1 OR target_id = ?1)
             AND (?1 = ?2 OR watcher_id = ?2 OR target_id = ?2)
             AND kind IN ('coordination','assignment') ORDER BY rowid DESC LIMIT 1",
            )?
            .query_row(params![id, viewer], |r| Ok((r.get::<_, Option<i64>>(0)?,r.get::<_, String>(1)?)))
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
                let (state, observed) = self.delivery_evidence(message)?;
                let answered = match message.question_id.as_deref() {
                    Some(id) => self.exists(&format!("answer:{id}"))?,
                    None => false,
                };
                Some(json!({"answered":answered,"deliveryState":state,"observingRunId":observed}))
            }
            None => None,
        };
        let previous = self.conn.prepare_cached(
            "SELECT anchor_id, state, messages FROM agent_batches
             WHERE target_id = ?1 AND (?1 = ?2 OR watcher_id = ?2) AND kind = 'outcome' ORDER BY rowid DESC LIMIT 1")?
            .query_row(params![id,viewer], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        let previous = match previous {
            Some((anchor, state, raw)) => {
                let result = self.decode_messages(&raw)?.pop();
                let (delivery_state, observed) = match &result {
                    Some(message) => self.delivery_evidence(message)?,
                    None => ("unknown", None),
                };
                let turn = turn_record(value, &anchor);
                Some(
                    json!({"result":result,"attemptId":turn.map(|t| &t.run_id),"batchState":state,
                    "deliveryState":delivery_state,
                    "observingRunId":observed}),
                )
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
                    .map(|m| json!({"queueId":q.id,"requestId":m.request_id,"from":m.from}))
            })
            .collect();
        Ok(
            json!({"latestAttempt":turn,"currentAssignment":turn.filter(|_| value.status == SessionStatus::Running)
            .and_then(|t| t.provenance.as_ref()).and_then(|p| p.task.as_ref()),"openQuestions":questions,"closedQuestions":closed_questions,
            "waitingForAnswer":waiting,"queuedAssignments":queued,"latestMaterialMessage":latest,"latestDelivery":latest_evidence,"previousResult":previous,"usageLimit":session.usage_limit,
            "recovery":{"fallbackDisabled":session.fallback_disabled,"sessionFallbackModels":session.fallback_models,"usesMachineFallbacks":!session.fallback_disabled && session.fallback_models.is_empty()}}),
        )
    }

    fn decode_messages(&self, raw: &str) -> rusqlite::Result<Vec<AgentMessage>> {
        serde_json::from_str(raw)
            .map_err(|error| decode_failed("coordination batch".to_owned(), error))
    }

    fn delivery_evidence(
        &self,
        message: &AgentMessage,
    ) -> rusqlite::Result<(&'static str, Option<String>)> {
        let keys = params![
            message.to,
            message.delivery_id,
            message.from,
            message.request_id
        ];
        let observed = self.conn.prepare_cached(
            "SELECT COALESCE(json_extract(b.body, '$.acceptedAt'), json_extract(b.body, '$.turn.acceptedAt')) IS NOT NULL,
                    COALESCE(json_extract(b.body, '$.dispatchedAt'), json_extract(b.body, '$.turn.dispatchedAt')) IS NOT NULL,
                    (SELECT json_extract(t.body, '$.turn.runId') FROM session_blocks t
                     WHERE t.session_id=b.session_id AND t.ord<=b.ord AND json_type(t.body, '$.turn')='object'
                     ORDER BY t.ord DESC LIMIT 1)
             FROM session_blocks b, json_each(b.body, '$.agentMessages') m WHERE b.session_id=?1
             AND (json_extract(m.value, '$.deliveryId')=?2 OR (?2 IS NULL AND json_extract(m.value, '$.from')=?3 AND json_extract(m.value, '$.requestId')=?4))
             ORDER BY b.ord DESC LIMIT 1")?.query_row(keys, |r| Ok((r.get::<_,bool>(0)?, r.get::<_,bool>(1)?, r.get::<_,Option<String>>(2)?))).optional()?;
        match observed {
            Some((true, _, run)) => return Ok(("harnessAccepted", run)),
            Some((false, true, _)) => return Ok(("uncertain", None)),
            _ => {}
        }
        let uncertain = self.conn.prepare_cached(
            "SELECT 1 FROM agent_batches WHERE delivery_id=?2 AND watcher_id=?1 AND state='uncertain'
             UNION ALL SELECT 1 FROM sessions s, json_each(s.body, '$.session.queuedMessages') q,
             json_each(q.value, '$.agentMessages') m, json_each(s.body, '$.session.uncertainQueueIds') u
             WHERE s.id=?1 AND u.value=json_extract(q.value, '$.id')
             AND (json_extract(m.value, '$.deliveryId')=?2 OR (?2 IS NULL AND json_extract(m.value, '$.from')=?3 AND json_extract(m.value, '$.requestId')=?4))")?.exists(keys)?;
        Ok((if uncertain { "uncertain" } else { "stored" }, None))
    }
}
