use serde_json::{Map, Value, json};

use crate::AgentAutomationInput;
use crate::AgentCaller;
use crate::actions::from_backend;
use crate::contract::{AgentAction, AgentFailure};
use crate::service::AgentService;
use crate::start::InheritedModel;
use minicode_kernel::SessionId;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::automations::{AutomationUpsert, AutomationWorkspaceMode as Workspace};
use minicode_protocol::sessions::{HostSession, RuntimeMode};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::TurnGrant;

const RUN_MAY_NOT_SCHEDULE: &str = "automation_run_may_not_schedule";

const WIDER_ACCESS: &str = "automation_wider_access";

const SCHEDULE_FIELDS: [&str; 5] = ["scheduleKind", "time", "minute", "dayOfWeek", "cron"];

const MODEL_FIELDS: [&str; 4] = ["harness", "model", "effort", "modelSettings"];

fn invalid(message: impl Into<String>) -> AgentFailure {
    AgentFailure::new(AgentErrorCode::InvalidInput, message)
}

fn is_remote(cwd: &str) -> bool {
    cwd.starts_with("remote://")
}

fn remote_refused() -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::Unsupported,
        "Agent actions cannot run in a remote project; projects.list marks it execution \
         unsupported",
    )
}

fn caller_of(grant: &TurnGrant) -> AgentCaller {
    AgentCaller {
        app: grant.app,
        session: SessionId(grant.session_id.clone()),
        mode: grant.mode,
    }
}

fn access_rank(mode: RuntimeMode) -> Option<u8> {
    match mode {
        RuntimeMode::Supervised => Some(0),
        RuntimeMode::AutoAcceptEdits => Some(1),
        RuntimeMode::Auto => Some(2),
        RuntimeMode::FullAccess => Some(3),
        RuntimeMode::Unknown => None,
    }
}

