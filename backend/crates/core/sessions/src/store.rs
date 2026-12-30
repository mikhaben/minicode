use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::api::{SessionEvent, SessionEvents};
use super::attributes;
use super::core::idle_compaction;
use super::core::intents::{EditStage, PendingEdit};
use super::errors::SessionError;
use super::history::{SEARCHED_IN_BODY, search_text};
use super::ports::AgentLedger;
use minicode_kernel::SessionId;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    ActorKind, AgentModeSetting, AssistantBlock, AttributeFilter, Block, HostProject, HostSession,
    HostSessionSummary, LastUserChange, LatestTurn, LinkedWorkItem, QueuedMessage, ReasoningBlock,
    SessionAttention, SessionStatus, TurnState, UserBlock, WorkItemKind,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::session::{session_attention, session_needs_input};
use minicode_transcript::turns::{ended_turn, recorded_turn_block, running_subagents};
use minicode_transcript::worktrees::session_work_cwd;

mod auto_archive;
mod steering;
#[cfg(test)]
mod streaming_tests;
mod summaries;
#[cfg(test)]
mod tool_detail_tests;
mod turns;
mod writing;

pub(crate) use self::summaries::with_open_asks;
use self::turns::{Turn, latest_turn, turn_state, turn_state_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveEvent {
    Settled {
        error: Option<String>,
        cancelled: bool,
    },
    Changed,
}

pub(crate) fn keeps_unknown_reset_auto_guard(value: &HostSession) -> bool {
    !value.archived
        && value.session.usage_limit.as_ref().is_some_and(|limit| {
            limit.resume_at_reset && limit.resets_at.is_none() && limit.account_block.is_none()
        })
}

pub struct SessionStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub revision: u64,
    pub written: Vec<String>,
    pub order_revision: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSessionBody<'a> {
    #[serde(flatten)]
    value: &'a HostSession,
    #[serde(skip_serializing_if = "Option::is_none")]
    objectives_delivered: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resume_account: Option<crate::run::ConversationAccount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fork_source: Option<crate::decide::ForkSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unarchived_at: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    auto_archive_kept: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    rotation_continuation: Option<crate::core::rotation::Continuation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rotation_refusal: Option<crate::core::rotation::Refusal>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queued_deliveries: Vec<crate::core::safe_input::Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_edit: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_compaction: Option<crate::core::idle_compaction::Episode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_hold: Option<crate::core::stop_all::StopHold>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unknown_reset_auto_guard: bool,
    maintenance: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    running_subagents: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_user_change: Option<LastUserChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_record: Option<LatestTurn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryBody {
    #[serde(flatten)]
    value: HostSession,
    #[serde(default)]
    maintenance: bool,
    #[serde(default)]
    last_user_change: Option<LastUserChange>,
    #[serde(default)]
    turn_record: Option<LatestTurn>,
}

fn last_user_input_at(turn: &UserBlock, after: &[Arc<Block>]) -> Option<i64> {
    let users = |user: &UserBlock| {
        user.actor
            .as_deref()
            .is_some_and(|actor| actor.kind == ActorKind::User)
    };
    let steers = after
        .iter()
        .map_while(|block| match &**block {
            Block::User(user) if user.turn.is_some() => None,
            Block::User(user) => Some(Some(user)),
            _ => Some(None),
        })
        .flatten()
        .filter(|user| users(user))
        .filter_map(|user| user.accepted_at);
    let own = users(turn)
        .then(|| turn.turn.as_ref().and_then(|record| record.accepted_at))
        .flatten();
    own.into_iter().chain(steers).max()
}

impl SessionStore {
    pub(crate) fn resume_account(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<crate::run::ConversationAccount>, SessionError> {
        let body: Option<String> = conn
            .query_row(
                "SELECT json_extract(body, '$.resumeAccount') FROM sessions WHERE id = ?1 AND json_valid(body) AND json_type(body, '$.resumeAccount') = 'object'",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(body.and_then(|body| serde_json::from_str(&body).ok()))
    }

    pub(crate) fn write_resume_account(
        tx: &Transaction<'_>,
        id: &str,
        binding: &crate::run::ConversationAccount,
    ) -> Result<(), SessionError> {
        tx.execute(
            "UPDATE sessions SET body = json_set(body, '$.resumeAccount', json(?2)) WHERE id = ?1",
            params![id, encode(binding, || "session resume account".into())?],
        )?;
        Ok(())
    }
    pub(crate) fn queued_deliveries(
        conn: &Connection,
        id: &str,
    ) -> Result<Vec<crate::core::safe_input::Delivery>, SessionError> {
        let body: Option<String> = conn
            .prepare_cached(
                "SELECT json_extract(body, '$.queuedDeliveries') FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?
            .flatten();
        body.map(|body| decode(&body, || format!("queued deliveries of session {id}")))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(crate) fn set_queued_deliveries(
        tx: &Transaction<'_>,
        id: &str,
        deliveries: &[crate::core::safe_input::Delivery],
    ) -> Result<(), SessionError> {
        let body = encode(&deliveries, || format!("queued deliveries of session {id}"))?;
        tx.prepare_cached("UPDATE sessions SET body = json_set(body, '$.queuedDeliveries', json(?2)) WHERE id = ?1")?.execute(params![id, body])?;
        Ok(())
    }

    fn stored_pending_edit<T: DeserializeOwned>(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<T>, SessionError> {
        let body: Option<String> = conn
            .prepare_cached(
                "SELECT json_extract(body, '$.pendingEdit') FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?
            .flatten();
        body.map(|body| decode(&body, || format!("the pending edit of session {id}")))
            .transpose()
    }

    pub(crate) fn pending_edit(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<PendingEdit>, SessionError> {
        Self::stored_pending_edit(conn, id)
    }

    pub(crate) fn with_pending_edit(conn: &Connection) -> Result<Vec<String>, SessionError> {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions WHERE json_valid(body) \
             AND json_extract(body, '$.pendingEdit') IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn set_pending_edit(
        tx: &Transaction<'_>,
        id: &str,
        edit: Option<&PendingEdit>,
    ) -> Result<(), SessionError> {
        match edit {
            Some(edit) => {
                let body = encode(edit, || format!("the pending edit of session {id}"))?;
                tx.prepare_cached(
                    "UPDATE sessions SET body = json_set(body, '$.pendingEdit', json(?2)) \
                     WHERE id = ?1",
                )?
                .execute(params![id, body])?;
            }
            None => {
                tx.prepare_cached(
                    "UPDATE sessions SET body = json_remove(body, '$.pendingEdit') \
                     WHERE id = ?1 AND json_extract(body, '$.pendingEdit') IS NOT NULL",
                )?
                .execute([id])?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_pending_edit_stage(
        tx: &Transaction<'_>,
        id: &str,
        run_id: &str,
        stage: EditStage,
    ) -> Result<(), SessionError> {
        tx.prepare_cached(
            "UPDATE sessions SET body = json_set(body, '$.pendingEdit.stage', ?3) \
             WHERE id = ?1 AND json_extract(body, '$.pendingEdit.runId') = ?2",
        )?
        .execute(params![id, run_id, stage.as_str()])?;
        Ok(())
    }

    pub(crate) fn clear_pending_edit_of(
        tx: &Transaction<'_>,
        id: &str,
        run_id: &str,
    ) -> Result<(), SessionError> {
        tx.prepare_cached(
            "UPDATE sessions SET body = json_remove(body, '$.pendingEdit') \
             WHERE id = ?1 AND json_extract(body, '$.pendingEdit.runId') = ?2",
        )?
        .execute(params![id, run_id])?;
        Ok(())
    }

    pub async fn read<T, F>(store: &Store, query: F) -> Result<T, SessionError>
    where
        F: FnOnce(&Connection) -> Result<T, SessionError> + Send + 'static,
        T: Send + 'static,
    {
        store
            .read(move |conn| Ok(on_one_snapshot(conn, query)))
            .await?
    }

    pub async fn read_interactive<T, F>(store: &Store, query: F) -> Result<T, SessionError>
    where
        F: FnOnce(&Connection) -> Result<T, SessionError> + Send + 'static,
        T: Send + 'static,
    {
        store
            .read_interactive(move |conn| Ok(on_one_snapshot(conn, query)))
            .await?
    }

    pub async fn write<T, F>(store: &Store, job: F) -> Result<T, SessionError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, SessionError> + Send + 'static,
        T: Send + 'static,
    {
        store.write_job(job).await?
    }

    pub fn reviewed(conn: &Connection) -> Result<Vec<String>, SessionError> {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions WHERE \
             CASE WHEN json_valid(body) THEN json_extract(body, '$.checkpoint') END IS NOT NULL \
             ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn project(conn: &Connection, id: &str) -> Result<HostProject, SessionError> {
        conn.prepare_cached(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"
        ))?
        .query_row([id], project_row)
        .optional()?
        .ok_or_else(|| SessionError::ProjectNotFound(id.to_owned()))
    }

    pub fn projects(conn: &Connection) -> Result<Vec<HostProject>, SessionError> {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY name, id"
        ))?;
        let rows = stmt.query_map([], project_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn working_folders(conn: &Connection) -> Result<Vec<(String, String)>, SessionError> {
        let mut stmt =
            conn.prepare_cached("SELECT id, body FROM sessions ORDER BY created_at, id")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut folders = Vec::new();
        for row in rows {
            let (id, body) = row?;
            let value = decode_session(&id, &body)?;
            if !value.session.worktree_removed {
                let cwd = session_work_cwd(&value.session).to_owned();
                folders.push((id, cwd));
            }
        }
        Ok(folders)
    }

    pub fn add_project(
        tx: &Transaction<'_>,
        cwd: &Path,
        name: &str,
    ) -> Result<HostProject, SessionError> {
        Ok(Self::register_project(tx, cwd, name)?.0)
    }

    pub(crate) fn register_project(
        tx: &Transaction<'_>,
        cwd: &Path,
        name: &str,
    ) -> Result<(HostProject, bool), SessionError> {
        let cwd = cwd.to_str().ok_or_else(|| SessionError::UnusablePath {
            path: cwd.display().to_string(),
            message: "the path isn't valid UTF-8".to_owned(),
        })?;
        let inserted = tx
            .prepare_cached(
                "INSERT INTO projects (id, cwd, name) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (cwd) DO NOTHING",
            )?
            .execute(params![Uuid::new_v4().to_string(), cwd, name])?
            == 1;
        let project = tx
            .prepare_cached(&format!(
                "SELECT {PROJECT_COLUMNS} FROM projects WHERE cwd = ?1"
            ))?
            .query_row([cwd], project_row)?;
        Ok((project, inserted))
    }

    pub fn app(conn: &Connection, id: &str) -> Result<Option<AppId>, SessionError> {
        let app: Option<String> = conn
            .prepare_cached("SELECT app FROM sessions WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        app.map(|app| {
            app.parse().map_err(|error| {
                SessionError::Store(StoreError::Decode {
                    what: format!("the app of session {id}: {error}"),
                })
            })
        })
        .transpose()
    }

    pub fn find(conn: &Connection, id: &str) -> Result<Option<HostSession>, SessionError> {
        on_one_snapshot(conn, |conn| {
            let Some(body) = conn
                .prepare_cached("SELECT body FROM sessions WHERE id = ?1")?
                .query_row([id], |row| row.get::<_, String>(0))
                .optional()?
            else {
                return Ok(None);
            };
            let mut value = decode_session(id, &body)?;
            value.session.blocks = blocks(conn, id, None)?;
            Ok(Some(value))
        })
    }

    pub(crate) fn blocks(conn: &Connection, id: &str) -> Result<Vec<Arc<Block>>, SessionError> {
        blocks(conn, id, None)
    }

    pub(crate) fn mark_seen(
        tx: &Transaction<'_>,
        id: &str,
        project_id: &str,
        seen_at: i64,
    ) -> Result<Option<(HostSessionSummary, HostSession)>, SessionError> {
        let (_, body) = row(tx, id)?.ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))?;
        let mut value = decode_session(id, &body)?;
        if value.project_id != project_id {
            return Err(SessionError::SessionInOtherProject(id.to_owned()));
        }
        if value.status == SessionStatus::Running {
            return Ok(None);
        }
        value.revision += 1;
        value.seen_at = Some(seen_at);
        tx.prepare_cached(
            "UPDATE sessions SET revision = ?2, \
             body = json_set(body, '$.revision', ?2, '$.seenAt', ?3) WHERE id = ?1",
        )?
        .execute(params![id, int(value.revision), seen_at])?;
        Self::summary(tx, id)?
            .map(|summary| Some((summary, value)))
            .ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))
    }

    pub fn queued_ids(conn: &Connection, id: &str) -> Result<Option<Vec<String>>, SessionError> {
        let Some((_, body)) = row(conn, id)? else {
            return Ok(None);
        };
        let value = decode_session(id, &body)?;
        Ok(Some(
            value
                .session
                .queued_messages
                .into_iter()
                .map(|message| message.id)
                .collect(),
        ))
    }

    pub fn block(
        conn: &Connection,
        id: &str,
        block_id: &str,
    ) -> Result<Option<Block>, SessionError> {
        let body: Option<String> = conn
            .prepare_cached(
                "SELECT body FROM session_blocks WHERE session_id = ?1 AND block_id = ?2",
            )?
            .query_row(params![id, block_id], |row| row.get(0))
            .optional()?;
        body.map(|body| decode_block(&body, || format!("block {block_id} of session {id}")))
            .transpose()
    }

    pub fn find_tail(conn: &Connection, id: &str) -> Result<Option<HostSession>, SessionError> {
        on_one_snapshot(conn, |conn| {
            let Some((_, body)) = row(conn, id)? else {
                return Ok(None);
            };
            let mut value = decode_session(id, &body)?;
            let last: Option<(String, String)> = conn
                .prepare_cached(
                    "SELECT block_id, body FROM session_blocks WHERE session_id = ?1 \
                     ORDER BY ord DESC LIMIT 1",
                )?
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            if let Some((block_id, body)) = last {
                let block = decode_block(&body, || format!("block {block_id} of session {id}"))?;
                value.session.blocks = vec![Arc::new(block)];
            }
            Ok(Some(value))
        })
    }

    pub fn save(
        tx: &Transaction<'_>,
        value: &HostSession,
        previous: Option<&HostSession>,
        changed: &ChangedBlocks,
        event: &SaveEvent,
        agents: Option<&dyn AgentLedger>,
    ) -> Result<Saved, SessionError> {
        Self::save_objectives(
            tx,
            value,
            previous,
            changed,
            event,
            agents,
            Objectives::Kept,
            false,
        )
    }

    #[allow(clippy::too_many_arguments, reason = "the save's inputs, each its own")]
    pub(crate) fn save_delivered(
        tx: &Transaction<'_>,
        value: &HostSession,
        previous: Option<&HostSession>,
        changed: &ChangedBlocks,
        event: &SaveEvent,
        agents: Option<&dyn AgentLedger>,
        delivered: Option<&str>,
        wake: bool,
    ) -> Result<Saved, SessionError> {
        let objectives = Objectives::Set(delivered);
        Self::save_objectives(
            tx, value, previous, changed, event, agents, objectives, wake,
        )
    }

    #[allow(clippy::too_many_arguments, reason = "the save's inputs, each its own")]
    fn save_objectives(
        tx: &Transaction<'_>,
        value: &HostSession,
        previous: Option<&HostSession>,
        changed: &ChangedBlocks,
        event: &SaveEvent,
        agents: Option<&dyn AgentLedger>,
        objectives: Objectives<'_>,
        wake: bool,
    ) -> Result<Saved, SessionError> {
        let turn = latest_turn(tx, value, event)?;
        let previous_anchor: Option<String> = match agents {
            Some(_) => Self::latest_turn_row(tx, &value.session.id)?.map(|(anchor, _)| anchor),
            None => None,
        };
        let saved = Self::write_session(tx, value, previous, changed, turn.as_ref(), objectives)?;
        if let (Some(agents), Some(previous)) = (agents, previous)
            && previous.archived != value.archived
        {
            agents.archive_changed(tx, &value.session.id, value.archived)?;
        }
        if let Some(agents) = agents.filter(|_| !crate::core::idle_compaction::maintenance(value)) {
            let reported = turn
                .as_ref()
                .map(|turn| (turn.block_id.as_str(), turn.state));
            agents.saved(tx, value, previous_anchor.as_deref(), reported, wake)?;
        }
        Ok(saved)
    }

    pub fn agent_mode(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<Option<AgentModeSetting>>, SessionError> {
        let row: Option<Option<String>> = conn
            .prepare_cached(
                "SELECT CASE WHEN json_valid(body) THEN json_extract(body, '$.agentMode') END \
                 FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?;
        Ok(row.map(|mode| {
            mode.map(|name| {
                serde_json::from_value(Value::String(name)).unwrap_or(AgentModeSetting::Unknown)
            })
        }))
    }

    pub fn worktree_removed(conn: &Connection, id: &str) -> Result<bool, SessionError> {
        let removed: Option<Option<bool>> = conn
            .prepare_cached(
                "SELECT CASE WHEN json_valid(body) \
                 THEN json_extract(body, '$.session.worktreeRemoved') END \
                 FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?;
        Ok(removed.flatten().unwrap_or(false))
    }

    pub(crate) fn objectives_delivered(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<String>, SessionError> {
        Ok(conn
            .prepare_cached(
                "SELECT json_extract(body, '$.objectivesDelivered') FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get::<_, Option<String>>(0))
            .optional()?
            .flatten())
    }

    pub(crate) fn unknown_reset_auto_guard(
        conn: &Connection,
        id: &str,
    ) -> Result<bool, SessionError> {
        let guard: Option<i64> = conn
            .prepare_cached(
                "SELECT CASE WHEN json_valid(body) \
                 THEN COALESCE(json_extract(body, '$.unknownResetAutoGuard'), 0) ELSE 0 END \
                 FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get(0))
            .optional()?;
        Ok(guard.unwrap_or(0) != 0)
    }

    pub(crate) fn set_unknown_reset_auto_guard(
        tx: &Transaction<'_>,
        id: &str,
        guard: bool,
    ) -> Result<(), SessionError> {
        if guard {
            tx.prepare_cached(
                "UPDATE sessions SET body = json_set(body, '$.unknownResetAutoGuard', json('true')) \
                 WHERE id = ?1",
            )?
            .execute([id])?;
        } else {
            tx.prepare_cached(
                "UPDATE sessions SET body = json_remove(body, '$.unknownResetAutoGuard') \
                 WHERE id = ?1",
            )?
            .execute([id])?;
        }
        Ok(())
    }

    pub fn recent_models(
        conn: &Connection,
        app: AppId,
    ) -> Result<Vec<(String, String, String)>, SessionError> {
        let mut stmt = conn.prepare_cached(
            "SELECT harness, model, settings FROM (SELECT harness, \
             json_extract(body, '$.session.model') AS model, \
             json_extract(body, '$.session.modelSettings') AS settings, \
             MAX(updated_at) AS used FROM sessions \
             WHERE app = ?1 AND has_user_message = 1 AND json_valid(body) GROUP BY 1, 2, 3) \
             WHERE model IS NOT NULL ORDER BY used DESC",
        )?;
        let rows = stmt.query_map([app.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn revision(conn: &Connection, id: &str) -> Result<Option<u64>, SessionError> {
        let revision: Option<i64> = conn
            .prepare_cached("SELECT revision FROM sessions WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        Ok(revision.map(|revision| revision as u64))
    }

    pub fn delivers_report(
        conn: &Connection,
        id: &str,
        delivery_id: &str,
    ) -> Result<bool, SessionError> {
        Ok(conn
            .prepare_cached(
                "SELECT 1 FROM session_blocks AS b, json_each(b.body, '$.agentMessages') AS m \
                 WHERE b.session_id = ?1 AND json_extract(b.body, '$.role') = 'user' \
                 AND json_extract(m.value, '$.deliveryId') = ?2 \
                 UNION ALL \
                 SELECT 1 FROM sessions AS s, \
                 json_each(s.body, '$.session.queuedMessages') AS q, \
                 json_each(q.value, '$.agentMessages') AS m \
                 WHERE s.id = ?1 AND json_extract(m.value, '$.deliveryId') = ?2",
            )?
            .exists(params![id, delivery_id])?)
    }

    pub fn any_running(conn: &Connection, ids: &[String]) -> Result<bool, SessionError> {
        let mut statement =
            conn.prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 AND status = 'running'")?;
        for id in ids {
            if statement.exists([id])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn kept_user_change(
        tx: &Transaction<'_>,
        id: &str,
        turn: Option<&Turn>,
    ) -> Result<Option<LastUserChange>, SessionError> {
        let row: Option<(Option<String>, Option<String>)> = tx
            .prepare_cached(
                "SELECT CASE WHEN json_valid(body) THEN json_extract(body, '$.lastUserChange') END, \
                 turn_block_id FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((Some(change), anchor)) = row else {
            return Ok(None);
        };
        if turn.is_some_and(|turn| anchor.as_deref() != Some(turn.block_id.as_str())) {
            return Ok(None);
        }
        decode(&change, || {
            format!("the last settings change of session {id}")
        })
        .map(Some)
    }

    fn turn_record(
        tx: &Transaction<'_>,
        id: &str,
        blocks: &[Arc<Block>],
        turn: Option<&Turn>,
    ) -> Result<Option<LatestTurn>, SessionError> {
        let Some(turn) = turn else {
            let kept: Option<String> = tx
                .prepare_cached(
                    "SELECT CASE WHEN json_valid(body) THEN json_extract(body, '$.turnRecord') END \
                     FROM sessions WHERE id = ?1",
                )?
                .query_row([id], |row| row.get(0))
                .optional()?
                .flatten();
            return kept
                .map(|json| decode(&json, || format!("the latest turn of session {id}")))
                .transpose();
        };
        let Some(at) = blocks.iter().position(|block| block.id() == turn.block_id) else {
            return Ok(None);
        };
        let Block::User(user) = &*blocks[at] else {
            return Ok(None);
        };
        let Some(mut record) = user
            .turn
            .clone()
            .filter(|record| record.run_id == turn.run_id)
        else {
            return Ok(None);
        };
        record.last_user_input_at = last_user_input_at(user, &blocks[at + 1..]);
        Ok(Some(record))
    }

    pub(crate) fn set_last_user_change(
        tx: &Transaction<'_>,
        id: &str,
        change: &LastUserChange,
    ) -> Result<(), SessionError> {
        let json = encode(change, || {
            format!("the last settings change of session {id}")
        })?;
        tx.prepare_cached(
            "UPDATE sessions SET body = json_set(body, '$.lastUserChange', json(?2)) WHERE id = ?1",
        )?
        .execute(params![id, json])?;
        Ok(())
    }

    pub(crate) fn unarchived_at(conn: &Connection, id: &str) -> Result<Option<i64>, SessionError> {
        Ok(conn
            .prepare_cached(
                "SELECT CASE WHEN json_valid(body) THEN json_extract(body, '$.unarchivedAt') END \
                 FROM sessions WHERE id = ?1",
            )?
            .query_row([id], |row| row.get::<_, Option<i64>>(0))
            .optional()?
            .flatten())
    }

    pub(crate) fn record_unarchive(
        tx: &Transaction<'_>,
        value: &HostSession,
        previous: Option<&HostSession>,
        at: i64,
    ) -> Result<(), SessionError> {
        auto_archive::record_unarchive(tx, value, previous, at)
    }

    pub fn any_working(conn: &Connection, ids: &[String]) -> Result<bool, SessionError> {
        let mut statement = conn.prepare_cached(
            "SELECT 1 FROM sessions WHERE id = ?1 AND (status = 'running' \
             OR json_extract(body, '$.session.backgroundAgents') > 0)",
        )?;
        for id in ids {
            if statement.exists([id])? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub(crate) fn publish_saved(events: &SessionEvents, value: &HostSession) {
    events.publish(SessionEvent::Changed {
        session_id: SessionId(value.session.id.clone()),
        app: value.app,
        revision: value.revision,
    });
    events.publish(SessionEvent::ListChanged {
        project_id: value.project_id.clone(),
        session: Some(SessionId(value.session.id.clone())),
    });
}

pub(super) fn on_one_snapshot<T>(
    conn: &Connection,
    read: impl FnOnce(&Connection) -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    if !conn.is_autocommit() {
        return read(conn);
    }
    let tx = conn.unchecked_transaction()?;
    let value = read(&tx)?;
    tx.commit()?;
    Ok(value)
}

pub(super) fn row(conn: &Connection, id: &str) -> Result<Option<(u64, String)>, SessionError> {
    Ok(conn
        .prepare_cached("SELECT revision, body FROM sessions WHERE id = ?1")?
        .query_row([id], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))
        .optional()?)
}

pub(super) fn blocks(
    conn: &Connection,
    id: &str,
    since: Option<u64>,
) -> Result<Vec<Arc<Block>>, SessionError> {
    let mut stmt = conn.prepare_cached(match since {
        None => "SELECT block_id, body FROM session_blocks WHERE session_id = ?1 ORDER BY ord",
        Some(_) => {
            "SELECT block_id, body FROM session_blocks \
                    WHERE session_id = ?1 AND revision > ?2 ORDER BY ord"
        }
    })?;
    let mut rows = match since {
        None => stmt.query([id])?,
        Some(revision) => stmt.query(params![id, int(revision)])?,
    };
    let mut blocks = Vec::new();
    while let Some(row) = rows.next()? {
        blocks.push(decode_block_row(row, id)?);
    }
    Ok(blocks)
}

pub(super) fn block_rows(
    conn: &Connection,
    id: &str,
    from: u64,
) -> Result<Vec<(String, String)>, SessionError> {
    let mut stmt = conn.prepare_cached(
        "SELECT block_id, body FROM session_blocks WHERE session_id = ?1 AND ord >= ?2 \
         ORDER BY ord",
    )?;
    let rows = stmt.query_map(params![id, int(from)], |row| {
        let (block_id, mut body): (String, String) = (row.get(0)?, row.get(1)?);
        body.truncate(body.trim_end_matches(' ').len());
        Ok((block_id, body))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn decode_block_row(row: &rusqlite::Row<'_>, id: &str) -> Result<Arc<Block>, SessionError> {
    let block_id: String = row.get(0)?;
    let body: String = row.get(1)?;
    Ok(Arc::new(decode_block(&body, || {
        format!("block {block_id} of session {id}")
    })?))
}

pub(super) fn decode_block(
    body: &str,
    what: impl FnOnce() -> String,
) -> Result<Block, SessionError> {
    let mut block = decode(body, what)?;
    idle_compaction::project_origin(&mut block);
    Ok(block)
}

pub(super) fn block_ids(
    conn: &Connection,
    id: &str,
    from: u64,
) -> Result<Vec<String>, SessionError> {
    let mut stmt = conn.prepare_cached(
        "SELECT block_id FROM session_blocks WHERE session_id = ?1 AND ord >= ?2 ORDER BY ord",
    )?;
    let rows = stmt.query_map(params![id, int(from)], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

enum Objectives<'a> {
    Kept,
    Set(Option<&'a str>),
}

fn int(n: u64) -> i64 {
    n as i64
}

const PROJECT_COLUMNS: &str = "id, cwd, name";

fn project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HostProject> {
    Ok(HostProject {
        id: row.get(0)?,
        cwd: row.get(1)?,
        name: row.get(2)?,
        ..HostProject::default()
    })
}

pub(super) fn decode_session(id: &str, body: &str) -> Result<HostSession, SessionError> {
    decode(body, || format!("session {id}"))
}

pub(super) fn decode<T: DeserializeOwned>(
    body: &str,
    what: impl FnOnce() -> String,
) -> Result<T, SessionError> {
    serde_json::from_str(body).map_err(|error| {
        SessionError::Store(StoreError::Decode {
            what: format!("{}: {error}", what()),
        })
    })
}

fn encode<T: Serialize>(value: &T, what: impl FnOnce() -> String) -> Result<String, SessionError> {
    serde_json::to_string(value).map_err(|source| SessionError::Encode {
        what: what(),
        source,
    })
}

fn status_name(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Running => "running",
        SessionStatus::Interrupted => "interrupted",
        SessionStatus::Unknown => "unknown",
    }
}
