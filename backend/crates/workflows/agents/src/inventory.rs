use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

use crate::actions::from_backend;
use crate::active::is_active;
use crate::contract::AgentFailure;
use crate::service::{AgentService, text, to_value};
use crate::start::EFFORT_SETTINGS;
use crate::store::AgentStore;
use minicode_protocol::AppId;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::presentation::{OpenSessionParams, PresentationIntent, SessionViewParams};
use minicode_protocol::sessions::{HostSession, HostSessionSummary, TurnState};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::TurnGrant;
use minicode_sessions::agents::interactions::{InteractionKind, pending_interaction};
use minicode_sessions::decide::is_draft;
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SessionStore;
use minicode_transcript::session::session_needs_input;

const SESSIONS_PAGE: i64 = 20;
const SESSIONS_PAGE_MAX: i64 = 100;

struct Cursor {
    updated_at: i64,
    id: String,
}

impl Cursor {
    fn parse(text: &str) -> Result<Cursor, AgentFailure> {
        text.split_once(':')
            .and_then(|(updated_at, id)| {
                Some(Cursor {
                    updated_at: updated_at.parse().ok()?,
                    id: (!id.is_empty()).then(|| id.to_owned())?,
                })
            })
            .ok_or_else(|| {
                AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    "before must be a nextBefore from sessions list",
                )
            })
    }

    fn of(summary: &HostSessionSummary) -> String {
        format!("{}:{}", summary.updated_at, summary.id)
    }

    fn before(&self, summary: &HostSessionSummary) -> bool {
        (summary.updated_at, std::cmp::Reverse(summary.id.as_str()))
            < (self.updated_at, std::cmp::Reverse(self.id.as_str()))
    }
}

fn page_limit(input: &Map<String, Value>) -> Result<usize, AgentFailure> {
    let limit = input
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(SESSIONS_PAGE);
    if limit > SESSIONS_PAGE_MAX {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "The page is too long: sessions_list_limit={SESSIONS_PAGE_MAX}, asked for {limit}"
            ),
        ));
    }
    usize::try_from(limit)
        .ok()
        .filter(|limit| *limit > 0)
        .ok_or_else(|| AgentFailure::new(AgentErrorCode::InvalidInput, "limit must be 1 or more"))
}

fn page(
    mut summaries: Vec<HostSessionSummary>,
    before: Option<&Cursor>,
    limit: usize,
) -> (Vec<String>, Option<String>) {
    summaries.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let (live, settled): (Vec<_>, Vec<_>) = summaries.into_iter().partition(is_active);
    let settled: Vec<_> = settled
        .into_iter()
        .filter(|summary| before.is_none_or(|cursor| cursor.before(summary)))
        .collect();
    let next = (settled.len() > limit).then(|| Cursor::of(&settled[limit - 1]));
    let live = live.into_iter().filter(|_| before.is_none());
    let ids = live
        .chain(settled.into_iter().take(limit))
        .map(|summary| summary.id)
        .collect();
    (ids, next)
}

struct ProjectRow {
    cwd: String,
    name: String,
    sessions: usize,
    last_activity: Option<i64>,
    remote: bool,
    listed: bool,
}

