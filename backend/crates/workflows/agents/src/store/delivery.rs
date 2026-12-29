use super::*;
use minicode_protocol::sessions::Coordination;
use std::collections::HashMap;

fn identify(delivery_id: &str, messages: &mut [AgentMessage]) {
    if messages.iter().all(|message| message.delivery_id.is_none())
        && let Some(message) = messages.last_mut()
    {
        message.delivery_id = Some(delivery_id.to_owned());
    }
}

impl<'t> AgentStore<'t> {
    pub(crate) fn claim(
        &mut self,
        watcher: &str,
        ids: &[String],
        context_run: Option<&str>,
    ) -> Result<Vec<ClaimedReport>, rusqlite::Error> {
        let mut size = minicode_transcript::agent_app::AgentTextSize::default();
        let mut claimed: Vec<ClaimedReport> = Vec::new();
        let mut pending = self.conn.prepare_cached("SELECT messages FROM agent_batches WHERE delivery_id=?1 AND watcher_id=?2 AND state='pending'")?;
        let mut read = |id: &str| -> rusqlite::Result<Option<Vec<AgentMessage>>> {
            let raw: Option<String> = pending
                .query_row(params![id, watcher], |r| r.get(0))
                .optional()?;
            Ok(raw.and_then(|raw| crate::report_rows::readable(id, &raw)))
        };
        let mut through = None;
        let mut compact = minicode_transcript::agent_app::AgentTextSize::default();
        let mut fitting = false;
        for (index, id) in ids.iter().enumerate() {
            let Some(mut messages) = read(id)? else {
                continue;
            };
            identify(id, &mut messages);
            minicode_sessions::agents::reports::refresh_attempts(self.conn, &mut messages)
                .map_err(engine_failed)?;
            let mut candidate = size.clone();
            minicode_sessions::agents::reports::add_report_capacity(&mut candidate, &messages);
            if !claimed.is_empty()
                && minicode_sessions::agents::reports::exceeds_packet(&candidate, 0)
            {
                use minicode_sessions::agents::reports::{
                    compact_capacity, exceeds_packet, routine,
                };
                if !fitting {
                    if SessionStore::app(self.conn, watcher).map_err(engine_failed)?
                        != Some(minicode_protocol::AppId::MINICODE)
                    {
                        break;
                    }
                    for prior in &claimed {
                        compact_capacity(&mut compact, &prior.messages);
                    }
                    fitting = true;
                }
                if messages.iter().all(routine) && through.is_none_or(|last| last < index) {
                    through = None;
                    for (at, later) in ids.iter().enumerate().skip(index + 1) {
                        if read(later)?.is_some_and(|group| group.iter().any(|m| !routine(m))) {
                            through = Some(at);
                            break;
                        }
                    }
                    if through.is_none() {
                        break;
                    }
                }
                compact_capacity(&mut compact, &messages);
                if exceeds_packet(&compact, 0) {
                    break;
                }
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
                    " WHERE delivery_id = ?1 AND kind != 'assignment' \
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
        let mut route_cache = HashMap::new();
        for batch in
            self.batches_for_watcher(watcher, &[BatchState::Pending, BatchState::Claimed])?
        {
            let attempt = batch
                .report()
                .and_then(|message| Some((message.from.clone(), message.attempt_id.clone()?)));
            let finding = batch.route == Route::Linked
                && batch.kind == BatchKind::Coordination
                && batch.report().is_some_and(|message| {
                    message.kind == AgentMessageKind::Message
                        || message.coordination == Some(Coordination::Finding)
                });
            let routable = if batch.state != BatchState::Pending
                || (batch.route != Route::Deleted && retiring(&batch.target_id))
            {
                false
            } else {
                let key = (
                    batch.route,
                    batch.target_id.clone(),
                    batch.delivery_id.starts_with("blocked:")
                        || batch.delivery_id.starts_with("close:"),
                );
                match route_cache.get(&key) {
                    Some(&ok) => ok,
                    None => {
                        let ok = self.routes(&batch)?;
                        route_cache.insert(key, ok);
                        ok
                    }
                }
            };
            if !routable {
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
            let mut messages = batch.messages;
            identify(&batch.delivery_id, &mut messages);
            found.push(PendingReport {
                queue_after_turn: queued,
                assignment,
                passive: batch.passive,
                delivery_id: batch.delivery_id,
                prior_findings,
                messages,
            });
            if assignment || (queued && !batch.passive) {
                break;
            }
        }
        Ok(found)
    }

    pub(crate) fn pending_watchers(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT watcher_id FROM agent_batches WHERE state = 'pending' \
             GROUP BY watcher_id ORDER BY MIN(rowid)",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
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
            let mut settled_cache: HashMap<String, bool> = HashMap::new();
            for batch in self.outcome_batches(&[BatchState::Held, BatchState::Pending])? {
                let state = if batch.passive || batch.interim() {
                    BatchState::Pending
                } else if batch.wake {
                    BatchState::Held
                } else {
                    let settled = match settled_cache.get(&batch.target_id) {
                        Some(&settled) => settled,
                        None => {
                            let settled = self.subtree_settled(&batch.target_id)?;
                            settled_cache.insert(batch.target_id.clone(), settled);
                            settled
                        }
                    };
                    if settled {
                        BatchState::Pending
                    } else {
                        BatchState::Held
                    }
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
                return Ok(self.reconcile_closes()? || any);
            }
            any = true;
        }
    }

    pub(super) fn batches_for_watcher(
        &self,
        watcher: &str,
        states: &[BatchState],
    ) -> Result<Vec<Batch>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, delivery_id, watcher_id, target_id, anchor_id, kind, messages, state, \
             COALESCE(wake, 0), policy, route FROM agent_batches \
             WHERE watcher_id = ?1 AND state = ?2 ORDER BY rowid",
        )?;
        collect_batches(states, |state| {
            stmt.query_map(params![watcher, state.as_str()], read_batch_row)?
                .collect()
        })
    }

    pub(super) fn batches_for_target(
        &self,
        target: &str,
        states: &[BatchState],
    ) -> Result<Vec<Batch>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, delivery_id, watcher_id, target_id, anchor_id, kind, messages, state, \
             COALESCE(wake, 0), policy, route FROM agent_batches \
             WHERE target_id = ?1 AND state = ?2 ORDER BY rowid",
        )?;
        collect_batches(states, |state| {
            stmt.query_map(params![target, state.as_str()], read_batch_row)?
                .collect()
        })
    }

    fn outcome_batches(&self, states: &[BatchState]) -> Result<Vec<Batch>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, delivery_id, watcher_id, target_id, anchor_id, kind, messages, state, \
             COALESCE(wake, 0), policy, route FROM agent_batches \
             WHERE state = ?1 AND kind = 'outcome' ORDER BY rowid",
        )?;
        collect_batches(states, |state| {
            stmt.query_map([state.as_str()], read_batch_row)?.collect()
        })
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
        self.reconcile_waiting(None)?;
        self.finish_stop(None, false)?;
        Ok(())
    }
}

