use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::RemoteStartInput;
use crate::actions::{self, TITLE_CHARS, from_backend};
use crate::contract::AgentFailure;
use crate::inventory::{optional_text, settings_of};
use crate::service::AgentService;
use crate::store::AgentStore;
use minicode_kernel::testing;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::presentation::{OpenSessionParams, SessionPlacement};
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, AgentModel, AttrValue, HostSession, RuntimeMode, Session,
    SessionStatus, SessionsCreate, SessionsDraft, SessionsSend,
};
use minicode_protocol::settings::{LastUsedModel, ModelDefaults, SettingKey};
use minicode_protocol::worktrees::WorktreesCreateParams;
use minicode_protocol::{AppId, HarnessId, Method};
use minicode_runtime::storage::StorageUse;
use minicode_sessions::agents::grants::TurnGrant;
use minicode_sessions::agents::{
    AgentMode, CreationKind, MAX_AGENT_DEPTH, MAX_LIVE_CHILDREN, NewCreation,
};
use minicode_sessions::api::CommandContext;
use minicode_sessions::store::SessionStore;
use minicode_transcript::agent_app::agent_turn_text;
use minicode_transcript::models::{ModelOverlay, resolve_model};

pub(crate) const EFFORT_SETTINGS: [&str; 5] = [
    "effort",
    "reasoning",
    "reasoningEffort",
    "thinking",
    "variant",
];

const WORKTREE_BRANCH_PREFIX: &str = "mc/";

const AFTER_CREATE: &str = "agents.start_after_create";

const WORKTREE_CWD_CHARS: usize = 4096;

const MASCOT_BYTES: usize = 32;

const MASCOTS: [&str; 10] = [
    "invader", "ghost", "robot", "cat", "skull", "crab", "mushroom", "rocket", "dino", "frog",
];

const ADJECTIVES: [&str; 16] = [
    "Bold", "Brave", "Bright", "Calm", "Clever", "Eager", "Gentle", "Happy", "Jolly", "Keen",
    "Kind", "Lucky", "Merry", "Nimble", "Quick", "Swift",
];

#[derive(Debug, PartialEq, Eq)]
struct Presentation {
    title: Option<String>,
    mascot: Option<String>,
}

fn presentation(
    input: &Map<String, Value>,
    attached: bool,
    pick: &mut dyn FnMut(usize) -> usize,
) -> Result<Presentation, AgentFailure> {
    let title = match input.get("name").and_then(Value::as_str) {
        Some(name) if name.trim().is_empty() || name.chars().count() > TITLE_CHARS => {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "name must be nonempty and at most 200 characters",
            ));
        }
        Some(name) => Some(name.trim().to_owned()),
        None => None,
    };
    let mascot = input
        .get("mascot")
        .and_then(Value::as_str)
        .filter(|mascot| is_mascot_id(mascot))
        .map(str::to_owned);
    if !attached {
        return Ok(Presentation { title, mascot });
    }
    let mascot = mascot.unwrap_or_else(|| MASCOTS[pick(MASCOTS.len())].to_owned());
    let title = title.unwrap_or_else(|| {
        let adjective = ADJECTIVES[pick(ADJECTIVES.len())];
        let mut label = mascot.chars();
        let label: String = label
            .next()
            .map(|first| first.to_ascii_uppercase())
            .into_iter()
            .chain(label)
            .collect();
        format!("{adjective} {label}")
    });
    Ok(Presentation {
        title: Some(title),
        mascot: Some(mascot),
    })
}

fn uuid_pick(n: usize) -> usize {
    (Uuid::new_v4().as_u128() % n as u128) as usize
}

#[derive(Clone, Copy)]
pub(crate) struct InheritedModel<'a> {
    pub harness: HarnessId,
    pub model: &'a str,
    pub settings: &'a BTreeMap<String, String>,
}

impl InheritedModel<'_> {
    pub(crate) fn of(session: &Session) -> InheritedModel<'_> {
        InheritedModel {
            harness: session.harness,
            model: &session.model,
            settings: &session.model_settings,
        }
    }
}

