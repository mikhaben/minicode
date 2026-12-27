use super::*;
use minicode_protocol::sessions::Coordination;
use std::collections::HashMap;

impl<'t> AgentStore<'t> {
    pub(crate) fn claim(
        &mut self,
        watcher: &str,
        ids: &[String],
        context_run: Option<&str>,
    ) -> Result<Vec<ClaimedReport>, rusqlite::Error> {
        let mut size = minicode_transcript::agent_app::AgentTextSize::default();
        let mut claimed = Vec::new();
        let mut pending = self.conn.prepare_cached("SELECT messages FROM agent_batches WHERE delivery_id=?1 AND watcher_id=?2 AND state='pending'")?;
        for id in ids {
            let raw: Option<String> = pending
                .query_row(params![id, watcher], |r| r.get(0))
                .optional()?;
            let Some(mut messages) = raw.and_then(|raw| crate::report_rows::readable(id, &raw))
            else {
                continue;
            };
            if messages.iter().all(|message| message.delivery_id.is_none())
                && let Some(message) = messages.last_mut()
            {
                message.delivery_id = Some(id.clone());
            }
            minicode_sessions::agents::reports::refresh_attempts(self.conn, &mut messages)
                .map_err(engine_failed)?;
            let mut candidate = size.clone();
            minicode_sessions::agents::reports::add_report_capacity(&mut candidate, &messages);
            if !claimed.is_empty()
                && candidate.chars() as u64 > minicode_sessions::command::PROMPT_CHARS
            {
                break;
            }
            let taken = self.conn.prepare_cached(concat!(
                "UPDATE agent_batches SET state='claimed', messages=CASE WHEN ?3 IS NULL
                 THEN json_remove(messages,'$[0].contextRunId') ELSE json_set(messages,'$[0].contextRunId',?3) END, updated_at=",
                now_ms!()," WHERE delivery_id=?1 AND watcher_id=?2 AND state='pending'"
            ))?.execute(params![id,watcher,context_run])?;
            if taken > 0 {
                size = candidate;
                claimed.push(ClaimedReport {
                    delivery_id: id.clone(),
                    messages,
                });
            }
        }
        Ok(claimed)
    }