type RawBatchRow = (
    i64,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    bool,
    String,
    String,
);

fn read_batch_row(row: &rusqlite::Row<'_>) -> Result<RawBatchRow, rusqlite::Error> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    ))
}

fn collect_batches(
    states: &[BatchState],
    mut query: impl FnMut(BatchState) -> Result<Vec<RawBatchRow>, rusqlite::Error>,
) -> Result<Vec<Batch>, rusqlite::Error> {
    let mut found: Vec<(i64, Batch)> = Vec::new();
    for &state in states {
        for (
            order,
            delivery_id,
            watcher_id,
            target_id,
            anchor_id,
            kind,
            messages,
            state,
            wake,
            policy,
            route,
        ) in query(state)?
        {
            let Some(messages) = crate::report_rows::readable(&delivery_id, &messages) else {
                continue;
            };
            found.push((
                order,
                Batch {
                    messages,
                    delivery_id,
                    watcher_id,
                    target_id,
                    anchor_id,
                    kind: BatchKind::parse(&kind),
                    state: BatchState::parse(&state),
                    wake,
                    passive: policy == "passive",
                    route: Route::parse(&route),
                },
            ));
        }
    }
    found.sort_by_key(|(order, _)| *order);
    Ok(found.into_iter().map(|(_, batch)| batch).collect())
}
