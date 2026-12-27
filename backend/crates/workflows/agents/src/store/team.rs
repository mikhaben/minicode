use std::collections::{BTreeMap, BTreeSet};

use minicode_protocol::sessions::{AgentMessage, Coordination};
use minicode_sessions::agents::AgentMode;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::deliveries::BatchMeta;
use super::status::ChildrenStatus;
use super::{AgentStore, BatchKind, BatchState, ReportBatch, Route};

pub(crate) const TEAM_NAME_BYTES: usize = 64;
pub(crate) const TEAM_SUMMARY_BYTES: usize = 512;
pub(crate) const TEAM_COMMIT_BYTES: usize = 128;
pub(crate) const TEAM_DEPENDENCIES_MAX: usize = 12;
pub(crate) const TEAM_DEPENDENCY_BYTES: usize = 80;
pub(crate) const TEAM_CLAIMS_MAX: usize = 16;
pub(crate) const TEAM_CLAIM_BYTES: usize = 120;
pub(crate) const TEAM_CHECKS_SUMMARY_BYTES: usize = 512;
pub(crate) const TEAM_CHECKS_COMMAND_BYTES: usize = 256;
pub(crate) const TEAM_ATTR_BYTES: usize = 1_024;
pub(crate) const TEAM_READ_LIMIT_DEFAULT: usize = 10;
pub(crate) const TEAM_READ_LIMIT_MAX: usize = 20;

const TEAM_HANDOFFS_LIST_LIMIT: usize = 20;

pub(crate) fn valid_team_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=TEAM_NAME_BYTES).contains(&bytes.len())
        && bytes[0]
            .is_ascii_lowercase()
            .then_some(())
            .or_else(|| bytes[0].is_ascii_digit().then_some(()))
            .is_some()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

pub(crate) fn normalize_claim_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let stripped = trimmed.trim_start_matches("./").trim_end_matches('/');
    if stripped.is_empty()
        || stripped.contains('\0')
        || stripped.len() > TEAM_CLAIM_BYTES
        || stripped
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(stripped.to_owned())
}

pub(crate) fn paths_overlap(a: &str, b: &str) -> bool {
    a == b
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) fn compute_overlaps(members: &[(String, Vec<String>)]) -> Vec<Value> {
    let mut pairs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for i in 0..members.len() {
        for j in (i + 1)..members.len() {
            let (id_a, claims_a) = &members[i];
            let (id_b, claims_b) = &members[j];
            for path_a in claims_a {
                for path_b in claims_b {
                    if paths_overlap(path_a, path_b) {
                        let key = if path_a.len() <= path_b.len() {
                            path_a.clone()
                        } else {
                            path_b.clone()
                        };
                        let entry = pairs.entry(key).or_default();
                        entry.insert(id_a.clone());
                        entry.insert(id_b.clone());
                    }
                }
            }
        }
    }
    pairs
        .into_iter()
        .map(|(path, sessions)| {
            json!({
                "path": path,
                "members": sessions.into_iter().collect::<Vec<_>>(),
            })
        })
        .collect()
}

struct TeamScope {
    parent_id: String,
    team: String,
    is_parent: bool,
    members: Vec<String>,
}

struct TeamBatchRow {
    rowid: i64,
    delivery_id: String,
    parent_id: String,
    team: String,
    message: AgentMessage,
    status: super::deliveries::DeliveryStatus,
    created_at: Option<i64>,
}

pub(crate) struct TeamReadQuery<'a> {
    pub viewer: &'a str,
    pub mode: AgentMode,
    pub delivery_id: Option<&'a str>,
    pub with_peer: Option<&'a str>,
    pub filter_team: Option<&'a str>,
    pub limit: usize,
    pub max_chars: usize,
}

pub(crate) enum TeamReadResult {
    NotInTeam,
    NotFound,
    Message(Value),
    Messages(Vec<Value>),
}