    pub(crate) fn unclaim(&mut self, ids: &[String]) -> Result<bool, rusqlite::Error> {
        let mut changed = false;
        for id in ids {
            changed |= self
                .conn
                .prepare_cached(concat!(
                    "UPDATE agent_batches SET state = 'pending', updated_at = ",
                    now_ms!(),
                    " WHERE delivery_id = ?1 \
                     AND state = 'claimed'"
                ))?
                .execute([id])?
                > 0;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(crate) fn returned(&mut self, ids: &[String]) -> Result<bool, rusqlite::Error> {
        let mut changed = false;
        for id in ids {
            changed |= self
                .conn
                .prepare_cached(concat!(
                    "UPDATE agent_batches SET state = 'pending', updated_at = ",
                    now_ms!(),
                    " WHERE delivery_id = ?1 AND policy = 'passive' \
                     AND state IN ('claimed', 'accepted')"
                ))?
                .execute([id])?
                > 0;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(crate) fn set_state(
        &mut self,
        ids: &[String],
        state: BatchState,
    ) -> Result<bool, rusqlite::Error> {
        let mut changed = false;
        for id in ids {
            changed |= self
                .conn
                .prepare_cached(concat!(
                    "UPDATE agent_batches SET state = ?2, updated_at = ",
                    now_ms!(),
                    " WHERE delivery_id = ?1 AND state NOT IN ('closed','answered','superseded')"
                ))?
                .execute(params![id, state.as_str()])?
                > 0;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(crate) fn deliverable(
        &self,
        watcher: &str,
        retiring: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<PendingReport>, rusqlite::Error> {
        let mut found = Vec::new();
        let mut blocked_attempts = HashSet::new();
        let mut findings: HashMap<(String, String), Vec<String>> = HashMap::new();
        for batch in self.batches(&[BatchState::Pending, BatchState::Claimed])? {
            if batch.watcher_id != watcher {
                continue;
            }
            let attempt = batch
                .report()
                .and_then(|message| Some((message.from.clone(), message.attempt_id.clone()?)));
            let finding = batch.route == Route::Linked
                && batch.kind == BatchKind::Coordination
                && batch.report().is_some_and(|message| {
                    message.kind == AgentMessageKind::Message
                        || message.coordination == Some(Coordination::Finding)
                });
            if batch.state != BatchState::Pending
                || (batch.route != Route::Deleted && retiring(&batch.target_id))
                || !self.routes(&batch)?
            {
                if finding && let Some(attempt) = attempt {
                    blocked_attempts.insert(attempt);
                }
                continue;
            }
            let prior_findings = if batch.kind == BatchKind::Outcome
                && let Some(attempt) = &attempt
            {
                if blocked_attempts.contains(attempt) {
                    continue;
                }
                findings.get(attempt).cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            let queued = batch
                .messages
                .iter()
                .any(|message| message.queue_after_turn);
            let assignment = batch.kind == BatchKind::Assignment;
            if (queued || assignment) && found.iter().any(|r: &PendingReport| !r.passive) {
                break;
            }
            if assignment {
                found.clear();
            }
            if finding && let Some(attempt) = attempt {
                findings
                    .entry(attempt)
                    .or_default()
                    .push(batch.delivery_id.clone());
            }
            found.push(PendingReport {
                queue_after_turn: queued,
                assignment,
                passive: batch.passive,
                delivery_id: batch.delivery_id,
                prior_findings,
            });
            if assignment || (queued && !batch.passive) {
                break;
            }
        }
        Ok(found)
    }

    pub(crate) fn pending_watchers(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut watchers: Vec<String> = Vec::new();
        for batch in self.batches(&[BatchState::Pending])? {
            if !watchers.contains(&batch.watcher_id) {
                watchers.push(batch.watcher_id);
            }
        }
        Ok(watchers)
    }

    pub(crate) fn refresh_attention(
        &mut self,
        target: &HostSession,
        live: Option<(&str, &PendingInteraction)>,
    ) -> Result<bool, rusqlite::Error> {
        let id = target.session.id.as_str();
        let active = live.map(|(key, _)| format!("{id}:attention:{key}"));
        let mut changed = self
            .conn
            .prepare_cached(
                "DELETE FROM agent_batches WHERE target_id = ?1 AND kind = 'attention' \
                 AND state = 'pending' AND (?2 IS NULL OR delivery_id <> ?2 || ':' || watcher_id)",
            )?
            .execute(params![id, active])?
            > 0;
        if let Some((key, pending)) = live {
            let attention = attention_message(target, key, pending);
            changed |= self.enqueue_attention(id, &attention)?;
        } else {
            changed |= self.reevaluate()?;
        }
        Ok(changed)
    }

    pub(crate) fn reevaluate(&mut self) -> Result<bool, rusqlite::Error> {
        let mut any = false;
        loop {
            let mut changed = false;
            for batch in self.batches(&[BatchState::Held, BatchState::Pending])? {
                if batch.kind != BatchKind::Outcome {
                    continue;
                }
                let state = if batch.passive || batch.interim() {
                    BatchState::Pending
                } else if batch.wake {
                    BatchState::Held
                } else if self.subtree_settled(&batch.target_id)? {
                    BatchState::Pending
                } else {
                    BatchState::Held
                };
                if state != batch.state {
                    self.conn
                        .prepare_cached(concat!(
                            "UPDATE agent_batches SET state = ?2, updated_at = ",
                            now_ms!(),
                            " WHERE delivery_id = ?1"
                        ))?
                        .execute(params![batch.delivery_id, state.as_str()])?;
                    changed = true;
                }
            }
            if !changed {
                return Ok(any);
            }
            any = true;
        }
    }

    pub(crate) fn set_watch(
        &mut self,
        watcher: &str,
        target: &str,
        creation: bool,
    ) -> Result<bool, rusqlite::Error> {
        let turn = self.latest_turn(target)?;
        let finished = turn.as_ref().filter(|turn| is_terminal(turn.state));
        let historical = match finished {
            Some(_) => self.subtree_settled(target)?,
            None => false,
        };
        let revision = SessionStore::revision(self.conn, target)
            .map_err(engine_failed)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let skip = finished
            .filter(|_| historical)
            .map(|turn| turn.anchor.clone());
        let mut changed = self
            .conn
            .prepare_cached(
                "INSERT INTO agent_watches (watcher_id, session_id, creation, revision, \
                 skip_anchor) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (watcher_id, session_id) \
                 DO UPDATE SET creation = MAX(creation, excluded.creation)",
            )?
            .execute(params![watcher, target, creation, revision as i64, skip])?
            > 0;
        if let Some(turn) = finished.filter(|_| !historical) {
            let saved = SessionStore::find(self.conn, target)
                .map_err(engine_failed)?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            let outcome = outcome_message(&saved, &turn.anchor, turn.state);
            changed |= self.enqueue_outcome(target, &outcome, &turn.anchor, false)?;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(crate) fn unwatch(&mut self, watcher: &str, target: &str) -> Result<bool, rusqlite::Error> {
        let mut changed = self
            .conn
            .prepare_cached("DELETE FROM agent_watches WHERE watcher_id = ?1 AND session_id = ?2")?
            .execute(params![watcher, target])?
            > 0;
        changed |= self
            .conn
            .prepare_cached(
                "DELETE FROM agent_batches WHERE watcher_id = ?1 AND target_id = ?2 \
                 AND route NOT IN ('linked', 'team') \
                 AND state IN ('held', 'pending', 'claimed')",
            )?
            .execute(params![watcher, target])?
            > 0;
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(crate) fn reconcile_boot(&mut self) -> Result<(), rusqlite::Error> {
        for batch in self.batches(&[BatchState::Claimed])? {
            let delivered =
                SessionStore::delivers_report(self.conn, &batch.watcher_id, &batch.delivery_id)
                    .map_err(engine_failed)?;
            let state = if delivered {
                BatchState::Accepted
            } else if batch.route == Route::Team
                && self
                    .same_active_team(&batch.watcher_id, &batch.target_id)?
                    .is_none()
            {
                BatchState::Superseded
            } else if self.conn.prepare_cached(
                "SELECT 1 FROM agent_batches a JOIN session_blocks b ON b.session_id=a.watcher_id
                 AND json_extract(b.body,'$.turn.runId')=json_extract(a.messages,'$[0].contextRunId')
                 WHERE a.delivery_id=?1 AND json_extract(b.body,'$.turn.dispatchedAt') IS NOT NULL",
            )?.exists([&batch.delivery_id])? {
                BatchState::Uncertain
            } else {
                BatchState::Pending
            };
            self.conn
                .prepare_cached(concat!(
                    "UPDATE agent_batches SET state = ?2, updated_at = ",
                    now_ms!(),
                    " WHERE delivery_id = ?1"
                ))?
                .execute(params![batch.delivery_id, state.as_str()])?;
        }
        self.conn.execute(
            "DELETE FROM agent_batches WHERE kind = 'attention' AND state IN ('pending', 'held')",
            [],
        )?;
        self.reevaluate()?;
        Ok(())
    }
}