impl AgentService {
    pub(crate) async fn inspect(
        &self,
        session: &HostSession,
        viewer: &str,
    ) -> Result<Value, AgentFailure> {
        use minicode_protocol::settings::SettingKey;
        let provider = self
            .sessions
            .quota_account_provider(session.session.harness);
        let models = if session.session.fallback_disabled {
            json!([])
        } else if session.session.fallback_models.is_empty() {
            self.settings
                .get(SettingKey::ModelsFallbacks)
                .await
                .map_err(from_backend)?
        } else {
            json!(session.session.fallback_models)
        };
        let rotation = if let Some(name) = provider {
            self.settings
                .get(SettingKey::AccountsAutoRotate)
                .await
                .map_err(from_backend)?
                .get(name)
                .and_then(Value::as_bool)
        } else {
            None
        };
        let session = session.clone();
        let viewer = viewer.to_owned();
        let remote_db = self.remote_db.clone();
        let mut detail = self
            .sessions
            .store()
            .read(move |conn| {
                Ok(AgentStore::with_remote(conn, remote_db.as_deref())
                    .inspection(&session, &viewer)?)
            })
            .await?;
        detail["recovery"]["effectiveFallbackModels"] = models;
        detail["recovery"]["accountRotationEnabled"] = json!(rotation);
        Ok(detail)
    }
    pub(crate) async fn project_inventory(&self, owner: AppId) -> Result<Value, AgentFailure> {
        let rows = SessionStore::read(self.sessions.store(), move |conn| {
            let mut rows = Vec::new();
            let catalog = minicode_organization::catalog(conn, owner.as_str())
                .map_err(|error| SessionError::Wire(error.into()))?;
            for project in catalog {
                let sessions = SessionStore::summaries(conn, owner, &project.id, false)?;
                rows.push(ProjectRow {
                    remote: project.cwd.starts_with("remote://"),
                    listed: !project.unlisted,
                    last_activity: sessions.iter().map(|summary| summary.updated_at).max(),
                    sessions: sessions.len(),
                    cwd: project.cwd,
                    name: project.label.unwrap_or(project.name),
                });
            }
            Ok(rows)
        })
        .await
        .map_err(|error| from_backend(error.into()))?;
        let mut projects = Vec::with_capacity(rows.len());
        for row in rows {
            let availability = if row.remote {
                "unknown"
            } else {
                match tokio::fs::metadata(&row.cwd).await {
                    Ok(meta) if meta.is_dir() => "available",
                    _ => "missing",
                }
            };
            let supported = !row.remote && availability != "missing";
            let mut project = json!({
                "cwd": row.cwd,
                "name": row.name,
                "sessions": row.sessions,
                "remote": row.remote,
                "listed": row.listed,
                "availability": availability,
                "execution": if supported { "supported" } else { "unsupported" },
            });
            if let Some(at) = row.last_activity {
                project["lastActivity"] = json!(at);
            }
            projects.push(project);
        }
        Ok(json!({ "complete": true, "projects": projects }))
    }