impl AgentStore<'_> {
    pub(crate) fn team_name(&self, session_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .prepare_cached(
                "SELECT value FROM session_attributes \
                 WHERE session_id = ?1 AND namespace = 'module:agents' \
                 AND key = 'team' AND kind = 'string'",
            )?
            .query_row([session_id], |row| row.get(0))
            .optional()
    }

    pub(crate) fn active_team_of(
        &self,
        session_id: &str,
    ) -> rusqlite::Result<Option<(String, String)>> {
        self.conn
            .prepare_cached(
                "SELECT c.parent_id, a.value \
                 FROM agent_creations c \
                 JOIN sessions child ON child.id = c.session_id \
                 JOIN sessions parent ON parent.id = c.parent_id \
                 JOIN session_attributes a ON a.session_id = child.id \
                 WHERE c.session_id = ?1 AND c.kind = 'attached' \
                 AND child.app = 'minicode' AND parent.app = 'minicode' \
                 AND child.archived = 0 AND parent.archived = 0 \
                 AND a.namespace = 'module:agents' AND a.key = 'team' AND a.kind = 'string'",
            )?
            .query_row([session_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
    }

    pub(crate) fn same_active_team(
        &self,
        first: &str,
        second: &str,
    ) -> rusqlite::Result<Option<(String, String)>> {
        if first == second {
            return Ok(None);
        }
        let Some((parent_a, team_a)) = self.active_team_of(first)? else {
            return Ok(None);
        };
        let Some((parent_b, team_b)) = self.active_team_of(second)? else {
            return Ok(None);
        };
        if parent_a == parent_b && team_a == team_b {
            Ok(Some((parent_a, team_a)))
        } else {
            Ok(None)
        }
    }

    pub(super) fn team_delivery_ready(
        &self,
        receiver: &str,
        sender: &str,
    ) -> rusqlite::Result<bool> {
        if self.same_active_team(receiver, sender)?.is_none() {
            return Ok(false);
        }
        self.conn
            .prepare_cached(
                "SELECT 1 FROM sessions s \
                 LEFT JOIN session_blocks t ON t.session_id = s.id AND t.block_id = s.turn_block_id \
                 WHERE s.id = ?1 AND s.needs_input = 0 AND s.is_draft = 0 \
                 AND (s.turn_state IS NOT 'stopped' \
                      OR json_extract(t.body, '$.turn.stoppedBy.kind') IS NOT 'user')",
            )?
            .exists([receiver])
    }

    pub(crate) fn enqueue_team(
        &mut self,
        message: &AgentMessage,
        delivery: &str,
        run: &str,
    ) -> rusqlite::Result<bool> {
        self.insert(ReportBatch {
            delivery_id: delivery,
            watcher: &message.to,
            target: &message.from,
            anchor: Some(run),
            kind: BatchKind::Coordination,
            messages: std::slice::from_ref(message),
            state: BatchState::Pending,
            wake: false,
            route: Route::Team,
        })
    }

    pub(crate) fn active_teammates_json(&self, viewer: &str) -> rusqlite::Result<String> {
        let Some((parent_id, team)) = self.active_team_of(viewer)? else {
            return Ok("[]".to_owned());
        };
        let peers: Vec<String> = self
            .live_team_members(&parent_id, &team)?
            .into_iter()
            .filter(|member| member != viewer)
            .collect();
        Ok(serde_json::to_string(&peers).unwrap_or_else(|_| "[]".to_owned()))
    }

    fn dispatched_delivery_ids(
        &self,
        session_id: &str,
    ) -> rusqlite::Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT json_extract(m.value, '$.deliveryId') \
             FROM session_blocks AS b, \
                  json_each(CASE WHEN json_valid(b.body) THEN b.body ELSE '{}' END, '$.agentMessages') AS m \
             WHERE b.session_id = ?1 \
               AND json_extract(b.body, '$.role') = 'user' \
               AND json_array_length(CASE WHEN json_valid(b.body) THEN b.body ELSE '{}' END, '$.agentMessages') > 0 \
               AND (json_extract(b.body, '$.dispatchedAt') IS NOT NULL \
                    OR json_extract(b.body, '$.acceptedAt') IS NOT NULL \
                    OR json_extract(b.body, '$.turn.dispatchedAt') IS NOT NULL \
                    OR json_extract(b.body, '$.turn.acceptedAt') IS NOT NULL) \
               AND json_extract(m.value, '$.deliveryId') IS NOT NULL",
        )?;
        let rows = stmt.query_map([session_id], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    pub(super) fn supersede_undelivered_team_batches(
        &mut self,
        ids: &[String],
    ) -> rusqlite::Result<bool> {
        let mut affected = BTreeSet::new();
        for id in ids {
            affected.insert(id.clone());
            for child in self.children(id)? {
                affected.insert(child);
            }
        }
        if affected.is_empty() {
            return Ok(false);
        }
        let affected_json = serde_json::to_string(&affected.into_iter().collect::<Vec<_>>())
            .unwrap_or_else(|_| "[]".to_owned());
        let rows: Vec<(String, String, String, bool)> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT delivery_id, watcher_id, state, \
                 json_extract(messages, '$[0].coordination') = 'question' \
                 FROM agent_batches \
                 WHERE route = 'team' \
                 AND state NOT IN ('superseded', 'closed', 'answered') \
                 AND (watcher_id IN (SELECT value FROM json_each(?1)) \
                      OR target_id IN (SELECT value FROM json_each(?1)))",
            )?;
            let mapped = stmt.query_map([&affected_json], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<bool>>(3)?.unwrap_or(false),
                ))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut changed = false;
        let mut check_by_watcher: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (delivery_id, watcher_id, state_name, is_question) in rows {
            let state = BatchState::parse(&state_name);
            if matches!(
                state,
                BatchState::Held | BatchState::Pending | BatchState::Claimed
            ) || is_question
            {
                changed |= self.set_one(&delivery_id, BatchState::Superseded)?;
            } else {
                check_by_watcher
                    .entry(watcher_id)
                    .or_default()
                    .push(delivery_id);
            }
        }
        for (watcher_id, candidates) in check_by_watcher {
            let delivered = self.dispatched_delivery_ids(&watcher_id)?;
            for delivery_id in candidates {
                if !delivered.contains(&delivery_id) {
                    changed |= self.set_one(&delivery_id, BatchState::Superseded)?;
                }
            }
        }
        Ok(changed)
    }

    pub(crate) fn report_still_deliverable(
        &self,
        recipient: &str,
        message: &AgentMessage,
    ) -> rusqlite::Result<bool> {
        if message.coordination == Some(Coordination::Question)
            && let Some(question) = message.question_id.as_deref()
            && self.question_resolved(recipient, question)?
        {
            return Ok(false);
        }
        let Some(delivery_id) = message.delivery_id.as_deref() else {
            return Ok(true);
        };
        let row: Option<(String, String, String, String)> = self
            .conn
            .prepare_cached(
                "SELECT route, state, watcher_id, target_id FROM agent_batches \
                 WHERE delivery_id = ?1 AND watcher_id = ?2",
            )?
            .query_row(params![delivery_id, recipient], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        match row {
            Some((route_name, state_name, watcher_id, target_id)) => {
                if Route::parse(&route_name) != Route::Team {
                    return Ok(true);
                }
                if matches!(
                    BatchState::parse(&state_name),
                    BatchState::Superseded | BatchState::Closed
                ) {
                    return Ok(false);
                }
                Ok(self.same_active_team(&watcher_id, &target_id)?.is_some())
            }
            None => {
                if delivery_id.starts_with("team:") || delivery_id.starts_with("answer:team:") {
                    Ok(self.same_active_team(recipient, &message.from)?.is_some())
                } else {
                    Ok(true)
                }
            }
        }
    }

    pub(crate) fn team_published(&self, session_id: &str) -> rusqlite::Result<Option<Value>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT key, kind, value FROM session_attributes \
             WHERE session_id = ?1 AND namespace = 'module:agents' \
             AND key GLOB 'team.*'",
        )?;
        let rows = stmt.query_map([session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, rusqlite::types::Value>(2)?,
            ))
        })?;
        let mut out = serde_json::Map::new();
        for row in rows {
            let (key, kind, value) = row?;
            match (key.as_str(), kind.as_str(), value) {
                ("team.summary", "string", rusqlite::types::Value::Text(text)) => {
                    out.insert("summary".to_owned(), json!(text));
                }
                ("team.commit", "string", rusqlite::types::Value::Text(text)) => {
                    out.insert("commit".to_owned(), json!(text));
                }
                ("team.dependencies", "string", rusqlite::types::Value::Text(raw)) => {
                    if let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) {
                        out.insert("dependencies".to_owned(), json!(parsed));
                    }
                }
                ("team.claims", "string", rusqlite::types::Value::Text(raw)) => {
                    if let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) {
                        out.insert("claims".to_owned(), json!(parsed));
                    }
                }
                ("team.checks", "string", rusqlite::types::Value::Text(raw)) => {
                    if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                        out.insert("checks".to_owned(), parsed);
                    }
                }
                ("team.updated_at", "int", rusqlite::types::Value::Integer(ms)) => {
                    out.insert("updatedAt".to_owned(), json!(ms));
                }
                _ => {}
            }
        }
        Ok((!out.is_empty()).then_some(Value::Object(out)))
    }

    pub(crate) fn team_claims_of(&self, session_id: &str) -> rusqlite::Result<Vec<String>> {
        let raw: Option<String> = self
            .conn
            .prepare_cached(
                "SELECT value FROM session_attributes \
                 WHERE session_id = ?1 AND namespace = 'module:agents' \
                 AND key = 'team.claims' AND kind = 'string'",
            )?
            .query_row([session_id], |row| row.get(0))
            .optional()?;
        Ok(raw
            .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
            .unwrap_or_default())
    }

    pub(crate) fn live_team_members(
        &self,
        parent_id: &str,
        team: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.session_id \
             FROM agent_creations c \
             JOIN sessions child ON child.id = c.session_id \
             JOIN sessions parent ON parent.id = c.parent_id \
             JOIN session_attributes a ON a.session_id = child.id \
             WHERE c.parent_id = ?1 AND c.kind = 'attached' \
             AND child.app = 'minicode' AND parent.app = 'minicode' \
             AND child.archived = 0 AND parent.archived = 0 \
             AND a.namespace = 'module:agents' AND a.key = 'team' \
             AND a.kind = 'string' AND a.value = ?2 \
             ORDER BY c.rowid",
        )?;
        let rows = stmt.query_map(params![parent_id, team], |row| row.get(0))?;
        rows.collect()
    }

    pub(crate) fn parent_team_names(&self, parent_id: &str) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT a.value \
             FROM agent_creations c \
             JOIN sessions child ON child.id = c.session_id \
             JOIN sessions parent ON parent.id = c.parent_id \
             JOIN session_attributes a ON a.session_id = child.id \
             WHERE c.parent_id = ?1 AND c.kind = 'attached' \
             AND child.app = 'minicode' AND parent.app = 'minicode' \
             AND child.archived = 0 AND parent.archived = 0 \
             AND a.namespace = 'module:agents' AND a.key = 'team' AND a.kind = 'string' \
             ORDER BY a.value",
        )?;
        let rows = stmt.query_map([parent_id], |row| row.get(0))?;
        rows.collect()
    }

    pub(crate) fn team_overlaps_for(
        &self,
        parent_id: &str,
        team: &str,
    ) -> rusqlite::Result<Vec<Value>> {
        let ids = self.live_team_members(parent_id, team)?;
        let mut claims = Vec::with_capacity(ids.len());
        for id in ids {
            claims.push((id.clone(), self.team_claims_of(&id)?));
        }
        Ok(compute_overlaps(&claims))
    }

    pub(crate) fn team_groups_for(
        &self,
        viewer: &str,
        mode: AgentMode,
        filter_team: Option<&str>,
    ) -> rusqlite::Result<Option<Vec<Value>>> {
        let own_team = self.active_team_of(viewer)?;
        if mode == AgentMode::Own {
            let Some((parent_id, team)) = own_team else {
                return Ok(None);
            };
            if let Some(wanted) = filter_team
                && wanted != team
            {
                return Ok(Some(Vec::new()));
            }
            let group = self.build_team_group(viewer, &parent_id, &team, "member")?;
            return Ok(Some(vec![group]));
        }
        let mut groups = Vec::new();
        if let Some((parent_id, team)) = own_team
            && filter_team.is_none_or(|wanted| wanted == team)
        {
            groups.push(self.build_team_group(viewer, &parent_id, &team, "member")?);
        }
        for team in self.parent_team_names(viewer)? {
            if filter_team.is_some_and(|wanted| wanted != team) {
                continue;
            }
            groups.push(self.build_team_group(viewer, viewer, &team, "parent")?);
        }
        Ok(Some(groups))
    }

    pub(crate) fn parent_teams_summary(&self, parent_id: &str) -> rusqlite::Result<Vec<Value>> {
        let names = self.parent_team_names(parent_id)?;
        let mut out = Vec::with_capacity(names.len());
        for team in names {
            let members = self.live_team_members(parent_id, &team)?;
            let overlaps = self.team_overlaps_for(parent_id, &team)?;
            let scope = TeamScope {
                parent_id: parent_id.to_owned(),
                team: team.clone(),
                is_parent: true,
                members: members.clone(),
            };
            let mut handoffs =
                self.team_batches_for(parent_id, &[scope], None, TEAM_HANDOFFS_LIST_LIMIT + 1)?;
            let has_earlier = handoffs.len() > TEAM_HANDOFFS_LIST_LIMIT;
            handoffs.truncate(TEAM_HANDOFFS_LIST_LIMIT);
            let pending = handoffs
                .iter()
                .filter(|item| {
                    matches!(
                        item.status.delivery_state,
                        "stored" | "queued" | "held" | "uncertain" | "refused"
                    )
                })
                .count();
            out.push(json!({
                "team": team,
                "liveMembers": members.len(),
                "overlapCount": overlaps.len(),
                "recentHandoffs": {
                    "pending": pending,
                    "checked": handoffs.len(),
                    "hasEarlier": has_earlier,
                },
            }));
        }
        Ok(out)
    }

    fn build_team_group(
        &self,
        viewer: &str,
        parent_id: &str,
        team: &str,
        role: &str,
    ) -> rusqlite::Result<Value> {
        let member_ids = self.live_team_members(parent_id, team)?;
        let mut members = Vec::with_capacity(member_ids.len());
        let mut claim_pairs = Vec::with_capacity(member_ids.len());
        for id in &member_ids {
            let published = self.team_published(id)?;
            let claims = self.team_claims_of(id)?;
            claim_pairs.push((id.clone(), claims));
            let row = self.member_summary(id, parent_id, published)?;
            members.push(row);
        }
        let overlaps = compute_overlaps(&claim_pairs);
        let scope = TeamScope {
            parent_id: parent_id.to_owned(),
            team: team.to_owned(),
            is_parent: role == "parent",
            members: member_ids,
        };
        let handoffs = self
            .team_batches_for(viewer, &[scope], None, TEAM_HANDOFFS_LIST_LIMIT)?
            .into_iter()
            .map(format_handoff_summary)
            .collect::<Vec<_>>();
        Ok(json!({
            "team": team,
            "parentId": parent_id,
            "role": role,
            "members": members,
            "overlaps": overlaps,
            "handoffs": handoffs,
        }))
    }

    fn member_summary(
        &self,
        session_id: &str,
        parent_id: &str,
        published: Option<Value>,
    ) -> rusqlite::Result<Value> {
        let (title, status, needs_input, attention, turn_state, turn_run_id, task_request_id) = self
            .conn
            .prepare_cached(
                "SELECT s.title, s.status, s.needs_input != 0, s.attention, s.turn_state, \
                        s.turn_run_id, \
                        json_extract(t.body, '$.turn.provenance.task.requestId') \
                 FROM sessions s \
                 LEFT JOIN session_blocks t ON t.session_id = s.id AND t.block_id = s.turn_block_id \
                 WHERE s.id = ?1",
            )?
            .query_row([session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?;
        let state = turn_state.as_deref().unwrap_or("idle");
        let (work_state, work_reason) =
            self.member_work_summary(session_id, parent_id, &status, needs_input, state)?;
        let mut entry = json!({
            "sessionId": session_id,
            "name": title,
            "state": state,
            "workState": work_state,
            "workReason": work_reason,
        });
        if needs_input {
            let kind = attention
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|v| v.get("kind").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "interaction".to_owned());
            entry["pending"] = json!({ "kind": kind, "waitingFor": "user" });
        }
        if task_request_id.is_some() || turn_run_id.is_some() {
            entry["assignment"] = json!({
                "requestId": task_request_id,
                "runId": turn_run_id,
                "state": state,
            });
        }
        if let Some(self_reported) = published {
            entry["selfReported"] = self_reported;
        }
        Ok(entry)
    }

    fn member_work_summary(
        &self,
        session_id: &str,
        parent_id: &str,
        status: &str,
        needs_input: bool,
        turn_state: &str,
    ) -> rusqlite::Result<(&'static str, &'static str)> {
        if needs_input {
            return Ok(("waiting_for_input", "pending_interaction"));
        }
        if status == "running" {
            return Ok(("working", "running_turn"));
        }
        if let Some(blocked) = self.blocked_child_summary(session_id, parent_id)? {
            return Ok(blocked);
        }
        if let Some(snap) = self.recipient_snapshot(session_id)? {
            if snap.background_agents > 0 && snap.background_tasks > 0 {
                return Ok(("working", "running_native_agents"));
            }
            if snap.active_sending {
                return Ok(("working", "user_message_sending"));
            }
            if self.has_waking_queued_report(session_id)?
                || self.has_own_pending_routable_batch(session_id)?
            {
                return Ok(("queued", "queued_report"));
            }
            match self.descendants_status(session_id, true)? {
                ChildrenStatus::Running => return Ok(("waiting_for_children", "children_running")),
                ChildrenStatus::Unsettled => {
                    return Ok(("waiting_for_children", "children_unsettled"));
                }
                ChildrenStatus::None => {}
            }
            if snap.background_tasks > 0 {
                return Ok(("background", "background_commands"));
            }
        }
        Ok(match turn_state {
            "failed" => ("idle", "last_turn_failed"),
            "interrupted" => ("idle", "last_turn_interrupted"),
            "settled" => ("idle", "settled"),
            _ => ("idle", "idle"),
        })
    }

    fn authorized_scopes(
        &self,
        viewer: &str,
        mode: AgentMode,
        filter_team: Option<&str>,
    ) -> rusqlite::Result<Option<Vec<TeamScope>>> {
        let own_team = self.active_team_of(viewer)?;
        if mode == AgentMode::Own {
            let Some((parent_id, team)) = own_team else {
                return Ok(None);
            };
            if let Some(wanted) = filter_team
                && wanted != team
            {
                return Ok(Some(Vec::new()));
            }
            let members = self.live_team_members(&parent_id, &team)?;
            return Ok(Some(vec![TeamScope {
                parent_id,
                team,
                is_parent: false,
                members,
            }]));
        }
        let mut scopes = Vec::new();
        if let Some((parent_id, team)) = own_team
            && filter_team.is_none_or(|wanted| wanted == team)
        {
            let members = self.live_team_members(&parent_id, &team)?;
            scopes.push(TeamScope {
                parent_id,
                team,
                is_parent: false,
                members,
            });
        }
        for team in self.parent_team_names(viewer)? {
            if filter_team.is_some_and(|wanted| wanted != team) {
                continue;
            }
            let members = self.live_team_members(viewer, &team)?;
            scopes.push(TeamScope {
                parent_id: viewer.to_owned(),
                team,
                is_parent: true,
                members,
            });
        }
        Ok(Some(scopes))
    }

    fn team_batches_for(
        &self,
        viewer: &str,
        scopes: &[TeamScope],
        with_peer: Option<&str>,
        limit: usize,
    ) -> rusqlite::Result<Vec<TeamBatchRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, delivery_id, watcher_id, target_id, messages, state, \
                    COALESCE(wake, 0), created_at \
             FROM agent_batches \
             WHERE route = 'team' \
             AND state NOT IN ('superseded', 'closed') \
             AND watcher_id IN (SELECT value FROM json_each(?1)) \
             AND target_id IN (SELECT value FROM json_each(?1)) \
             AND (?2 = 1 OR watcher_id = ?3 OR target_id = ?3) \
             AND (?4 IS NULL OR watcher_id = ?4 OR target_id = ?4) \
             ORDER BY rowid DESC LIMIT ?5",
        )?;
        let mut collected = Vec::new();
        let mut seen = BTreeSet::new();
        let per_scope_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        for scope in scopes {
            if scope.members.is_empty() {
                continue;
            }
            let members_json =
                serde_json::to_string(&scope.members).unwrap_or_else(|_| "[]".into());
            let rows = stmt.query_map(
                params![
                    members_json,
                    i64::from(scope.is_parent),
                    viewer,
                    with_peer,
                    per_scope_limit
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, bool>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                    ))
                },
            )?;
            for row in rows {
                let (
                    rowid,
                    delivery_id,
                    _watcher_id,
                    _target_id,
                    raw,
                    state_name,
                    wake,
                    created_at,
                ) = row?;
                if !seen.insert(delivery_id.clone()) {
                    continue;
                }
                let Some(messages) = crate::report_rows::readable(&delivery_id, &raw) else {
                    continue;
                };
                let Some(message) = messages.last().cloned() else {
                    continue;
                };
                let status = self.delivery_status(
                    &message,
                    Some(BatchMeta {
                        state: BatchState::parse(&state_name),
                        wake,
                        route: Route::Team,
                    }),
                )?;
                collected.push(TeamBatchRow {
                    rowid,
                    delivery_id,
                    parent_id: scope.parent_id.clone(),
                    team: scope.team.clone(),
                    message,
                    status,
                    created_at,
                });
            }
        }
        collected.sort_by_key(|a| std::cmp::Reverse(a.rowid));
        collected.truncate(limit);
        Ok(collected)
    }

    pub(crate) fn team_read(&self, query: &TeamReadQuery<'_>) -> rusqlite::Result<TeamReadResult> {
        let TeamReadQuery {
            viewer,
            mode,
            delivery_id,
            with_peer,
            filter_team,
            limit,
            max_chars,
        } = *query;
        let own_team = self.active_team_of(viewer)?;
        if mode == AgentMode::Own && own_team.is_none() {
            return Ok(TeamReadResult::NotInTeam);
        }
        if let Some(id) = delivery_id {
            let row = self
                .conn
                .prepare_cached(
                    "SELECT watcher_id, target_id, messages, state, COALESCE(wake, 0), created_at \
                     FROM agent_batches WHERE delivery_id = ?1 AND route = 'team' \
                     AND state NOT IN ('superseded', 'closed')",
                )?
                .query_row([id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, bool>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                    ))
                })
                .optional()?;
            let Some((watcher_id, target_id, raw, state_name, wake, created_at)) = row else {
                return Ok(TeamReadResult::NotFound);
            };
            let Some((parent_id, team)) = self.same_active_team(&watcher_id, &target_id)? else {
                return Ok(TeamReadResult::NotFound);
            };
            let authorized = viewer == watcher_id
                || viewer == target_id
                || (mode == AgentMode::Orchestrate && viewer == parent_id);
            if !authorized {
                return Ok(TeamReadResult::NotFound);
            }
            let Some(messages) = crate::report_rows::readable(id, &raw) else {
                return Ok(TeamReadResult::NotFound);
            };
            let Some(message) = messages.last() else {
                return Ok(TeamReadResult::NotFound);
            };
            let status = self.delivery_status(
                message,
                Some(BatchMeta {
                    state: BatchState::parse(&state_name),
                    wake,
                    route: Route::Team,
                }),
            )?;
            return Ok(TeamReadResult::Message(format_team_message(
                id, &team, &parent_id, message, &status, created_at, max_chars,
            )));
        }

        let Some(scopes) = self.authorized_scopes(viewer, mode, filter_team)? else {
            return Ok(TeamReadResult::NotInTeam);
        };
        if mode == AgentMode::Own && filter_team.is_some() && scopes.is_empty() {
            return Ok(TeamReadResult::NotFound);
        }
        let found = self
            .team_batches_for(viewer, &scopes, with_peer, limit)?
            .into_iter()
            .map(|row| {
                format_team_message(
                    &row.delivery_id,
                    &row.team,
                    &row.parent_id,
                    &row.message,
                    &row.status,
                    row.created_at,
                    max_chars,
                )
            })
            .collect();
        Ok(TeamReadResult::Messages(found))
    }
}

