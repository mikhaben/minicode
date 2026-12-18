use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use minicode_protocol::HarnessId;
use minicode_protocol::agent::{WatchRelation, WatchedSession, WatchedTombstone};
use minicode_protocol::sessions::{
    Actor, ActorKind, AgentAction, AgentMessage, AgentMessageKind, AgentMessageStatus, Block,
    DeliveryPolicy, HostSession, LatestTurn as TurnRecord, NoticeKind, RequestRef, SessionStatus,
    SettingChange, SettingKind, TurnState,
};
use minicode_sessions::agents::interactions::{InteractionKind, PendingInteraction};
use minicode_sessions::agents::{AgentCreation, AgentMode, CreationKind};
use minicode_sessions::errors::SessionError;
use minicode_sessions::ports::{
    ActionDetail, ActionFact, ClaimedReport, Deletion, NoticeChange, PendingReport,
};
use minicode_sessions::store::SessionStore;
use minicode_transcript::agent_app::action_name;

macro_rules! now_ms {
    () => {
        "CAST(unixepoch('subsec') * 1000 AS INTEGER)"
    };
}
pub(crate) use now_ms;

const OUTCOME_CHARS: usize = 16_000;

const ATTENTION_DETAIL_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchState {
    Uncertain,
    Held,
    Pending,
    Claimed,
    Accepted,
    Superseded,
    Unknown,
}

