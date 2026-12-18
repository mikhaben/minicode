use serde_json::{Map, Value, json};

use crate::actions::{self, from_backend};
use crate::contract::AgentFailure;
use crate::service::AgentService;
use minicode_artifacts::ArtifactSave;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::artifacts::{Artifact, ArtifactKind};
use minicode_protocol::sessions::HostSession;
use minicode_sessions::agents::MAX_AGENT_DEPTH;
use minicode_sessions::agents::grants::TurnGrant;

impl AgentService {
    pub(crate) async fn write_artifact(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Value, AgentFailure> {
        let invalid = |message: String| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let kind = match input.get("kind").and_then(Value::as_str) {
            None => None,
            Some("document") => Some(ArtifactKind::Document),
            Some("html") => Some(ArtifactKind::Html),
            Some(other) => {
                return Err(invalid(format!(
                    "Unknown --kind {other}; use document (Markdown) or html (one page)"
                )));
            }
        };
        let title = input.get("title").and_then(Value::as_str);
        if title.is_some_and(|title| title.trim().is_empty()) {
            return Err(invalid("--title must not be blank".to_owned()));
        }
        let body = input
            .get("body")
            .and_then(Value::as_str)
            .map(|body| body.replace("\r\n", "\n").replace('\r', "\n"));
        let save = match input.get("id").and_then(Value::as_str) {
            Some(id) => {
                let current = self.own_artifact(grant, id).await?;
                if title.is_none() && body.is_none() {
                    return Err(invalid(format!(
                        "Nothing to change: minicode-cli artifacts write --id {id} --body-file \
                         <path> [--title <title>]"
                    )));
                }
                if kind.is_some_and(|kind| kind != current.summary.kind) {
                    return Err(invalid(format!(
                        "Artifact {id} is {}; its kind never changes. Write a new one without \
                         --id instead.",
                        current.summary.kind.as_str()
                    )));
                }
                ArtifactSave {
                    id: id.to_owned(),
                    session_id: current.summary.session_id,
                    kind: current.summary.kind,
                    title: title.map_or(current.summary.title, |title| title.trim().to_owned()),
                    body: body.unwrap_or(current.body),
                    source_cwd: current.summary.source_cwd,
                }
            }
            None => {
                let Some(body) = body else {
                    return Err(invalid(
                        "Missing --body. Example: minicode-cli artifacts write --kind document \
                         --title Review --body-file review.md"
                            .to_owned(),
                    ));
                };
                let project = self
                    .sessions
                    .project(&caller.project_id)
                    .await
                    .map_err(from_backend)?;
                ArtifactSave {
                    id: format!("artifact-{}-{request_id}", caller.session.id),
                    session_id: caller.session.id.clone(),
                    kind: kind.unwrap_or(ArtifactKind::Document),
                    title: title.map_or_else(
                        || actions::note_title(&body),
                        |title| title.trim().to_owned(),
                    ),
                    body,
                    source_cwd: Some(project.cwd),
                }
            }
        };
        self.guard(grant)?;
        let (saved, created) = self.artifacts.save(save).await.map_err(from_backend)?;
        let id = saved.summary.id;
        Ok(json!({
            "id": id,
            "kind": saved.summary.kind,
            "title": saved.summary.title,
            "sessionId": saved.summary.session_id,
            "created": created,
            "chars": saved.body.chars().count(),
            "next": format!(
                "Minicode shows it in this session's Overview; mention it in your reply instead of \
                 repeating it. Revise it: minicode-cli artifacts write --id {id} --body-file <path>"
            ),
        }))
    }

    pub(crate) async fn list_artifacts(&self, grant: &TurnGrant) -> Result<Value, AgentFailure> {
        let listed = self
            .artifacts
            .list(grant.app, &grant.session_id)
            .await
            .map_err(from_backend)?;
        self.guard(grant)?;
        let rows: Vec<Value> = listed
            .iter()
            .map(|artifact| {
                json!({
                    "id": artifact.id,
                    "kind": artifact.kind,
                    "title": artifact.title,
                    "sessionId": artifact.session_id,
                    "updatedAt": artifact.updated_at,
                })
            })
            .collect();
        let mut result = json!({ "artifacts": rows });
        if listed.is_empty() {
            result["next"] = json!(
                "None yet. Save one: minicode-cli artifacts write --kind document --title <title> \
                 --body-file <path>"
            );
        }
        Ok(result)
    }

    pub(crate) async fn read_artifact(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let id = input.get("id").and_then(Value::as_str).unwrap_or_default();
        let artifact = self.artifacts.get(id).await.map_err(from_backend)?;
        let mut reachable = None;
        if let Some(artifact) = artifact {
            let mut at = Some(artifact.summary.session_id.clone());
            for _ in 0..=MAX_AGENT_DEPTH {
                let Some(session) = at else {
                    break;
                };
                if session == grant.session_id {
                    reachable = Some(artifact);
                    break;
                }
                at = self.parent_of(&session).await?;
            }
        }
        let artifact = reachable.ok_or_else(|| not_found(id))?;
        self.guard(grant)?;
        Ok(serde_json::to_value(artifact).unwrap_or(Value::Null))
    }

    async fn own_artifact(&self, grant: &TurnGrant, id: &str) -> Result<Artifact, AgentFailure> {
        self.artifacts
            .get(id)
            .await
            .map_err(from_backend)?
            .filter(|artifact| artifact.summary.session_id == grant.session_id)
            .ok_or_else(|| not_found(id))
    }
}

fn not_found(id: &str) -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::NotFound,
        format!("No artifact {id} here; minicode-cli artifacts list names the ones you can reach"),
    )
}