    pub(crate) async fn list(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        caller: &HostSession,
    ) -> Result<Value, AgentFailure> {
        let project = match grant.mode {
            AgentMode::Operator if input.contains_key("projectCwd") => {
                let project = self.project(grant, caller, input).await?;
                self.guard(grant)?;
                Some(project.id)
            }
            _ => None,
        };
        let limit = page_limit(input)?;
        let before = input
            .get("before")
            .and_then(Value::as_str)
            .map(Cursor::parse)
            .transpose()?;
        let parent = (grant.mode == AgentMode::Orchestrate).then(|| grant.session_id.clone());
        let owner = grant.app;
        let project_filter = project.clone();
        let mut summaries = SessionStore::read(self.sessions.store(), move |conn| {
            let agents = AgentStore::new(conn);
            let child_ids: Option<HashSet<String>> = match parent.as_deref() {
                Some(parent_id) => Some(agents.children(parent_id)?.into_iter().collect()),
                None => None,
            };
            let mut summaries = Vec::new();
            for listed in SessionStore::projects(conn)? {
                if project_filter
                    .as_ref()
                    .is_some_and(|project| *project != listed.id)
                {
                    continue;
                }
                for summary in SessionStore::summaries(conn, owner, &listed.id, false)? {
                    let reached = child_ids
                        .as_ref()
                        .is_none_or(|children| children.contains(&summary.id));
                    if reached {
                        summaries.push(summary);
                    }
                }
            }
            Ok(summaries)
        })
        .await
        .map_err(|error| from_backend(error.into()))?;
        let total = summaries.len();
        let include_archived = input.get("archived") == Some(&Value::Bool(true));
        if !include_archived {
            summaries.retain(|summary| !summary.archived);
        }
        let mut archived_omitted = total - summaries.len();
        let (ids, next_before) = page(summaries, before.as_ref(), limit);
        let mut sessions = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(value) = self.session(grant.app, &id).await {
                sessions.push(self.describe(&value, &grant.session_id).await?);
            }
        }
        if before.is_none()
            && project.is_none()
            && let Some(remote) = &self.remote_children
        {
            let caller = Self::caller_of(grant);
            let listed = remote.list(&caller, true).await.map_err(from_backend)?;
            for item in listed {
                let is_archived = item
                    .get("archived")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if is_archived && !include_archived {
                    archived_omitted += 1;
                    continue;
                }
                sessions.push(item);
            }
        }
        let mut reply = json!({ "sessions": sessions, "archivedOmitted": archived_omitted });
        if let Some(next) = next_before {
            reply["nextBefore"] = json!(next);
        }
        Ok(reply)
    }

    pub(crate) async fn describe(
        &self,
        value: &HostSession,
        viewer: &str,
    ) -> Result<Value, AgentFailure> {
        let (id, project_id) = (value.session.id.clone(), value.project_id.clone());
        let read = value.clone();
        let viewer = viewer.to_owned();
        let remote_db = self.remote_db.clone();
        let (project_cwd, created, turn, work, team) =
            SessionStore::read(self.sessions.store(), move |conn| {
                let project = SessionStore::project(conn, &project_id)?;
                let agents = AgentStore::with_remote(conn, remote_db.as_deref());
                let created = agents.creation(&id)?;
                let turn = agents.latest_turn(&id)?;
                let work =
                    agents.work_status(&read, session_needs_input(&read.session), &viewer)?;
                let team = agents.team_name(&id)?;
                Ok((project.cwd, created, turn, work, team))
            })
            .await
            .map_err(|error| from_backend(error.into()))?;
        let session = &value.session;
        let state = match turn {
            Some(turn) => to_value(turn.state),
            None if value.run_id.is_some() => to_value(TurnState::Unknown),
            None => to_value(TurnState::Idle),
        };
        let effort = EFFORT_SETTINGS
            .iter()
            .find_map(|key| session.model_settings.get(*key));
        let mut described = json!({
            "sessionId": session.id,
            "name": session.title,
            "harness": session.harness,
            "model": session.model,
            "state": state,
            "workState": work.state,
            "workReason": work.reason,
            "nextAction": work.next_action,
            "cwd": session.cwd,
            "updatedAt": value.updated_at,
        });
        if let Some(effort) = effort {
            described["effort"] = json!(effort);
        }
        if project_cwd != session.cwd {
            described["projectCwd"] = json!(project_cwd);
        }
        if let Some(created) = created.as_ref().filter(|created| created.depth > 0) {
            described["depth"] = json!(created.depth);
            described["canStartAgents"] = json!(created.may_orchestrate);
        }
        if value.archived {
            described["archived"] = json!(true);
        }
        if session.blocks.iter().any(|block| is_draft(block)) {
            described["hasDraft"] = json!(true);
        }
        if let Some(parent) = created.and_then(|created| created.parent_id) {
            described["parentId"] = json!(parent);
        }
        if let Some(team_name) = team {
            described["team"] = json!(team_name);
        }
        if let Some(run) = &value.run_id {
            described["turnId"] = json!(run);
        }
        if let Some(pending) = self.pending(value) {
            described["pending"] = pending;
        }
        Ok(described)
    }

    fn pending(&self, value: &HostSession) -> Option<Value> {
        value.run_id.as_ref()?;
        let pending = pending_interaction(&value.session)?;
        let mut described = json!({
            "kind": pending.kind.as_str(),
            "label": pending.label,
            "waitingFor": "user",
        });
        if let Some(question) = &value.session.pending_question
            && pending.kind == InteractionKind::Question
        {
            described["questions"] = to_value(&question.questions);
        }
        Some(described)
    }

    pub(crate) async fn focus(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let target = self.target(grant, input).await?;
        let id = target.session.id.clone();
        self.present(
            grant,
            PresentationIntent::FocusSession(SessionViewParams {
                session_id: id.clone(),
            }),
        )?;
        let mut result = json!({ "sessionId": id, "focused": true });
        if let Some(parent) = self.parent_of(&id).await? {
            result["inspectorOf"] = json!(parent);
        }
        Ok(result)
    }

    pub(crate) async fn close(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let target = self.target(grant, input).await?;
        let id = target.session.id.clone();
        if self.parent_of(&id).await?.is_some() {
            return Ok(json!({ "sessionId": id, "closed": false, "reason": "attached" }));
        }
        self.present(
            grant,
            PresentationIntent::CloseSession(SessionViewParams {
                session_id: id.clone(),
            }),
        )?;
        Ok(json!({ "sessionId": id, "closed": true }))
    }

    pub(crate) fn place(
        &self,
        grant: &TurnGrant,
        params: OpenSessionParams,
        reveal: bool,
    ) -> Value {
        let id = params.session_id.clone();
        let opened = self
            .present(grant, PresentationIntent::OpenSession(params))
            .and_then(|()| match reveal {
                true => self.present(
                    grant,
                    PresentationIntent::FocusSession(SessionViewParams { session_id: id }),
                ),
                false => Ok(()),
            });
        match opened {
            Ok(()) => json!({ "ok": true }),
            Err(failure) => {
                let mut placement = json!({
                    "ok": false,
                    "code": failure.code,
                    "error": failure.message,
                });
                if let Some(data) = failure.data {
                    placement["data"] = data;
                }
                placement
            }
        }
    }

    fn present(&self, grant: &TurnGrant, intent: PresentationIntent) -> Result<(), AgentFailure> {
        self.guard(grant)?;
        if !self.presentation.listened(grant.app) {
            return Err(
                AgentFailure::new(AgentErrorCode::Unsupported, "No Minicode app is open")
                    .with_data(json!({ "reason": "no_desktop_attached" })),
            );
        }
        self.presentation.publish(grant.app, intent);
        Ok(())
    }
}