fn mode_name(mode: RuntimeMode) -> String {
    serde_json::to_value(mode)
        .ok()
        .and_then(|name| name.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

impl AgentService {
    pub(crate) async fn archive(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        archived: bool,
        request: Option<String>,
    ) -> Result<Value, AgentFailure> {
        if archived && input.get("force") == Some(&Value::Bool(true)) {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "only the user may pass --force to discard unreturned remote worktree changes",
            )
            .with_data(json!({ "reason": "force_user_only" })));
        }
        if archived && let Some(remote) = &self.remote_children {
            let caller = Self::caller_of(grant);
            let id = input
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(reply) = remote
                .archive(&caller, id, false)
                .await
                .map_err(from_backend)?
            {
                return Ok(reply);
            }
        }
        let target = self.archive_target(grant, input, archived).await?;
        self.guard(grant)?;
        let id = SessionId(target.session.id.clone());
        let (updated, affected) = self
            .sessions
            .archive_for_request(&id, archived, grant.clone(), request)
            .await
            .map_err(from_backend)?;
        let mut reply = json!({ "sessionId": id.0, "archived": archived, "affected": affected });
        if !updated.paused_automations.is_empty() {
            reply["pausedAutomations"] = json!(updated.paused_automations);
        }
        Ok(reply)
    }

    async fn archive_target(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        archived: bool,
    ) -> Result<HostSession, AgentFailure> {
        let refused = match self.target(grant, input).await {
            Ok(target) => return Ok(target),
            Err(refused) if archived => return Err(refused),
            Err(refused) => refused,
        };
        let id = input
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let repairs = self
            .automations
            .repairs(grant.app, &grant.session_id)
            .await
            .map_err(from_backend)?;
        if !repairs.iter().any(|target| target == id) {
            return Err(refused);
        }
        self.session(grant.app, id).await.map_err(|_| refused)
    }

    pub(crate) async fn automation_action(
        &self,
        grant: &TurnGrant,
        action: AgentAction,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let caller = caller_of(grant);
        let id = input.get("id").and_then(Value::as_str).unwrap_or_default();
        self.guard(grant)?;
        let automations = &self.automations;
        Ok(match action {
            AgentAction::AutomationsList => {
                json!({ "automations": automations.list(&caller).await.map_err(from_backend)? })
            }
            AgentAction::AutomationsGet => {
                json!(automations.get(&caller, id).await.map_err(from_backend)?)
            }
            AgentAction::AutomationsDelete => {
                automations
                    .delete(&caller, id)
                    .await
                    .map_err(from_backend)?;
                json!({ "ok": true })
            }
            AgentAction::AutomationsRun => {
                json!(automations.run(&caller, id).await.map_err(from_backend)?)
            }
            _ => json!({ "runs": automations.runs(&caller, id).await.map_err(from_backend)? }),
        })
    }

    pub(crate) async fn save_automation(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        if caller.session.automation_id.is_some() {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "A session an automation started can't save automations.",
            )
            .with_data(json!({ "reason": RUN_MAY_NOT_SCHEDULE })));
        }
        let names = |fields: &[&str]| fields.iter().any(|field| input.contains_key(*field));
        if input.contains_key("triggers") && names(&SCHEDULE_FIELDS) {
            return Err(invalid(
                "Use --triggers or the schedule fields (--scheduleKind, --time, --minute, \
                 --dayOfWeek, --cron), not both",
            ));
        }
        let who = caller_of(grant);
        let stored = match input.get("id").and_then(Value::as_str) {
            Some(id) => Some(
                self.automations
                    .get(&who, id)
                    .await
                    .map_err(from_backend)?
                    .definition,
            ),
            None => None,
        };
        if stored.as_ref().is_some_and(|stored| is_remote(&stored.cwd)) {
            return Err(remote_refused());
        }
        if stored.is_none() {
            let missing: Vec<&str> = [
                ("name", input.contains_key("name")),
                ("prompt", input.contains_key("prompt")),
                (
                    "scheduleKind or --triggers",
                    names(&["scheduleKind", "triggers"]),
                ),
            ]
            .iter()
            .filter(|(_, given)| !given)
            .map(|(field, _)| *field)
            .collect();
            if !missing.is_empty() {
                return Err(invalid(format!(
                    "A new automation needs --{}",
                    missing.join(", --")
                )));
            }
        }
        let destination = self.destination(grant, stored.as_ref(), input).await?;
        if destination.is_some() && input.contains_key("projectCwd") {
            return Err(invalid(
                "--projectCwd doesn't apply: a run into a session works in that session's \
                 project. Pass --target new for a new session each run.",
            ));
        }
        let mut parsed: AgentAutomationInput = serde_json::from_value(Value::Object(input.clone()))
            .map_err(|error| invalid(format!("Invalid automation: {error}")))?;
        parsed.destination.clone_from(&destination);
        self.new_session_options(grant, caller, stored.as_ref(), input, &mut parsed)
            .await?;
        within_caller_access(grant, caller, stored.as_ref(), input, &parsed)?;
        self.guard(grant)?;
        let saved = self
            .automations
            .save(&who, parsed)
            .await
            .map_err(from_backend)?;
        Ok(json!(saved))
    }

    async fn destination(
        &self,
        grant: &TurnGrant,
        stored: Option<&AutomationUpsert>,
        input: &Map<String, Value>,
    ) -> Result<Option<String>, AgentFailure> {
        match input.get("target").and_then(Value::as_str) {
            None => Ok(match stored {
                Some(stored) => stored.target_session_id.clone(),
                None => self
                    .automations
                    .targets_creator_by_default(grant.app)
                    .then(|| grant.session_id.clone()),
            }),
            Some("new") => Ok(None),
            Some("self") => Ok(Some(grant.session_id.clone())),
            Some(id) if id == grant.session_id => Ok(Some(id.to_owned())),
            Some(id) => {
                let mut named = Map::new();
                named.insert("sessionId".to_owned(), Value::String(id.to_owned()));
                match self.target(grant, &named).await {
                    Ok(target) => Ok(Some(target.session.id)),
                    Err(refused) => Err(self.unreachable_target(grant, id, refused).await),
                }
            }
        }
    }

    async fn unreachable_target(
        &self,
        grant: &TurnGrant,
        id: &str,
        refused: AgentFailure,
    ) -> AgentFailure {
        match self.session(grant.app, id).await {
            Ok(found) if found.archived => invalid(format!(
                "Session {id} is archived. Unarchive it with sessions unarchive --sessionId {id}, \
                 or pass --target new."
            )),
            Ok(_) => refused,
            Err(_) => AgentFailure::new(
                AgentErrorCode::NotFound,
                format!(
                    "Session {id} was not found. Pass the id of a live session from sessions \
                     list, or --target new."
                ),
            ),
        }
    }

    async fn new_session_options(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        stored: Option<&AutomationUpsert>,
        input: &Map<String, Value>,
        parsed: &mut AgentAutomationInput,
    ) -> Result<(), AgentFailure> {
        let worktree_cwd = input.get("worktreeCwd").and_then(Value::as_str);
        if worktree_cwd.is_some_and(is_remote) {
            return Err(remote_refused());
        }
        let workspace = parsed
            .workspace_mode
            .or(stored.map(|stored| stored.workspace_mode));
        let mode_is = |mode| workspace == Some(mode);
        if worktree_cwd.is_some() && !mode_is(Workspace::Existing) {
            return Err(invalid("worktreeCwd requires workspaceMode existing"));
        }
        if input.contains_key("worktreeBase") && !mode_is(Workspace::Worktree) {
            return Err(invalid("worktreeBase requires workspaceMode worktree"));
        }
        if input.contains_key("projectCwd") {
            let project = self.project(grant, caller, input).await?;
            parsed.project_cwd = Some(project.cwd);
        }
        let names_model = MODEL_FIELDS.iter().any(|field| input.contains_key(*field));
        if stored.is_none() || names_model {
            let project = match (&parsed.project_cwd, stored) {
                (None, Some(stored)) => self.sessions.open_project(stored.cwd.clone()).await,
                (Some(cwd), _) => self.sessions.open_project(cwd.clone()).await,
                (None, None) => self.sessions.project(&caller.project_id).await,
            }
            .map_err(from_backend)?;
            let harness = match &parsed.harness {
                Some(harness) => *harness,
                None => stored.map_or(caller.session.harness, |stored| stored.harness),
            };
            if !self.sessions.harnesses().contains(&harness) {
                return Err(AgentFailure::blocked(
                    "harness_unavailable",
                    format!("{} is not available on this host", harness.as_str()),
                ));
            }
            let inherited = match stored {
                Some(stored) => InheritedModel {
                    harness: stored.harness,
                    model: &stored.model,
                    settings: &stored.model_settings,
                },
                None => InheritedModel::of(&caller.session),
            };
            let (model, settings) = self.model(inherited, &project.id, harness, input).await?;
            parsed.harness = Some(harness);
            parsed.model = Some(model.id);
            parsed.model_settings = Some(settings);
        }
        Ok(())
    }
}

fn within_access(chosen: RuntimeMode, own: RuntimeMode) -> Result<(), AgentFailure> {
    match (access_rank(chosen), access_rank(own)) {
        (Some(chosen), Some(own)) if chosen <= own => Ok(()),
        _ => Err(AgentFailure::new(
            AgentErrorCode::Forbidden,
            format!(
                "This session runs in {} and can't schedule a run in {}, which is wider. The \
                 user can choose it in the app.",
                mode_name(own),
                mode_name(chosen)
            ),
        )
        .with_data(json!({ "reason": WIDER_ACCESS }))),
    }
}

fn within_caller_access(
    grant: &TurnGrant,
    caller: &HostSession,
    stored: Option<&AutomationUpsert>,
    input: &Map<String, Value>,
    parsed: &AgentAutomationInput,
) -> Result<(), AgentFailure> {
    let only_toggles = input.keys().all(|key| key == "id" || key == "enabled");
    if grant.mode == AgentMode::Operator || only_toggles {
        return Ok(());
    }
    let chosen = parsed
        .runtime_mode
        .or(stored.map(|stored| stored.runtime_mode))
        .unwrap_or(caller.session.runtime_mode);
    within_access(chosen, caller.session.runtime_mode)
}
