use super::status::ChildrenStatus;
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prerequisite {
    pub session_id: String,
    request_id: String,
    result: Option<Completion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_request: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Completion {
    Done(Box<AgentMessage>),
    Blocked,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    bound: Vec<Prerequisite>,
    blocked_on: Option<String>,
    direct: Option<String>,
}

pub(crate) struct Assignment {
    pub task: AgentMessage,
    pub delivery: String,
    waiting: Waiting,
}

impl Assignment {
    pub(crate) fn sessions(&self) -> Vec<&str> {
        self.waiting
            .bound
            .iter()
            .map(|reference| reference.session_id.as_str())
            .collect()
    }

    pub(crate) fn packet(&self) -> Vec<AgentMessage> {
        let mut messages: Vec<_> = self
            .waiting
            .bound
            .iter()
            .filter_map(|reference| {
                let Completion::Done(report) = reference.result.as_ref()? else {
                    return None;
                };
                Some(AgentMessage {
                    to: self.task.to.clone(),
                    delivery_id: None,
                    policy: Some(DeliveryPolicy::Passive),
                    exchange_id: None,
                    ..*report.clone()
                })
            })
            .collect();
        messages.push(self.task.clone());
        messages
    }

    fn ready(&self) -> bool {
        self.waiting
            .bound
            .iter()
            .all(|reference| matches!(reference.result, Some(Completion::Done(_))))
    }

    fn decode(delivery: String, raw: String) -> rusqlite::Result<Self> {
        let decode = |e| decode_failed(delivery.clone(), e);
        let mut messages: Vec<AgentMessage> = serde_json::from_str(&raw).map_err(decode)?;
        let value: Value = serde_json::from_str(&raw).map_err(decode)?;
        let waiting = serde_json::from_value(value[0]["waiting"].clone()).map_err(decode)?;
        Ok(Self {
            delivery,
            task: messages.pop().ok_or(rusqlite::Error::InvalidQuery)?,
            waiting,
        })
    }
}

impl Prerequisite {
    pub(crate) fn blocked(&self) -> bool {
        matches!(self.result, Some(Completion::Blocked))
    }
}

impl AgentStore<'_> {
    pub(crate) fn bind(&self, owner: &str, id: &str) -> rusqlite::Result<Option<Prerequisite>> {
        if self.parent(id)?.as_deref() != Some(owner) || !self.attached_pair(owner, id)? {
            return Ok(None);
        }
        let admitted:Option<(String,i64)> = self.conn.prepare_cached(
            "SELECT json_extract(messages,'$[#-1].requestId'),coalesce(created_at,0) FROM agent_batches
             WHERE watcher_id=?1 AND target_id=?2 AND kind IN ('assignment','coordination')
             AND json_valid(messages) AND json_extract(messages,'$[#-1].kind')='task'
             AND json_extract(messages,'$[#-1].requestId') IS NOT NULL ORDER BY rowid DESC LIMIT 1"
        )?.query_row(params![id,owner],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some(value) = SessionStore::find(self.conn, id).map_err(engine_failed)? else {
            return Ok(None);
        };
        let direct = value.session.blocks.iter().rev().find_map(|block| {
            let Block::User(user) = &**block else {
                return None;
            };
            let task = user.agent_messages.iter().find(|m| {
                m.from == owner && m.kind == AgentMessageKind::Task && m.delivery_id.is_none()
            })?;
            Some((
                task.request_id.clone()?,
                user.started_at.unwrap_or_default(),
            ))
        });
        let Some((request_id, _)) = direct
            .into_iter()
            .chain(admitted)
            .max_by_key(|(_, time)| *time)
        else {
            return Ok(None);
        };
        let mut reference = Prerequisite {
            session_id: id.into(),
            request_id,
            result: None,
            stop_request: None,
        };
        reference.result = self.completion(owner, &reference)?;
        Ok(Some(reference))
    }

    fn completion(
        &self,
        owner: &str,
        reference: &Prerequisite,
    ) -> rusqlite::Result<Option<Completion>> {
        let id = &reference.session_id;
        let request = &reference.request_id;
        let blocked = Some(Completion::Blocked);
        if self
            .conn
            .prepare_cached(
                "SELECT 1 FROM agent_batches WHERE watcher_id=?1 AND target_id=?2
             AND kind IN ('assignment','coordination') AND json_valid(messages)
             AND (state='superseded' OR json_extract(messages,'$[0].discarded')=1)
             AND json_extract(messages,'$[#-1].requestId')=?3",
            )?
            .exists(params![id, owner, request])?
        {
            return Ok(blocked);
        }
        if !self
            .conn
            .prepare_cached("SELECT 1 FROM sessions WHERE id=?1 AND archived=0")?
            .exists([id])?
        {
            return Ok(blocked);
        }
        let terminal = self
            .conn
            .prepare_cached(
                "SELECT 1 FROM session_blocks WHERE session_id=?1
             AND json_extract(body,'$.turn.provenance.task.senderSessionId')=?2
             AND json_extract(body,'$.turn.provenance.task.requestId')=?3
             AND (json_extract(body,'$.turn.state') IN ('settled','failed','stopped')
               OR (?4 AND json_extract(body,'$.turn.stoppedBy.sessionId')=?2))",
            )?
            .exists(params![
                id,
                owner,
                request,
                reference.stop_request.is_some()
            ])?;
        if !terminal {
            return Ok(None);
        }
        let Some(mut value) = SessionStore::find(self.conn, id).map_err(engine_failed)? else {
            return Ok(blocked);
        };
        if value.archived {
            return Ok(blocked);
        }
        let mut success = None;
        for (index, block) in value.session.blocks.iter().enumerate() {
            let Block::User(user) = &**block else {
                continue;
            };
            let Some(turn) = user.turn.as_ref() else {
                continue;
            };
            if !turn
                .provenance
                .as_ref()
                .and_then(|p| p.task.as_ref())
                .is_some_and(|task| task.sender_session_id == owner && &task.request_id == request)
            {
                continue;
            }
            if (turn.state == TurnState::Stopped && turn.stopped_by.is_some())
                || (reference.stop_request.is_some()
                    && turn
                        .stopped_by
                        .as_deref()
                        .is_some_and(|actor| actor.session_id.as_deref() == Some(owner)))
            {
                return Ok(blocked);
            }
            if turn.quota.is_some()
                || turn.fallback.is_some()
                || turn.state == TurnState::Interrupted
            {
                continue;
            }
            match turn.state {
                TurnState::Stopped | TurnState::Failed => return Ok(blocked),
                TurnState::Settled => success = Some((index, user.id.clone())),
                _ => {}
            }
        }
        let Some((index, anchor)) = success else {
            return Ok(None);
        };
        if value.session.background_agents > 0
            || !value.session.background_tasks.is_empty()
            || self.descendants_status(id, false)? != ChildrenStatus::None
        {
            return Ok(None);
        }
        if let Some(next) = value.session.blocks[index + 1..]
            .iter()
            .position(|block| matches!(&**block,Block::User(input) if input.turn.is_some()))
        {
            value.session.blocks.truncate(index + 1 + next);
        }
        Ok(Some(Completion::Done(Box::new(
            outcome_message(&value, &anchor, TurnState::Settled).addressed(owner),
        ))))
    }

    pub(crate) fn waiting(&self, recipient: &str) -> rusqlite::Result<Option<Assignment>> {
        self.conn.prepare_cached("SELECT delivery_id,messages FROM agent_batches WHERE watcher_id=?1 AND kind='assignment' AND state='held' AND json_valid(messages) AND json_type(messages,'$[0].waiting')='object'")?
            .query_row([recipient],|row|Assignment::decode(row.get(0)?,row.get(1)?)).optional()
    }

    fn held_assignments(
        &self,
        sources: Option<&HashSet<String>>,
    ) -> rusqlite::Result<Vec<Assignment>> {
        let sources = sources.map(|ids| json!(ids).to_string());
        self.conn
            .prepare_cached(
                "SELECT delivery_id,messages FROM agent_batches
            WHERE kind='assignment' AND state='held' AND json_valid(messages)
            AND json_type(messages,'$[0].waiting')='object'
            AND (?1 IS NULL OR EXISTS (SELECT 1 FROM json_each(messages,'$[0].waiting.bound') ref
                WHERE json_extract(ref.value,'$.sessionId') IN (SELECT value FROM json_each(?1))
                AND json_extract(ref.value,'$.result') IS NULL))
            ORDER BY rowid",
            )?
            .query_map([sources], |row| {
                Assignment::decode(row.get(0)?, row.get(1)?)
            })?
            .collect()
    }

    pub(crate) fn admit_after(
        &mut self,
        task: AgentMessage,
        delivery: &str,
        bound: Vec<Prerequisite>,
    ) -> rusqlite::Result<bool> {
        let assignment = Assignment {
            task,
            delivery: delivery.into(),
            waiting: Waiting {
                bound,
                blocked_on: None,
                direct: None,
            },
        };
        let inserted = self.insert(ReportBatch {
            delivery_id: delivery,
            watcher: &assignment.task.to,
            target: &assignment.task.from,
            anchor: assignment.task.attempt_id.as_deref(),
            kind: BatchKind::Assignment,
            messages: std::slice::from_ref(&assignment.task),
            state: BatchState::Held,
            wake: false,
            route: Route::Linked,
        })?;
        if !inserted {
            return Err(rusqlite::Error::InvalidQuery);
        }
        if assignment.ready() {
            self.promote(&assignment)?;
            Ok(false)
        } else {
            self.save_waiting(&assignment)?;
            Ok(true)
        }
    }

    fn save_waiting(&self, assignment: &Assignment) -> rusqlite::Result<()> {
        let raw = serde_json::to_string(&assignment.waiting)
            .map_err(|e| decode_failed(assignment.delivery.clone(), e))?;
        self.conn.prepare_cached("UPDATE agent_batches SET messages=json_set(messages,'$[0].waiting',json(?2)) WHERE delivery_id=?1 AND state='held'")?.execute(params![assignment.delivery,raw])?;
        Ok(())
    }

    pub(crate) fn promote(&self, assignment: &Assignment) -> rusqlite::Result<()> {
        let raw = serde_json::to_string(&assignment.packet())
            .map_err(|e| decode_failed(assignment.delivery.clone(), e))?;
        self.conn
            .prepare_cached(concat!(
                "UPDATE agent_batches SET messages=?2,state='pending',updated_at=",
                now_ms!(),
                " WHERE delivery_id=?1 AND state='held'"
            ))?
            .execute(params![assignment.delivery, raw])?;
        self.conn.execute("UPDATE agent_batches SET state='superseded' WHERE delivery_id='blocked:'||?1 AND state IN ('pending','claimed')",[&assignment.delivery])?;
        Ok(())
    }

    pub(crate) fn dependency_changed(&mut self, id: &str) -> rusqlite::Result<bool> {
        if !self
            .conn
            .prepare_cached("SELECT 1 FROM agent_batches WHERE state='held' AND kind='assignment'")?
            .exists([])?
        {
            return Ok(false);
        }
        let mut sources = HashSet::new();
        let mut current = Some(id.to_owned());
        while let Some(source) = current {
            if !sources.insert(source.clone()) {
                break;
            }
            current = self.parent(&source)?;
        }
        self.reconcile_waiting(Some(&sources))
    }

    fn current_completion(
        &self,
        owner: &str,
        reference: &Prerequisite,
    ) -> rusqlite::Result<Option<Completion>> {
        if self
            .conn
            .prepare_cached(
                "SELECT 1 FROM sessions s JOIN session_blocks t
            ON t.session_id=s.id AND t.block_id=s.turn_block_id
            WHERE s.id=?1 AND s.archived=0 AND s.turn_state IN ('submitted','running')
            AND json_extract(t.body,'$.turn.provenance.task.senderSessionId')=?2
            AND json_extract(t.body,'$.turn.provenance.task.requestId')=?3
            AND json_extract(t.body,'$.turn.stoppedBy') IS NULL",
            )?
            .exists(params![reference.session_id, owner, reference.request_id])?
        {
            return Ok(None);
        }
        self.completion(owner, reference)
    }

    pub(super) fn reconcile_waiting(
        &mut self,
        sources: Option<&HashSet<String>>,
    ) -> rusqlite::Result<bool> {
        let mut changed = false;
        let mut completions = std::collections::HashMap::new();
        for mut assignment in self.held_assignments(sources)? {
            let owner = &assignment.task.from;
            let mut dirty = false;
            for reference in &mut assignment.waiting.bound {
                if reference.result.is_some()
                    || sources.is_some_and(|ids| !ids.contains(&reference.session_id))
                {
                    continue;
                }
                let key = (
                    owner.clone(),
                    reference.session_id.clone(),
                    reference.request_id.clone(),
                    reference.stop_request.is_some(),
                );
                let result = match completions.entry(key) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(self.current_completion(owner, reference)?)
                    }
                };
                reference.result.clone_from(result);
                dirty |= reference.result.is_some();
                if reference.blocked() && assignment.waiting.blocked_on.is_none() {
                    let source = &reference.session_id;
                    assignment.waiting.blocked_on = Some(source.clone());
                    let by_owner = self.conn.prepare_cached(
                        "SELECT 1 FROM sessions s LEFT JOIN session_blocks t ON s.id=t.session_id AND s.turn_block_id=t.block_id
                         WHERE s.id=?1 AND (json_extract(s.body,'$.archivedBy.sessionId')=?2 OR json_extract(t.body,'$.turn.stoppedBy.sessionId')=?2)"
                    )?.exists(params![source,owner])?;
                    let dropped = self.conn.prepare_cached(
                        "SELECT 1 FROM agent_batches WHERE watcher_id=?1 AND target_id=?2 AND state='superseded' AND kind='assignment'
                         AND json_extract(messages,'$[0].dropped')=1 AND json_extract(messages,'$[0].requestId')=?3"
                    )?.exists(params![source,owner,reference.request_id])?;
                    if (dropped || by_owner)
                        && let Some(request) = &reference.stop_request
                    {
                        assignment.waiting.direct = Some(request.clone());
                    } else {
                        self.notify_blocked(
                            owner,
                            &assignment.task.to,
                            source,
                            &assignment.delivery,
                        )?;
                    }
                }
            }
            if !dirty {
                continue;
            }
            if assignment.ready() {
                self.promote(&assignment)?;
            } else {
                self.save_waiting(&assignment)?;
            }
            changed = true;
        }
        Ok(changed)
    }

    pub(crate) fn begin_stop(
        &self,
        owner: &str,
        source: &str,
        request: &str,
    ) -> rusqlite::Result<bool> {
        let mut assignments = self.held_assignments(Some(&HashSet::from([source.to_owned()])))?;
        for assignment in &mut assignments {
            if assignment.task.from != owner || assignment.waiting.blocked_on.is_some() {
                continue;
            }
            if let Some(reference) = assignment
                .waiting
                .bound
                .iter_mut()
                .find(|r| r.session_id == source && r.result.is_none())
            {
                if reference.stop_request.is_some() {
                    return Ok(false);
                }
                reference.stop_request = Some(request.into());
            }
        }
        for assignment in assignments {
            if assignment.task.from == owner
                && assignment
                    .waiting
                    .bound
                    .iter()
                    .any(|r| r.stop_request.as_deref() == Some(request))
            {
                self.save_waiting(&assignment)?;
            }
        }
        Ok(true)
    }

    pub(crate) fn finish_stop(
        &mut self,
        call: Option<(&str, &str)>,
        success: bool,
    ) -> rusqlite::Result<Vec<Value>> {
        let mut blocked = Vec::new();
        for mut assignment in self.held_assignments(None)? {
            let owner = &assignment.task.from;
            if call.is_some_and(|(sender, _)| sender != owner) {
                continue;
            }
            let applies = |key: &str| call.is_none_or(|(_, req)| req == key);
            let mut changed = false;
            for reference in &mut assignment.waiting.bound {
                if reference.stop_request.as_deref().is_some_and(applies) {
                    reference.stop_request = None;
                    changed = true;
                }
            }
            if assignment.waiting.direct.as_deref().is_some_and(applies)
                && let Some(source) = &assignment.waiting.blocked_on
            {
                assignment.waiting.direct = None;
                changed = true;
                if success {
                    blocked.push(json!({"sessionId":assignment.task.to,"deliveryId":assignment.delivery,"prerequisite":source}));
                } else {
                    self.notify_blocked(owner, &assignment.task.to, source, &assignment.delivery)?;
                }
            }
            if changed {
                self.save_waiting(&assignment)?;
            }
        }
        Ok(blocked)
    }

    fn notify_blocked(
        &mut self,
        owner: &str,
        recipient: &str,
        source: &str,
        delivery: &str,
    ) -> rusqlite::Result<()> {
        let id = format!("blocked:{delivery}");
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: owner.into(),
            to: owner.into(),
            origin: Some(Actor::daemon()),
            delivery_id: Some(id.clone()),
            policy: Some(DeliveryPolicy::Wake),
            body: format!(
                "Session {recipient} cannot start assignment {delivery} because {source} did not finish its prerequisite. Release it with sessions send --to {recipient} --after '[]' --prompt <instructions> or drop it with sessions stop --sessionId {recipient}."
            ),
            ..Default::default()
        };
        self.insert(ReportBatch {
            delivery_id: &id,
            watcher: owner,
            target: owner,
            anchor: None,
            kind: BatchKind::Notice,
            messages: &[message],
            state: BatchState::Pending,
            wake: false,
            route: Route::Native,
        })?;
        Ok(())
    }

    pub(crate) fn drop_waiting(
        &mut self,
        owner: &str,
        recipient: &str,
    ) -> rusqlite::Result<Option<String>> {
        let Some(assignment) = self.waiting(recipient)?.filter(|a| a.task.from == owner) else {
            return Ok(None);
        };
        self.conn.execute("UPDATE agent_batches SET state='superseded', messages=json_set(messages,'$[0].dropped',1) WHERE delivery_id=?1 AND state='held'",[&assignment.delivery])?;
        self.conn.execute("UPDATE agent_batches SET state='superseded' WHERE delivery_id='blocked:'||?1 AND state IN ('pending','claimed')",[&assignment.delivery])?;
        self.dependency_changed(recipient)?;
        Ok(Some(assignment.delivery))
    }

    pub(super) fn mark_discarded(&mut self, messages: &[AgentMessage]) -> rusqlite::Result<()> {
        for message in messages {
            if message.kind == AgentMessageKind::Task
                && let Some(delivery) = &message.delivery_id
            {
                self.conn.execute("UPDATE agent_batches SET messages=json_set(messages,'$[0].discarded',1) WHERE delivery_id=?1 AND state='accepted' AND kind IN ('assignment','coordination') AND EXISTS(SELECT 1 FROM sessions WHERE id=watcher_id AND app='minicode')",[delivery])?;
                self.dependency_changed(&message.to)?;
            }
        }
        Ok(())
    }
}