impl BatchState {
    fn as_str(self) -> &'static str {
        match self {
            BatchState::Held => "held",
            BatchState::Pending => "pending",
            BatchState::Claimed => "claimed",
            BatchState::Uncertain => "uncertain",
            BatchState::Accepted => "accepted",
            BatchState::Superseded => "superseded",
            BatchState::Unknown => "unknown",
        }
    }

    fn parse(name: &str) -> BatchState {
        match name {
            "held" => BatchState::Held,
            "pending" => BatchState::Pending,
            "claimed" => BatchState::Claimed,
            "uncertain" => BatchState::Uncertain,
            "accepted" => BatchState::Accepted,
            "superseded" => BatchState::Superseded,
            _ => BatchState::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchKind {
    Assignment,
    Coordination,
    Outcome,
    Attention,
    Notice,
    Unknown,
}

impl BatchKind {
    fn as_str(self) -> &'static str {
        match self {
            BatchKind::Outcome => "outcome",
            BatchKind::Assignment => "assignment",
            BatchKind::Coordination => "coordination",
            BatchKind::Attention => "attention",
            BatchKind::Notice => "notice",
            BatchKind::Unknown => "unknown",
        }
    }

    fn parse(name: &str) -> BatchKind {
        match name {
            "outcome" => BatchKind::Outcome,
            "assignment" => BatchKind::Assignment,
            "coordination" => BatchKind::Coordination,
            "attention" => BatchKind::Attention,
            "notice" => BatchKind::Notice,
            _ => BatchKind::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Linked,
    Watch,
    Deleted,
    Native,
}

impl Route {
    fn as_str(self) -> &'static str {
        match self {
            Route::Watch => "watch",
            Route::Linked => "linked",
            Route::Deleted => "deleted",
            Route::Native => "native",
        }
    }

    fn parse(name: &str) -> Route {
        match name {
            "deleted" => Route::Deleted,
            "linked" => Route::Linked,
            "native" => Route::Native,
            _ => Route::Watch,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Batch {
    pub delivery_id: String,
    pub watcher_id: String,
    pub target_id: String,
    pub anchor_id: Option<String>,
    pub kind: BatchKind,
    pub messages: Vec<AgentMessage>,
    pub state: BatchState,
    pub wake: bool,
    pub passive: bool,
    pub route: Route,
}

impl Batch {
    fn report(&self) -> Option<&AgentMessage> {
        self.messages.last()
    }

    fn interim(&self) -> bool {
        self.report().is_some_and(|message| message.interim)
    }
}

struct ReportBatch<'a> {
    delivery_id: &'a str,
    watcher: &'a str,
    target: &'a str,
    anchor: Option<&'a str>,
    kind: BatchKind,
    messages: &'a [AgentMessage],
    state: BatchState,
    wake: bool,
    route: Route,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Watch {
    pub watcher_id: String,
    pub session_id: String,
    pub skip_anchor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LatestTurn {
    pub anchor: String,
    pub state: TurnState,
}

pub(crate) fn is_terminal(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Settled | TurnState::Failed | TurnState::Stopped | TurnState::Interrupted
    )
}

fn engine_failed(error: SessionError) -> rusqlite::Error {
    match error {
        SessionError::Store(minicode_platform::store::StoreError::Sqlite(error)) => error,
        error => rusqlite::Error::ToSqlConversionFailure(Box::new(error)),
    }
}

fn decode_failed(what: String, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(format!("{what}: {error}").into())
}

pub(crate) struct AgentStore<'t> {
    conn: &'t Connection,
}

impl<'t> AgentStore<'t> {
    pub(crate) fn new(conn: &'t Connection) -> AgentStore<'t> {
        AgentStore { conn }
    }

    pub(crate) fn creation(&self, id: &str) -> Result<Option<AgentCreation>, rusqlite::Error> {
        let row = self
            .conn
            .prepare_cached(
                "SELECT creator_id, creator_harness, parent_id, kind, depth, may_orchestrate, \
                 reports_at_creation FROM agent_creations WHERE session_id = ?1",
            )?
            .query_row([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, bool>(6)?,
                ))
            })
            .optional()?;
        let Some((creator, harness, parent, kind, depth, may_orchestrate, reports)) = row else {
            return Ok(None);
        };
        let kind = match kind.as_str() {
            "attached" => CreationKind::Attached,
            "tab" => CreationKind::Tab,
            _ => return Ok(None),
        };
        let Ok(creator_harness) = harness.parse::<HarnessId>() else {
            return Ok(None);
        };
        Ok(Some(AgentCreation {
            session_id: id.to_owned(),
            creator_id: creator,
            creator_harness,
            parent_id: parent,
            kind,
            depth: u32::try_from(depth).unwrap_or(u32::MAX),
            may_orchestrate,
            reports_at_creation: reports,
        }))
    }

    pub(crate) fn record_creation(
        &mut self,
        creation: &AgentCreation,
    ) -> Result<(), rusqlite::Error> {
        let kind = match creation.kind {
            CreationKind::Attached => "attached",
            CreationKind::Tab => "tab",
        };
        self.conn
            .prepare_cached(
                "INSERT INTO agent_creations (session_id, creator_id, creator_harness, parent_id, \
                 kind, depth, may_orchestrate, reports_at_creation) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                creation.session_id,
                creation.creator_id,
                creation.creator_harness.as_str(),
                creation.parent_id,
                kind,
                i64::from(creation.depth),
                creation.may_orchestrate,
                creation.reports_at_creation
            ])?;
        if creation.reports_at_creation {
            self.set_watch(&creation.creator_id, &creation.session_id, true)?;
        }
        Ok(())
    }

    pub(crate) fn children(&self, id: &str) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id FROM agent_creations WHERE parent_id = ?1 AND kind = 'attached' \
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map([id], |row| row.get(0))?;
        rows.collect()
    }

    pub(crate) fn attached(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT session_id FROM agent_creations WHERE kind = 'attached'")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    pub(crate) fn is_attached(&self, id: &str) -> Result<bool, rusqlite::Error> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT 1 FROM agent_creations WHERE session_id = ?1 AND kind = 'attached'",
            )?
            .query_row([id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub(crate) fn parent(&self, id: &str) -> Result<Option<String>, rusqlite::Error> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT parent_id FROM agent_creations WHERE session_id = ?1 AND kind = 'attached'",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?
            .flatten())
    }

    pub(crate) fn failed_turns(&self, id: Option<&str>) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.session_id FROM agent_creations AS c JOIN sessions AS s \
             ON s.id = c.session_id \
             WHERE c.kind = 'attached' AND s.archived = 0 AND s.turn_state = 'failed' \
             AND s.turn_run_id IS NOT NULL AND (?1 IS NULL OR c.session_id = ?1)",
        )?;
        let rows = stmt.query_map([id], |row| row.get(0))?;
        rows.collect()
    }
}