impl AgentService {
    pub(crate) async fn start(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Value, AgentFailure> {
        let invalid = |message: &str| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let body = actions::prompt(input.get("prompt"))?;
        if grant.app == AppId::MINICODE {
            self.check_tree(&grant.session_id).await?;
            self.check_after(grant, input, &body, request_id).await?;
        }
        self.storage
            .admit(StorageUse::AgentSession)
            .map_err(from_backend)?;
        let attached = grant.mode == AgentMode::Orchestrate;
        if input.contains_key("on") {
            let depth = if attached {
                let id = grant.session_id.clone();
                let parent = self
                    .sessions
                    .store()
                    .read(move |conn| Ok(AgentStore::new(conn).creation(&id)?))
                    .await?;
                parent.map_or(0, |parent| parent.depth) + 1
            } else {
                0
            };
            if depth > MAX_AGENT_DEPTH {
                return Err(AgentFailure::new(
                    AgentErrorCode::Limit,
                    format!(
                        "Attached agents nest too deep: max_agent_depth={MAX_AGENT_DEPTH}, asked \
                         for {depth}"
                    ),
                ));
            }
            if attached {
                self.check_live_children_limit(grant).await?;
            }
            return self
                .start_remote(grant, caller, input, &body, (request_id, attached))
                .await;
        }
        let team = match input.get("team").and_then(Value::as_str) {
            Some(raw) => {
                if !attached || grant.app != AppId::MINICODE {
                    return Err(AgentFailure::new(
                        AgentErrorCode::Forbidden,
                        "sessions start --team applies only to Minicode parent sessions starting \
                         attached children",
                    ));
                }
                Some(crate::service::team::validate_team_name(raw)?)
            }
            None => None,
        };
        let shown = presentation(input, attached, &mut uuid_pick)?;
        let project = self.project(grant, caller, input).await?;
        self.guard(grant)?;
        let depth = if attached {
            let id = grant.session_id.clone();
            let parent = self
                .sessions
                .store()
                .read(move |conn| Ok(AgentStore::new(conn).creation(&id)?))
                .await?;
            parent.map_or(0, |parent| parent.depth) + 1
        } else {
            0
        };
        if depth > MAX_AGENT_DEPTH {
            return Err(AgentFailure::new(
                AgentErrorCode::Limit,
                format!(
                    "Attached agents nest too deep: max_agent_depth={MAX_AGENT_DEPTH}, asked for \
                     {depth}"
                ),
            ));
        }
        if attached {
            self.check_live_children_limit(grant).await?;
        }
        let placement = match input.get("placement").and_then(Value::as_str) {
            None => None,
            Some("tab") => Some(SessionPlacement::Tab),
            Some("right") => Some(SessionPlacement::Right),
            Some("down") => Some(SessionPlacement::Down),
            Some(_) => return Err(invalid("placement must be tab, right or down")),
        };
        let split = matches!(
            placement,
            Some(SessionPlacement::Right | SessionPlacement::Down)
        );
        if input.contains_key("besideSessionId") && !split {
            return Err(invalid("besideSessionId requires placement right or down"));
        }
        if let Some(beside) = optional_text(input, "besideSessionId") {
            let mut named = Map::new();
            named.insert("sessionId".to_owned(), Value::String(beside));
            self.target(grant, &named).await?;
        }
        let harness = match input.get("harness") {
            None => caller.session.harness,
            Some(harness) => serde_json::from_value::<HarnessId>(harness.clone())
                .ok()
                .ok_or_else(|| {
                    invalid("Unknown harness; run models.list for available providers")
                })?,
        };
        if !self.sessions.harnesses().contains(&harness) {
            return Err(AgentFailure::blocked(
                "harness_unavailable",
                format!("{} is not available on this host", harness.as_str()),
            ));
        }
        let inherited = InheritedModel::of(&caller.session);
        let (model, settings) = self.model(inherited, &project.id, harness, input).await?;
        let runtime_mode = match input.get("runtimeMode") {
            Some(mode) if !attached => serde_json::from_value::<RuntimeMode>(mode.clone())
                .ok()
                .filter(|mode| *mode != RuntimeMode::Unknown)
                .ok_or_else(|| invalid("Invalid runtimeMode"))?,
            _ => caller.session.runtime_mode,
        };
        let worktree = match input.get("workspaceMode").and_then(Value::as_str) {
            None | Some("current") => false,
            Some("worktree") => true,
            Some(_) => return Err(invalid("workspaceMode must be current or worktree")),
        };
        if input.contains_key("worktreeBase") && !worktree {
            return Err(invalid("worktreeBase requires workspaceMode worktree"));
        }
        let named_cwd = optional_text(input, "worktreeCwd");
        if named_cwd.is_some() && worktree {
            return Err(invalid("worktreeCwd requires workspaceMode current"));
        }
        if named_cwd.as_deref().is_some_and(|cwd| {
            cwd.trim().is_empty() || cwd.contains('\0') || cwd.chars().count() > WORKTREE_CWD_CHARS
        }) {
            return Err(invalid("Invalid worktreeCwd"));
        }
        let mut cwd = named_cwd
            .or_else(|| (!input.contains_key("projectCwd")).then(|| caller.session.cwd.clone()));
        let mut auto_branch = None;
        self.guard(grant)?;
        if worktree {
            let suffix: String = Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect();
            let params = WorktreesCreateParams {
                project_id: project.id.clone(),
                branch: format!("{WORKTREE_BRANCH_PREFIX}{suffix}"),
                base: Some(
                    input
                        .get("worktreeBase")
                        .and_then(Value::as_str)
                        .unwrap_or("HEAD")
                        .to_owned(),
                ),
                existing: Some(false),
                cwd: cwd.clone(),
                app: None,
            };
            let still_allowed = || self.still_allowed(grant);
            let created = self
                .worktrees
                .create_allowed(params, &still_allowed, &CancellationToken::new())
                .await
                .map_err(|error| {
                    let needs_checkout = error.reason.as_deref() == Some("not_a_repository");
                    let mut failure = from_backend(error);
                    if needs_checkout {
                        failure.message.push_str(&format!(". To create a worktree from {}, pass --projectCwd <absolute Git checkout>. For an existing worktree also pass --worktreeCwd <absolute worktree>.", project.cwd));
                    }
                    failure
                })?;
            let tree = created.worktree;
            if self.guard(grant).is_err() {
                return Err(AgentFailure::new(
                    AgentErrorCode::Unauthorized,
                    format!(
                        "No active Minicode agent turn; created worktree {}, branch {}; no \
                         session was created",
                        tree.path,
                        tree.branch.as_deref().unwrap_or("(detached)")
                    ),
                ));
            }
            cwd = Some(tree.path);
            auto_branch = tree.branch;
        }
        let draft = input.get("draft") == Some(&Value::Bool(true));
        let orchestrate = input.get("allowAgents") == Some(&Value::Bool(true));
        let mut presentation = Map::new();
        if let Some(title) = &shown.title {
            presentation.insert("title".to_owned(), Value::String(title.clone()));
        }
        let create = json!({
            "projectId": project.id,
            "harness": harness,
            "model": model.id,
            "modelSettings": settings,
            "runtimeMode": runtime_mode,
            "worktreeCwd": cwd,
            "autoWorktreeBranch": auto_branch,
            "presentation": (!presentation.is_empty()).then_some(Value::Object(presentation)),
        });
        let mut module_attrs = BTreeMap::new();
        if let Some(mascot) = shown.mascot.clone() {
            module_attrs.insert("mascot".to_owned(), AttrValue::Text(mascot));
        }
        if let Some(team_name) = team.clone() {
            module_attrs.insert("team".to_owned(), AttrValue::Text(team_name));
        }
        let module = (!module_attrs.is_empty())
            .then(|| self.attributes.creation(module_attrs))
            .transpose()
            .map_err(|error| from_backend(error.into()))?;
        let ctx = CommandContext {
            module,
            creation: Some(NewCreation {
                creator_id: grant.session_id.clone(),
                creator_harness: caller.session.harness,
                kind: if attached {
                    CreationKind::Attached
                } else {
                    CreationKind::Tab
                },
                depth,
                may_orchestrate: orchestrate,
                reports_at_creation: attached || input.get("watch") != Some(&Value::Bool(false)),
            }),
            ..Self::command_context(grant)
        };
        self.guard(grant)?;
        let made = cwd.clone().filter(|_| worktree);
        let created = self
            .sessions
            .command(SessionsCreate::NAME, create, ctx)
            .await
            .map_err(|error| {
                let mut failure = from_backend(error);
                if let Some(path) = &made {
                    failure.message = format!(
                        "{}; created worktree {path}; no session was created",
                        failure.message
                    );
                }
                failure
            })?;
        let id = created.session_id;
        if testing::pause_armed(AFTER_CREATE) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_CREATE)).await;
        }
        let usage = if grant.app == AppId::MINICODE {
            Some(self.account_usage.launch(&model).await)
        } else {
            None
        };
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Task,
            from: grant.session_id.clone(),
            to: id.clone(),
            generation: Some(1),
            request_id: Some(request_id.to_owned()),
            body: body.clone(),
            exchange_id: self.caller_exchange(grant).await,
            ..AgentMessage::default()
        };
        let naming_it = |mut failure: AgentFailure| {
            failure.message = format!(
                "{}; created session {id}, which has no {} yet",
                failure.message,
                if draft { "draft" } else { "task" }
            );
            failure
        };
        self.guard(grant).map_err(naming_it)?;
        let deferred = if input.contains_key("after") {
            Some(message)
        } else {
            let (method, params, messages) = if draft {
                let params = json!({ "sessionId": id, "text": body });
                (SessionsDraft::NAME, params, Vec::new())
            } else {
                let text = agent_turn_text(std::slice::from_ref(&message));
                let params = json!({ "sessionId": id, "text": text });
                (SessionsSend::NAME, params, vec![message])
            };
            let ctx = CommandContext {
                messages,
                ..Self::command_context(grant)
            };
            self.sessions
                .command(method, params, ctx)
                .await
                .map_err(|error| naming_it(from_backend(error)))?;
            None
        };
        let checkout = self
            .session(grant.app, &id)
            .await
            .map(|value| value.session.cwd);
        let effort = EFFORT_SETTINGS
            .iter()
            .find_map(|key| settings.get(*key))
            .cloned();
        let mut result = json!({
            "sessionId": id,
            "cwd": checkout.unwrap_or_else(|_| cwd.unwrap_or(project.cwd)),
            "harness": harness,
            "model": model.id,
        });
        if let Some(usage) = usage {
            result["usage"] = usage;
        }
        if let Some(effort) = effort {
            result["effort"] = json!(effort);
        }
        if !settings.is_empty() {
            result["settings"] = json!(settings);
        }
        if let Some(title) = shown.title {
            result["name"] = Value::String(title);
        }
        if let Some(mascot) = shown.mascot {
            result["mascot"] = Value::String(mascot);
        }
        if let Some(team_name) = team {
            result["team"] = Value::String(team_name);
        }
        let watched = attached || input.get("watch") != Some(&Value::Bool(false));
        result["next"] = json!(match (draft, watched) {
            (true, _) => format!("Saved as a draft in {id}; nothing runs until someone sends it."),
            (false, true) => format!(
                "Working. Its outcome arrives here as <minicode kind=\"outcome\"> when its turn \
                 ends, so don't poll. Follow up: minicode-cli sessions send --to {id} \
                 --prompt <text>"
            ),
            (false, false) => format!(
                "Working, unwatched. Check on it: minicode-cli sessions get --sessionId {id}"
            ),
        });
        if let Some(message) = deferred {
            return self
                .assign_after(grant, input, request_id, message, result)
                .await
                .map_err(naming_it);
        }
        if !attached {
            result["submitted"] = Value::Bool(!draft);
            result["draft"] = Value::Bool(draft);
            let reveal = input.get("reveal") == Some(&Value::Bool(true));
            if self.presentation.listened(grant.app) || placement.is_some() || reveal {
                let beside = split.then(|| {
                    optional_text(input, "besideSessionId")
                        .unwrap_or_else(|| grant.session_id.clone())
                });
                let placement = match placement {
                    None | Some(SessionPlacement::Tab) if reveal => SessionPlacement::Tab,
                    None | Some(SessionPlacement::Tab) => SessionPlacement::Background,
                    Some(split) => split,
                };
                let open = OpenSessionParams {
                    session_id: id.clone(),
                    placement: Some(placement),
                    beside_session_id: beside,
                    project: None,
                };
                result["placement"] = self.place(grant, open, reveal);
            }
        }
        Ok(result)
    }

    async fn check_live_children_limit(&self, grant: &TurnGrant) -> Result<(), AgentFailure> {
        let parent_id = grant.session_id.clone();
        let remote_db = self.remote_db.clone();
        let total = SessionStore::read(self.sessions.store(), move |conn| {
            let agents = AgentStore::new(conn);
            let local_children = agents.children(&parent_id)?;
            let mut live_local = 0_usize;
            for child_id in local_children {
                if let Some(summary) = SessionStore::summary(conn, &child_id)?
                    && summary.status == SessionStatus::Running
                {
                    live_local += 1;
                }
            }
            let live_remote = match remote_db.as_deref() {
                Some(db) => db.live_child_count(conn, &parent_id)?,
                None => 0,
            };
            Ok(live_local + live_remote)
        })
        .await
        .map_err(|error| from_backend(error.into()))?;
        if total >= MAX_LIVE_CHILDREN {
            return Err(AgentFailure::new(
                AgentErrorCode::Limit,
                format!(
                    "Too many attached agents run at once; wait for one to finish: \
                     max_live_children={MAX_LIVE_CHILDREN}, asked for {}",
                    total + 1
                ),
            )
            .with_data(json!({ "reason": "live_children" })));
        }
        Ok(())
    }

    async fn start_remote(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
        body: &str,
        (request_id, attached): (&str, bool),
    ) -> Result<Value, AgentFailure> {
        const ALLOWED_REMOTE_FIELDS: [&str; 7] = [
            "on",
            "prompt",
            "name",
            "harness",
            "model",
            "effort",
            "modelSettings",
        ];
        for key in input.keys() {
            if !ALLOWED_REMOTE_FIELDS.contains(&key.as_str()) {
                return Err(AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    format!(
                        "--{key} is not allowed with --on; only --on, --prompt, --name, \
                         --harness, --model, --effort and --modelSettings are supported"
                    ),
                ));
            }
        }
        let shown = presentation(input, attached, &mut uuid_pick)?;
        let machine = input
            .get("on")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    "--on must be a machine name or id",
                )
            })?
            .to_owned();
        let Some(remote) = &self.remote_children else {
            return Err(AgentFailure::new(
                AgentErrorCode::Unsupported,
                "remote subagents are not available on this daemon",
            ));
        };
        let harness = match input.get("harness") {
            None => caller.session.harness,
            Some(harness) => serde_json::from_value::<HarnessId>(harness.clone())
                .ok()
                .ok_or_else(|| {
                    AgentFailure::new(
                        AgentErrorCode::InvalidInput,
                        "Unknown harness; run models.list for available providers",
                    )
                })?,
        };
        let model = input
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut model_settings = settings_of(input).ok_or_else(|| {
            AgentFailure::new(AgentErrorCode::InvalidInput, "Invalid modelSettings")
        })?;
        if let Some(effort) = input.get("effort").and_then(Value::as_str) {
            model_settings.insert("effort".to_owned(), effort.to_owned());
        }
        let caller_is_remote_child = caller
            .attributes
            .get("module:remote-agents")
            .and_then(|attrs| attrs.get("remote_child"))
            == Some(&AttrValue::Bool(true));
        let project = self
            .sessions
            .project(&caller.project_id)
            .await
            .map_err(from_backend)?;
        let title = shown
            .title
            .clone()
            .unwrap_or_else(|| format!("Remote {}", harness.as_str()));
        self.guard(grant)?;
        let reply = remote
            .start(RemoteStartInput {
                app: grant.app,
                parent_session_id: grant.session_id.clone(),
                project_id: project.id,
                checkout_root: PathBuf::from(&caller.session.cwd),
                repository_key: project.repository_key,
                machine,
                title: title.clone(),
                prompt: body.to_owned(),
                harness,
                model,
                model_settings,
                runtime_mode: caller.session.runtime_mode,
                caller_is_remote_child,
            })
            .await
            .map_err(from_backend)?;
        let child = reply["sessionId"].as_str().unwrap_or_default();
        self.stop_if_paused(remote, grant, child, request_id)
            .await?;
        Ok(reply)
    }

    pub(crate) async fn model(
        &self,
        inherited: InheritedModel<'_>,
        project_id: &str,
        harness: HarnessId,
        input: &Map<String, Value>,
    ) -> Result<(AgentModel, BTreeMap<String, String>), AgentFailure> {
        let invalid = |message: String| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let catalog = self
            .sessions
            .catalog(Some(project_id), Some(&[harness]))
            .await
            .map_err(from_backend)?;
        let listed = catalog.models.get(&harness).cloned().unwrap_or_default();
        let same = harness == inherited.harness;
        let model = match input.get("model").and_then(Value::as_str) {
            Some(id) => listed.iter().find(|model| model.id == id).cloned(),
            None if same => Some(
                listed
                    .iter()
                    .find(|model| model.id == inherited.model)
                    .cloned()
                    .unwrap_or_else(|| AgentModel {
                        id: inherited.model.to_owned(),
                        harness,
                        name: inherited.model.to_owned(),
                        native_id: None,
                        provider: None,
                        settings: Vec::new(),
                        context_window: None,
                    }),
            ),
            None => {
                let preferred = self.preferred_model(harness).await?;
                let mut overlay = ModelOverlay::default();
                overlay.set(harness, listed.clone());
                Some(resolve_model(&overlay, harness, preferred.as_deref()))
            }
        };
        let model = model.ok_or_else(|| {
            invalid("Unknown model; run models list for exact model IDs".to_owned())
        })?;
        let mut named =
            settings_of(input).ok_or_else(|| invalid("Invalid modelSettings".to_owned()))?;
        if let Some(effort) = input.get("effort").and_then(Value::as_str) {
            let setting = model
                .settings
                .iter()
                .find(|setting| EFFORT_SETTINGS.contains(&setting.id.as_str()))
                .ok_or_else(|| invalid("Model has no effort setting".to_owned()))?;
            named.insert(setting.id.clone(), effort.to_owned());
        }
        let allowed = |key: &str, value: &str| {
            model.settings.iter().any(|setting| {
                setting.id == key && setting.options.iter().any(|option| option.value == value)
            })
        };
        if let Some((key, _)) = named.iter().find(|(key, value)| !allowed(key, value)) {
            return Err(invalid(format!(
                "Invalid model setting {key}; run models.list for allowed values"
            )));
        }
        let mut settings: BTreeMap<String, String> = model
            .settings
            .iter()
            .map(|setting| (setting.id.clone(), setting.value.clone()))
            .collect();
        if same && model.id == inherited.model {
            for (key, value) in inherited.settings {
                if allowed(key, value) {
                    settings.insert(key.clone(), value.clone());
                }
            }
        }
        settings.extend(named);
        Ok((model, settings))
    }

    async fn preferred_model(&self, harness: HarnessId) -> Result<Option<String>, AgentFailure> {
        let read =
            |key: SettingKey| async move { self.settings.get(key).await.map_err(from_backend) };
        let defaults: ModelDefaults =
            serde_json::from_value(read(SettingKey::ModelsDefaults).await?).map_err(|error| {
                AgentFailure::blocked(
                    "setting_invalid",
                    format!("models.defaults doesn't hold model defaults: {error}"),
                )
            })?;
        let saved = defaults
            .default_models
            .get(&harness)
            .filter(|id| !id.is_empty())
            .cloned();
        if saved.is_some() {
            return Ok(saved);
        }
        let last: LastUsedModel = serde_json::from_value(read(SettingKey::ModelsLastUsed).await?)
            .map_err(|error| {
            AgentFailure::blocked(
                "setting_invalid",
                format!("models.lastUsed doesn't hold a model: {error}"),
            )
        })?;
        Ok(last.model.filter(|_| last.harness == Some(harness)))
    }
}