fn format_handoff_summary(row: TeamBatchRow) -> Value {
    let mut item = json!({
        "deliveryId": row.delivery_id,
        "kind": row.message.coordination.unwrap_or(Coordination::Finding),
        "from": row.message.from,
        "to": row.message.to,
        "deliveryState": row.status.delivery_state,
        "reason": row.status.reason,
        "answered": row.status.answered,
        "createdAt": row.created_at,
    });
    if let Some(qid) = &row.message.question_id {
        item["questionId"] = json!(qid);
    }
    if let Some(run) = row.status.observing_run_id {
        item["observingRunId"] = json!(run);
    }
    item
}

fn format_team_message(
    delivery_id: &str,
    team: &str,
    parent_id: &str,
    message: &AgentMessage,
    status: &super::deliveries::DeliveryStatus,
    created_at: Option<i64>,
    max_chars: usize,
) -> Value {
    let trimmed = message.body.trim();
    let cut: String = trimmed.chars().take(max_chars).collect();
    let truncated = cut.len() < trimmed.len();
    let mut out = json!({
        "deliveryId": delivery_id,
        "team": team,
        "parentId": parent_id,
        "kind": message.coordination.unwrap_or(Coordination::Finding),
        "from": message.from,
        "to": message.to,
        "deliveryState": status.delivery_state,
        "reason": status.reason,
        "observingRunId": status.observing_run_id,
        "answered": status.answered,
        "body": cut,
        "truncated": truncated,
        "createdAt": created_at,
    });
    if let Some(qid) = &message.question_id {
        out["questionId"] = json!(qid);
    }
    if let Some(answer) = &status.answer {
        out["answer"] = answer.clone();
    }
    out
}