impl<'t> AgentStore<'t> {
    pub(crate) fn watching(&self, id: &str) -> Result<Vec<WatchedSession>, rusqlite::Error> {
        let watched: HashSet<String> = self
            .watched_by(id)?
            .into_iter()
            .map(|watch| watch.session_id)
            .collect();
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, kind FROM agent_creations WHERE creator_id = ?1 ORDER BY rowid",
        )?;
        let created = stmt
            .query_map([id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut sessions: Vec<WatchedSession> = created
            .into_iter()
            .map(|(session_id, kind)| WatchedSession {
                relation: match kind.as_str() {
                    "attached" => WatchRelation::Child,
                    "tab" => WatchRelation::Started,
                    _ => WatchRelation::Unknown,
                },
                reports: watched.contains(&session_id),
                session_id,
                row: None,
                tombstone: None,
            })
            .collect();
        let mut others: Vec<String> = watched
            .into_iter()
            .filter(|target| !sessions.iter().any(|known| known.session_id == *target))
            .collect();
        others.sort();
        sessions.extend(others.into_iter().map(|session_id| WatchedSession {
            session_id,
            relation: WatchRelation::Watched,
            reports: true,
            row: None,
            tombstone: None,
        }));
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM sessions WHERE archived = 1 AND id IN \
             (SELECT session_id FROM agent_creations WHERE creator_id = ?1 \
             UNION SELECT session_id FROM agent_watches WHERE watcher_id = ?1)",
        )?;
        let archived = stmt
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        sessions.retain(|entry| !archived.contains(&entry.session_id));
        let mut stmt = self.conn.prepare_cached(
            "SELECT subject_id, relation, title, deleted_at, deleted_by, affected, created_at, \
             mascot, harness FROM agent_subject_history WHERE watcher_id = ?1 \
             ORDER BY deleted_at, subject_id",
        )?;
        let deleted = stmt
            .query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, u32>(5)?,
                    (
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                    ),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (session_id, relation, title, deleted_at, deleted_by, affected, placed) in deleted {
            let (created_at, mascot, harness) = placed;
            let deleted_by = serde_json::from_str(&deleted_by).map_err(|error| {
                decode_failed(format!("who deleted session {session_id}"), error)
            })?;
            sessions.push(WatchedSession {
                relation: match relation.as_str() {
                    "child" => WatchRelation::Child,
                    "started" => WatchRelation::Started,
                    "watched" => WatchRelation::Watched,
                    _ => WatchRelation::Unknown,
                },
                session_id,
                reports: false,
                row: None,
                tombstone: Some(WatchedTombstone {
                    title,
                    created_at: Some(created_at),
                    mascot,
                    harness: harness.and_then(|harness| harness.parse().ok()),
                    deleted_at,
                    deleted_by,
                    affected,
                }),
            });
        }
        Ok(sessions)
    }