fn is_mascot_id(mascot: &str) -> bool {
    (1..=MASCOT_BYTES).contains(&mascot.len())
        && mascot
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    struct Script {
        answers: std::vec::IntoIter<usize>,
        asked: Vec<usize>,
    }

    impl Script {
        fn new(answers: Vec<usize>) -> Script {
            Script {
                answers: answers.into_iter(),
                asked: Vec::new(),
            }
        }

        fn shown(&mut self, input: &Map<String, Value>, attached: bool) -> Presentation {
            let mut pick = |n| {
                self.asked.push(n);
                self.answers.next().expect("an answer for each pick")
            };
            presentation(input, attached, &mut pick).unwrap()
        }
    }

    fn never(n: usize) -> usize {
        panic!("picked from {n}")
    }

    #[test]
    fn an_unnamed_child_gets_an_adjective_and_its_mascot() {
        let mut script = Script::new(vec![9, 1]);
        let shown = script.shown(&input(json!({ "prompt": "Check" })), true);
        assert_eq!(
            shown,
            Presentation {
                title: Some("Brave Frog".to_owned()),
                mascot: Some("frog".to_owned()),
            }
        );
        assert_eq!(script.asked, [10, 16]);

        let named = input(json!({ "prompt": "Check", "mascot": "space-cat" }));
        let shown = Script::new(vec![2]).shown(&named, true);
        assert_eq!(shown.title.as_deref(), Some("Bright Space-cat"));
        assert_eq!(shown.mascot.as_deref(), Some("space-cat"));

        let mut mascots: Vec<String> = (0..MASCOTS.len())
            .map(|at| {
                let shown = Script::new(vec![at, 15]).shown(&input(json!({})), true);
                assert!(shown.title.as_deref().unwrap().starts_with("Swift "));
                shown.mascot.unwrap()
            })
            .collect();
        mascots.sort();
        assert_eq!(
            mascots,
            [
                "cat", "crab", "dino", "frog", "ghost", "invader", "mushroom", "robot", "rocket",
                "skull"
            ]
        );
    }

    #[test]
    fn given_values_stay_and_operator_sessions_are_named_from_their_prompt() {
        let given = input(json!({ "prompt": "Check", "name": " Checker ", "mascot": "robot" }));
        let kept = Presentation {
            title: Some("Checker".to_owned()),
            mascot: Some("robot".to_owned()),
        };
        assert_eq!(presentation(&given, true, &mut never).unwrap(), kept);
        assert_eq!(presentation(&given, false, &mut never).unwrap(), kept);

        let mut script = Script::new(vec![0]);
        let named = input(json!({ "name": "Checker", "mascot": "Not An Id" }));
        let shown = script.shown(&named, true);
        assert_eq!(shown.title.as_deref(), Some("Checker"));
        assert_eq!(shown.mascot.as_deref(), Some("invader"));
        assert_eq!(script.asked, [10]);

        let unnamed = input(json!({ "prompt": "Check", "mascot": "Not An Id" }));
        assert_eq!(
            presentation(&unnamed, false, &mut never).unwrap(),
            Presentation {
                title: None,
                mascot: None,
            }
        );

        for name in ["  ", &"x".repeat(TITLE_CHARS + 1)] {
            let error = presentation(&input(json!({ "name": name })), true, &mut never);
            assert_eq!(error.unwrap_err().code, AgentErrorCode::InvalidInput);
        }
    }
}