pub(crate) fn optional_text(input: &Map<String, Value>, key: &str) -> Option<String> {
    input.contains_key(key).then(|| text(input, key))
}

pub(crate) fn settings_of(input: &Map<String, Value>) -> Option<BTreeMap<String, String>> {
    match input.get("modelSettings") {
        None => Some(BTreeMap::new()),
        Some(settings) => settings
            .as_object()?
            .iter()
            .map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, status: &str, updated_at: i64) -> HostSessionSummary {
        serde_json::from_value(json!({
            "id": id,
            "projectId": "p1",
            "revision": 1,
            "status": status,
            "createdAt": 1000,
            "updatedAt": updated_at,
            "title": id,
            "harness": "claude",
            "cwd": "/repo",
            "model": "claude:sonnet-5",
            "runtimeMode": "supervised",
        }))
        .unwrap()
    }

    #[test]
    fn page_walks_a_thousand_settled_children_with_twenty_live_on_page_one() {
        let mut all = Vec::with_capacity(1_020);
        for i in 0..20 {
            all.push(summary(&format!("live-{i:02}"), "running", 50_000 + i));
        }
        for i in 0..1_000 {
            all.push(summary(&format!("settled-{i:04}"), "idle", 1_000 + (i / 4)));
        }
        let mut seen = HashSet::new();
        let mut pages = 0usize;
        let mut cursor = None;
        loop {
            let (ids, next) = page(all.clone(), cursor.as_ref(), 100);
            pages += 1;
            if pages == 1 {
                assert_eq!(ids.len(), 120);
                assert!(ids[..20].iter().all(|id| id.starts_with("live-")));
            } else {
                assert!(ids.len() <= 100);
                assert!(ids.iter().all(|id| id.starts_with("settled-")));
            }
            for id in ids {
                assert!(seen.insert(id.clone()), "duplicate paginated session {id}");
            }
            match next {
                Some(token) => cursor = Some(Cursor::parse(&token).unwrap()),
                None => break,
            }
        }
        assert_eq!(pages, 10);
        assert_eq!(seen.len(), 1_020);
    }
}