    pub(crate) fn deleting(
        &mut self,
        members: &[String],
        deletion: &Deletion,
    ) -> Result<bool, rusqlite::Error> {
        let gone: HashSet<&str> = members.iter().map(String::as_str).collect();
        let deleted_by = serde_json::to_string(&deletion.actor)
            .map_err(|error| decode_failed("who deleted a session".to_owned(), error))?;
        let mut changed = false;
        for member in members {
            changed |= self.close_deleted_questions(member)? > 0;
            changed |= self
                .conn
                .prepare_cached(
                    "DELETE FROM agent_batches WHERE target_id = ?1 AND kind = 'attention' \
                     AND state IN ('held', 'pending', 'claimed')",
                )?
                .execute([member])?
                > 0;
        }
        for member in members {
            let (title, created_at, mascot, harness): (String, i64, Option<String>, String) = self
                .conn
                .prepare_cached(
                    "SELECT title, created_at, COALESCE( \
                     (SELECT value FROM session_attributes WHERE session_id = s.id \
                     AND namespace = 'app:' || s.app AND key = 'mascot' AND kind = 'string'), \
                     (SELECT value FROM session_attributes WHERE session_id = s.id \
                     AND namespace = 'module:agents' AND key = 'mascot' AND kind = 'string')), \
                     harness FROM sessions s WHERE id = ?1",
                )?
                .query_row([member], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .optional()?
                .unwrap_or_default();
            let affected = self
                .descendants(member)?
                .iter()
                .filter(|below| gone.contains(below.as_str()))
                .count();
            let affected = u32::try_from(affected).unwrap_or(u32::MAX);
            let creation = self.creation(member)?;
            for watch in self.watches_of(member)? {
                let watcher = watch.watcher_id.as_str();
                if gone.contains(watcher) {
                    continue;
                }
                let relation = match &creation {
                    Some(creation) if creation.parent_id.as_deref() == Some(watcher) => "child",
                    Some(creation)
                        if creation.kind == CreationKind::Tab && creation.creator_id == watcher =>
                    {
                        "started"
                    }
                    _ => "watched",
                };
                self.conn
                    .prepare_cached(concat!(
                        "INSERT OR REPLACE INTO agent_subject_history (watcher_id, subject_id, \
                         title, relation, operation_id, deleted_by, deleted_at, affected, \
                         created_at, mascot, harness) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ",
                        now_ms!(),
                        ", ?7, ?8, ?9, ?10)"
                    ))?
                    .execute(params![
                        watcher,
                        member,
                        title,
                        relation,
                        deletion.operation,
                        deleted_by,
                        affected,
                        created_at,
                        mascot,
                        harness
                    ])?;
                let mut captured = Vec::new();
                changed |= self.retain_findings(member, watcher)? > 0;
                let open = [BatchState::Held, BatchState::Pending, BatchState::Claimed];
                for batch in self.batches(&open)? {
                    if batch.watcher_id != watcher
                        || batch.target_id != *member
                        || !matches!(batch.kind, BatchKind::Outcome | BatchKind::Notice)
                    {
                        continue;
                    }
                    for mut message in batch.messages {
                        message.historical = true;
                        message.policy = Some(DeliveryPolicy::Passive);
                        if message.kind == AgentMessageKind::Outcome {
                            message.body = format!(
                                "History from deleted session {member}: it reported this before \
                                 its deletion, and it wasn't delivered here until now. It is \
                                 retained history, not newly finished work.\n\n{}",
                                message.body
                            );
                        }
                        captured.push(message);
                    }
                    self.set_one(&batch.delivery_id, BatchState::Superseded)?;
                }
                let delivery_id = format!("{member}:deleted:{watcher}");
                let mut messages = vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Notice,
                    from: member.clone(),
                    to: watcher.to_owned(),
                    delivery_id: Some(delivery_id.clone()),
                    body: tombstone_notice(member, &deletion.actor, affected, !captured.is_empty()),
                    origin: Some(deletion.actor.clone()),
                    policy: Some(DeliveryPolicy::Passive),
                    action: Some(AgentAction::Delete),
                    affected: Some(affected),
                    ..AgentMessage::default()
                }];
                messages.extend(captured);
                changed |= self.insert(ReportBatch {
                    delivery_id: &delivery_id,
                    watcher,
                    target: member,
                    anchor: None,
                    kind: BatchKind::Notice,
                    messages: &messages,
                    state: BatchState::Pending,
                    wake: false,
                    route: Route::Deleted,
                })?;
            }
        }
        Ok(changed)
    }

    pub(crate) fn on_session_saved(
        &mut self,
        saved: &HostSession,
        previous_anchor: Option<&str>,
        turn: Option<&LatestTurn>,
        wake: bool,
    ) -> Result<bool, rusqlite::Error> {
        let id = saved.session.id.as_str();
        let mut changed = false;
        if let Some(turn) = turn {
            if previous_anchor != Some(turn.anchor.as_str()) {
                changed |= self.displace(saved, &turn.anchor)?;
            }
            if let Some(outcome) = crate::run_sessions::reported_outcome(saved, turn) {
                changed |= self.enqueue_outcome(id, &outcome, &turn.anchor, wake)?;
            }
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    fn displace(&mut self, saved: &HostSession, anchor: &str) -> Result<bool, rusqlite::Error> {
        let id = saved.session.id.as_str();
        let continuing = exchange_of(saved, anchor);
        let starter = turn_record(saved, anchor)
            .and_then(|turn| turn.provenance.as_ref())
            .map(|provenance| provenance.initiated_by.clone());
        let mut changed = false;
        for batch in self.batches(&[BatchState::Held, BatchState::Pending])? {
            if batch.kind != BatchKind::Outcome
                || batch.target_id != id
                || batch.anchor_id.as_deref() == Some(anchor)
            {
                continue;
            }
            let reported = batch
                .anchor_id
                .as_deref()
                .and_then(|reported| exchange_of(saved, reported));
            if continuing.is_some() && reported == continuing {
                if batch.report().is_some_and(|m| m.quota.is_some()) {
                    let mut messages = batch.messages;
                    if let Some(report) = messages.last_mut() {
                        report.policy = Some(DeliveryPolicy::Passive);
                    }
                    let encoded = serde_json::to_string(&messages)
                        .map_err(|error| decode_failed(batch.delivery_id.clone(), error))?;
                    changed |= self.conn.prepare_cached("UPDATE agent_batches SET messages = ?2, policy = 'passive', state = 'pending', wake = 0 WHERE delivery_id = ?1")?.execute(params![batch.delivery_id,encoded])? > 0;
                } else {
                    changed |= self.set_one(&batch.delivery_id, BatchState::Superseded)?;
                }
            } else if batch.state == BatchState::Held && !batch.interim() {
                changed |= self.release_interim(&batch, starter.as_ref())?;
            }
        }
        Ok(changed)
    }

    fn release_interim(
        &mut self,
        batch: &Batch,
        starter: Option<&Actor>,
    ) -> Result<bool, rusqlite::Error> {
        let mut messages = batch.messages.clone();
        let snapshot = messages.last_mut().filter(|m| m.automation.is_none());
        if let Some(outcome) = snapshot {
            outcome.interim = true;
            outcome.body = interim_body(
                &outcome.from,
                outcome.request_id.as_deref(),
                starter,
                &outcome.body,
            );
        }
        let encoded = serde_json::to_string(&messages)
            .map_err(|error| decode_failed(format!("report {}", batch.delivery_id), error))?;
        self.conn
            .prepare_cached(concat!(
                "UPDATE agent_batches SET messages = ?2, wake = 0, state = 'pending', \
                 updated_at = ",
                now_ms!(),
                " WHERE delivery_id = ?1"
            ))?
            .execute(params![batch.delivery_id, encoded])?;
        Ok(true)
    }

    fn set_one(&mut self, id: &str, state: BatchState) -> Result<bool, rusqlite::Error> {
        Ok(self
            .conn
            .prepare_cached(concat!(
                "UPDATE agent_batches SET state = ?2, updated_at = ",
                now_ms!(),
                " WHERE delivery_id = ?1"
            ))?
            .execute(params![id, state.as_str()])?
            > 0)
    }

    pub(crate) fn wake_ended(&mut self, id: Option<&str>) -> Result<bool, rusqlite::Error> {
        let cleared = self
            .conn
            .prepare_cached(concat!(
                "UPDATE agent_batches SET wake = 0, updated_at = ",
                now_ms!(),
                " WHERE wake = 1 AND (?1 IS NULL OR target_id = ?1)"
            ))?
            .execute([id])?
            > 0;
        Ok(self.reevaluate()? || cleared)
    }

    pub(crate) fn reported_latest(&self, id: &str) -> Result<bool, rusqlite::Error> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT 1 FROM agent_batches JOIN sessions ON sessions.id = agent_batches.target_id \
                 WHERE agent_batches.target_id = ?1 AND agent_batches.kind = 'outcome' \
                 AND agent_batches.state = 'accepted' \
                 AND agent_batches.anchor_id = sessions.turn_block_id LIMIT 1",
            )?
            .query_row([id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub(crate) fn latest_turn(&self, id: &str) -> Result<Option<LatestTurn>, rusqlite::Error> {
        Ok(SessionStore::latest_turn_row(self.conn, id)
            .map_err(engine_failed)?
            .map(|(anchor, state)| LatestTurn { anchor, state }))
    }

    fn mode(&self, id: &str) -> Result<Option<AgentMode>, rusqlite::Error> {
        Ok(SessionStore::agent_mode(self.conn, id)
            .map_err(engine_failed)?
            .and_then(AgentMode::of))
    }
}

impl<'t> AgentStore<'t> {
    pub(crate) fn can_deliver(&self, watcher: &str, target: &str) -> Result<bool, rusqlite::Error> {
        let same_app = self
            .conn
            .prepare_cached(
                "SELECT 1 FROM sessions w JOIN sessions t ON t.app = w.app \
                 WHERE w.id = ?1 AND t.id = ?2",
            )?
            .exists(params![watcher, target])?;
        if !same_app {
            return Ok(false);
        }
        Ok(match self.mode(watcher)? {
            Some(AgentMode::Operator) => true,
            Some(AgentMode::Orchestrate) => self
                .creation(target)?
                .and_then(|creation| creation.parent_id)
                .is_some_and(|parent| parent == watcher),
            Some(AgentMode::Own) | None => false,
        })
    }

    fn routes(&self, batch: &Batch) -> Result<bool, rusqlite::Error> {
        match batch.route {
            Route::Linked => self.linked_delivery_ready(&batch.watcher_id, &batch.target_id),
            Route::Watch => self.can_deliver(&batch.watcher_id, &batch.target_id),
            Route::Native => Ok(batch.watcher_id == batch.target_id),
            Route::Deleted => Ok(matches!(
                self.mode(&batch.watcher_id)?,
                Some(AgentMode::Operator | AgentMode::Orchestrate)
            ) && self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM agent_subject_history WHERE watcher_id = ?1 AND subject_id = ?2",
                )?
                .exists(params![batch.watcher_id, batch.target_id])?),
        }
    }

    fn descendants(&self, id: &str) -> Result<Vec<String>, rusqlite::Error> {
        let mut seen = HashSet::from([id.to_owned()]);
        let mut found = Vec::new();
        let mut stack = self.children(id)?;
        while let Some(child) = stack.pop() {
            if !seen.insert(child.clone()) {
                continue;
            }
            stack.extend(self.children(&child)?);
            found.push(child);
        }
        Ok(found)
    }

    pub(crate) fn subtree_settled(&self, id: &str) -> Result<bool, rusqlite::Error> {
        let mut descendants = self.descendants(id)?;
        let mut live = Vec::with_capacity(descendants.len());
        for descendant in descendants.drain(..) {
            if !self.archived(&descendant)? {
                live.push(descendant);
            }
        }
        let descendants = live;
        if SessionStore::any_working(self.conn, &descendants).map_err(engine_failed)? {
            return Ok(false);
        }
        for child in &descendants {
            let Some(turn) = self.latest_turn(child)? else {
                continue;
            };
            if matches!(turn.state, TurnState::Submitted | TurnState::Running) {
                return Ok(false);
            }
            if !is_terminal(turn.state) {
                continue;
            }
            let watches = self.watches_of(child)?;
            let mut watchers: Vec<String> = watches
                .iter()
                .map(|watch| watch.watcher_id.clone())
                .collect();
            if let Some(parent) = self.creation(child)?.and_then(|c| c.parent_id) {
                watchers.push(parent);
            }
            for watcher in watchers {
                let skipped = watches.iter().any(|watch| {
                    watch.watcher_id == watcher
                        && watch.skip_anchor.as_deref() == Some(turn.anchor.as_str())
                });
                if !skipped && !self.reported(child, &watcher, &turn.anchor)? {
                    return Ok(false);
                }
            }
        }
        let mut subtree: HashSet<String> = descendants.into_iter().collect();
        subtree.insert(id.to_owned());
        let mut queued_reports = self.conn.prepare_cached(
            "SELECT 1 FROM sessions AS s, \
             json_each(s.body, '$.session.queuedMessages') AS q, \
             json_each(q.value, '$.agentMessages') AS m \
             WHERE s.id = ?1 AND json_extract(m.value, '$.deliveryId') IS NOT NULL \
             AND COALESCE(json_extract(m.value, '$.policy'), 'wake') != 'passive'",
        )?;
        for watcher in &subtree {
            if queued_reports.exists([watcher])? {
                return Ok(false);
            }
        }
        for batch in self.batches(&[BatchState::Pending, BatchState::Claimed])? {
            if subtree.contains(&batch.watcher_id) && !batch.passive && self.routes(&batch)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn archived(&self, id: &str) -> Result<bool, rusqlite::Error> {
        self.conn
            .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 AND archived = 1")?
            .exists([id])
    }

    pub(crate) fn archive_changed(
        &mut self,
        id: &str,
        archived: bool,
    ) -> Result<(), rusqlite::Error> {
        if archived {
            self.conn
                .prepare_cached(
                    "UPDATE agent_batches SET state = 'superseded' WHERE route = 'linked'
                 AND (watcher_id = ?1 OR target_id = ?1) AND (state IN ('held','pending','claimed')
                 OR json_extract(messages, '$[0].coordination') = 'question')",
                )?
                .execute([id])?;
            self.conn
                .prepare_cached(
                    "DELETE FROM agent_watches WHERE watcher_id = ?1 OR session_id = ?1",
                )?
                .execute([id])?;
            self.conn
                .prepare_cached(
                    "DELETE FROM agent_batches WHERE state IN ('held', 'pending', 'claimed') \
                     AND NOT (route = 'native' AND delivery_id GLOB 'sticky:*') \
                     AND (watcher_id = ?1 OR (target_id = ?1 AND kind <> 'notice'))",
                )?
                .execute([id])?;
        } else {
            let parent = self.creation(id)?.and_then(|creation| creation.parent_id);
            if let Some(parent) = parent
                && !self.archived(&parent)?
            {
                self.set_watch(&parent, id, true)?;
            }
            for child in self.children(id)? {
                if !self.archived(&child)? {
                    self.set_watch(id, &child, true)?;
                }
            }
        }
        self.reevaluate()?;
        Ok(())
    }

    fn reported(&self, target: &str, watcher: &str, anchor: &str) -> Result<bool, rusqlite::Error> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM agent_batches WHERE target_id = ?1 AND watcher_id = ?2 \
                 AND kind = 'outcome' AND anchor_id = ?3",
            )?
            .exists(params![target, watcher, anchor])
    }

    pub(crate) fn work_state(
        &self,
        value: &HostSession,
        needs_input: bool,
    ) -> Result<&'static str, rusqlite::Error> {
        let session = &value.session;
        if value.status == SessionStatus::Running
            || (session.background_agents > 0 && !session.background_tasks.is_empty())
            || session
                .sending
                .iter()
                .any(|message| message.refused.is_none())
            || needs_input
        {
            return Ok("working");
        }
        Ok(if !self.subtree_settled(&session.id)? {
            "waiting_for_children"
        } else if !session.background_tasks.is_empty() {
            "background"
        } else {
            "idle"
        })
    }

    fn batches(&self, states: &[BatchState]) -> Result<Vec<Batch>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, delivery_id, watcher_id, target_id, anchor_id, kind, messages, state, \
             COALESCE(wake, 0), policy, route FROM agent_batches WHERE state = ?1 ORDER BY rowid",
        )?;
        let mut found: Vec<(i64, Batch)> = Vec::new();
        for state in states {
            let rows = stmt.query_map([state.as_str()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, bool>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                ))
            })?;
            for row in rows {
                let (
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
                ) = row?;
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

    fn watches_of(&self, id: &str) -> Result<Vec<Watch>, rusqlite::Error> {
        self.watches(
            "SELECT watcher_id, session_id, skip_anchor FROM agent_watches WHERE session_id = ?1",
            id,
        )
    }

    pub(crate) fn watched_by(&self, id: &str) -> Result<Vec<Watch>, rusqlite::Error> {
        self.watches(
            "SELECT watcher_id, session_id, skip_anchor FROM agent_watches WHERE watcher_id = ?1",
            id,
        )
    }

    fn watches(&self, sql: &str, id: &str) -> Result<Vec<Watch>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map([id], |row| {
            Ok(Watch {
                watcher_id: row.get(0)?,
                session_id: row.get(1)?,
                skip_anchor: row.get(2)?,
            })
        })?;
        rows.collect()
    }
}

mod coordination;
mod inspection;
mod reports;

mod delivery;

mod messages;
pub(crate) use messages::*;

mod session_notes;
pub(crate) use session_notes::{ChangedNote, NewSessionNote};

#[cfg(test)]
mod tests;
