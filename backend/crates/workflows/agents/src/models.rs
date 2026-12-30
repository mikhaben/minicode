use minicode_kernel::LogCause;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::actions::{self, from_backend};
use crate::contract::{self, AgentFailure};
use crate::service::{AgentService, to_value};
use crate::start::EFFORT_SETTINGS;
use crate::store::AgentStore;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::sessions::{AgentModel, HostModelCatalog, HostSession, TurnState};
use minicode_protocol::settings::{FavoriteModel, SettingKey};
use minicode_protocol::{AppId, HarnessId};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::TurnGrant;
use minicode_sessions::store::SessionStore;
use minicode_transcript::session::session_needs_input;

const RECENT_LAUNCHES: usize = 20;

const MODELS_SHOWN: usize = 30;

const USAGE: &str = "minicode-cli <command> [--<field> <value>]... Text fields also read a \
                     file: --<field>-file <path>, or - for stdin; --json '<object>' passes every \
                     field at once. Each call prints one JSON line: ok true with result, or ok \
                     false with code and an error that names what would work. An effectful call \
                     retried with the same --request-id never runs twice. Use your harness's \
                     native progress/todo tools for checklists; minicode-cli has no todo commands.";

const REPORTS: &str = "An agent you start reports here when its turn ends, as a <minicode \
                       kind=\"outcome\"> message, and one waiting on the user as <minicode \
                       kind=\"attention\">. Don't poll; only the user answers approvals and \
                       questions.";

const FIND: &str = "minicode-cli models list --search <name> [--harness <id>] finds models with \
                    their effort options.";

impl AgentService {
    pub(crate) async fn help(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let action = input
            .get("command")
            .and_then(Value::as_str)
            .map(contract::action_name);
        if let Some(action) = &action {
            if let Some(help) = crate::visuals::visuals_help(grant.mode, grant.app, action) {
                return help;
            }
            if action != "team" && !action.starts_with("team.") {
                return contract::command_help(grant.mode, grant.app, action);
            }
        }
        let caller_id = caller.session.id.clone();
        let mode = grant.mode;
        let team = self
            .sessions
            .store()
            .read(move |conn| {
                let store = AgentStore::new(conn);
                Ok(TeamAccess::read(
                    &store,
                    &caller_id,
                    mode,
                    store.active_team_of(&caller_id)?.is_some(),
                )?)
            })
            .await?;
        if let Some(action) = action {
            let mut help = contract::command_help(grant.mode, grant.app, &action)?;
            if action == "team" && team == TeamAccess::Parent {
                if let Some(commands) = help["commands"].as_array_mut() {
                    commands.retain(|item| team.allows(&item["command"]));
                }
                if let Some(group) = help.as_object_mut() {
                    group.remove("examples");
                }
            } else if team == TeamAccess::None
                || (action != "team" && !team.allows(&help["command"]))
            {
                return Err(AgentFailure::new(
                    AgentErrorCode::Forbidden,
                    "This command requires an active team.",
                ));
            }
            return Ok(help);
        }
        let mut you = json!({ "sessionId": caller.session.id, "name": caller.session.title });
        if let Some(parent) = caller.session.parent_session_id.clone() {
            let name = self
                .session(caller.app, &parent)
                .await
                .ok()
                .map(|parent| parent.session.title);
            you["startedBy"] = json!({ "sessionId": parent, "name": name });
        }
        let has_parent = caller.session.parent_session_id.is_some();
        let commands = scoped_commands(grant.mode, grant.app, has_parent, team);
        let mut help = json!({
            "you": you,
            "usage": USAGE,
            "commands": commands,
            "more": "minicode-cli help <command> lists a command's fields, e.g. minicode-cli help \
                     sessions read.",
        });
        if contract::allows(grant.mode, grant.app, "sessions.start") {
            help["reports"] = json!(REPORTS);
            help["launch"] = json!({
                "favorites": self.favorites().await?,
                "recent": self.recent_launches(grant.app).await?,
                "harnesses": self.harness_names(),
                "find": FIND,
            });
        }
        self.guard(grant)?;
        Ok(help)
    }

    pub(crate) async fn whoami(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
    ) -> Result<Value, AgentFailure> {
        let mut identity = self.identity(caller).await?;
        let read = caller.clone();
        let id = caller.session.id.clone();
        let mode = grant.mode;
        let (turn, work, active_team, team) =
            SessionStore::read(self.sessions.store(), move |conn| {
                let agents = AgentStore::new(conn);
                let turn = agents.latest_turn(&id)?;
                let work = agents.work_status(&read, session_needs_input(&read.session), &id)?;
                let active_team = agents.active_team_of(&id)?;
                let team = TeamAccess::read(&agents, &id, mode, active_team.is_some())?;
                Ok((turn, work, active_team, team))
            })
            .await
            .map_err(|error| from_backend(error.into()))?;
        let state = match turn {
            Some(turn) => to_value(turn.state),
            None if caller.run_id.is_some() => to_value(TurnState::Unknown),
            None => to_value(TurnState::Idle),
        };
        identity["state"] = state;
        identity["workState"] = json!(work.state);
        identity["workReason"] = json!(work.reason);
        identity["nextAction"] = json!(work.next_action);
        if let Some((_, ref team)) = active_team {
            identity["team"] = json!(team);
        }
        identity["capabilities"] = capabilities(
            grant.mode,
            grant.app,
            caller.session.parent_session_id.is_some(),
            team,
        );
        identity["coordination"] = self.inspect(caller, &grant.session_id).await?;
        self.guard(grant)?;
        Ok(identity)
    }

    async fn identity(&self, caller: &HostSession) -> Result<Value, AgentFailure> {
        let session = &caller.session;
        let mut you = json!({
            "sessionId": session.id,
            "name": session.title,
            "harness": session.harness,
            "model": session.model,
            "cwd": session.cwd,
        });
        if let Some(effort) = EFFORT_SETTINGS
            .iter()
            .find_map(|key| session.model_settings.get(*key))
        {
            you["effort"] = json!(effort);
        }
        let project = self
            .sessions
            .project(&caller.project_id)
            .await
            .map_err(from_backend)?;
        if project.cwd != session.cwd {
            you["projectCwd"] = json!(project.cwd);
        }
        if let Some(parent) = session.parent_session_id.clone() {
            let name = self
                .session(caller.app, &parent)
                .await
                .ok()
                .map(|parent| parent.session.title);
            you["startedBy"] = json!({ "sessionId": parent, "name": name });
        }
        Ok(you)
    }

    async fn favorites(&self) -> Result<Value, AgentFailure> {
        let stored = self
            .settings
            .get(SettingKey::ModelsFavorites)
            .await
            .map_err(from_backend)?;
        let favorites: Vec<FavoriteModel> = serde_json::from_value(stored).map_err(|error| {
            AgentFailure::blocked(
                "setting_invalid",
                format!("models.favorites doesn't hold favorite models: {error}"),
            )
        })?;
        Ok(json!(favorites))
    }

    pub(crate) async fn models(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let search = input
            .get("search")
            .and_then(Value::as_str)
            .map(|text| text.trim().to_lowercase())
            .filter(|text| !text.is_empty());
        let harness = match input.get("harness").and_then(Value::as_str) {
            None => None,
            Some(name) => Some(self.harness_named(name)?),
        };
        let only = harness.map(|harness| vec![harness]);
        let catalog = self
            .sessions
            .catalog(Some(caller.project_id.as_str()), only.as_deref())
            .await
            .map_err(from_backend)?;
        self.guard(grant)?;
        if search.is_none() && harness.is_none() {
            let files = write_catalogs(self.models_dir.clone(), &catalog).await;
            let harnesses: Vec<Value> = self
                .sessions
                .harnesses()
                .into_iter()
                .map(|id| {
                    let mut row = json!({
                        "id": id.as_str(),
                        "models": catalog.models.get(&id).map_or(0, Vec::len),
                    });
                    if let Some(path) = files.get(&id) {
                        row["catalog"] = json!(path.display().to_string());
                    }
                    if let Some(error) = catalog.errors.get(&id) {
                        row["catalogError"] = json!(error);
                    }
                    row
                })
                .collect();
            return Ok(json!({
                "favorites": self.favorites().await?,
                "recent": self.recent_launches(grant.app).await?,
                "harnesses": harnesses,
                "runtimeModes": actions::runtime_modes(),
                "find": FIND,
            }));
        }
        let matched: Vec<Value> = catalog
            .models
            .iter()
            .filter(|(id, _)| harness.is_none_or(|harness| harness == **id))
            .flat_map(|(id, models)| models.iter().map(move |model| (*id, model)))
            .filter(|(_, model)| {
                search.as_ref().is_none_or(|search| {
                    model.id.to_lowercase().contains(search)
                        || model.name.to_lowercase().contains(search)
                })
            })
            .map(|(id, model)| model_row(id, model))
            .collect();
        let total = matched.len();
        let mut result = json!({
            "matched": total,
            "models": matched.into_iter().take(MODELS_SHOWN).collect::<Vec<_>>(),
        });
        if total > MODELS_SHOWN {
            result["more"] = json!(format!(
                "Showing the first {MODELS_SHOWN}: models_shown={MODELS_SHOWN}, matched {total}. \
                 Narrow with --search or --harness, or read the catalog files minicode-cli models \
                 list names."
            ));
        }
        if total == 0 {
            result["next"] = json!(
                "No model matches. minicode-cli models list names each harness's catalog file."
            );
        }
        let errors: Map<String, Value> = catalog
            .errors
            .iter()
            .map(|(id, error)| (id.as_str().to_owned(), json!(error)))
            .collect();
        if !errors.is_empty() {
            result["catalogErrors"] = Value::Object(errors);
        }
        Ok(result)
    }

    pub(crate) async fn recent_launches(&self, owner: AppId) -> Result<Vec<Value>, AgentFailure> {
        let rows = SessionStore::read(self.sessions.store(), move |conn| {
            SessionStore::recent_models(conn, owner)
        })
        .await
        .map_err(|error| from_backend(error.into()))?;
        let mut seen = HashSet::new();
        let mut launches = Vec::new();
        for (harness, model, settings) in rows {
            let settings: BTreeMap<String, String> =
                serde_json::from_str(&settings).unwrap_or_default();
            let effort = EFFORT_SETTINGS
                .iter()
                .find_map(|key| settings.get(*key))
                .cloned();
            if !seen.insert((harness.clone(), model.clone(), effort.clone())) {
                continue;
            }
            let mut launch = json!({ "harness": harness, "model": model });
            if let Some(effort) = effort {
                launch["effort"] = json!(effort);
            }
            launches.push(launch);
            if launches.len() == RECENT_LAUNCHES {
                break;
            }
        }
        Ok(launches)
    }

    fn harness_names(&self) -> Vec<String> {
        self.sessions
            .harnesses()
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    pub(crate) fn harness_named(&self, name: &str) -> Result<HarnessId, AgentFailure> {
        serde_json::from_value::<HarnessId>(json!(name))
            .ok()
            .filter(|id| self.sessions.harnesses().contains(id))
            .ok_or_else(|| {
                AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    format!(
                        "Unknown harness {name}; this machine runs {}",
                        self.harness_names().join(", ")
                    ),
                )
            })
    }
}

pub(crate) fn model_row(harness: HarnessId, model: &AgentModel) -> Value {
    let mut row = json!({ "harness": harness.as_str(), "id": model.id, "name": model.name });
    let mut settings = Map::new();
    for setting in &model.settings {
        let options: Vec<&str> = setting
            .options
            .iter()
            .map(|option| option.value.as_str())
            .collect();
        let described = json!({ "default": setting.value, "options": options });
        if row.get("effort").is_none() && EFFORT_SETTINGS.contains(&setting.id.as_str()) {
            row["effort"] = described;
        } else {
            settings.insert(setting.id.clone(), described);
        }
    }
    if !settings.is_empty() {
        row["settings"] = Value::Object(settings);
    }
    row
}

async fn write_catalogs(dir: PathBuf, catalog: &HostModelCatalog) -> BTreeMap<HarnessId, PathBuf> {
    let catalogs: Vec<(HarnessId, Vec<u8>)> = catalog
        .models
        .iter()
        .filter(|(_, models)| !models.is_empty())
        .map(|(id, models)| {
            let rows: Vec<Value> = models.iter().map(|model| model_row(*id, model)).collect();
            let file = json!({ "harness": id.as_str(), "models": rows });
            let bytes = serde_json::to_vec_pretty(&file).unwrap_or_default();
            (*id, bytes)
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        let mut written = BTreeMap::new();
        if let Err(error) = minicode_platform::fs::ensure_private_dir(&dir) {
            log_failed(&error);
            return written;
        }
        for (id, bytes) in catalogs {
            let path = dir.join(format!("{}.json", id.as_str()));
            match minicode_platform::fs::write_atomic(&path, &bytes) {
                Ok(()) => {
                    written.insert(id, path);
                }
                Err(error) => log_failed(&error),
            }
        }
        written
    })
    .await
    .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TeamAccess {
    None,
    Parent,
    Member,
}

impl TeamAccess {
    fn read(
        store: &AgentStore<'_>,
        id: &str,
        mode: AgentMode,
        member: bool,
    ) -> rusqlite::Result<Self> {
        if member {
            Ok(Self::Member)
        } else if mode == AgentMode::Orchestrate && !store.parent_team_names(id)?.is_empty() {
            Ok(Self::Parent)
        } else {
            Ok(Self::None)
        }
    }

    fn allows(self, command: &Value) -> bool {
        match command.as_str() {
            Some("team list" | "team read") => self != Self::None,
            Some(name) if name.starts_with("team ") => self == Self::Member,
            _ => true,
        }
    }
}

fn scoped_commands(mode: AgentMode, app: AppId, has_parent: bool, team: TeamAccess) -> Value {
    let all = contract::commands(mode, app);
    let filtered: Vec<Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            let Some(name) = item["command"].as_str() else {
                return true;
            };
            if mode == AgentMode::Own
                && !has_parent
                && matches!(name, "sessions send" | "sessions ask" | "sessions answer")
            {
                return false;
            }
            team.allows(&item["command"])
        })
        .cloned()
        .collect();
    Value::Array(filtered)
}

fn capabilities(mode: AgentMode, app: AppId, has_parent: bool, team: TeamAccess) -> Value {
    let minicode = app == AppId::MINICODE;
    let orchestrate = mode == AgentMode::Orchestrate;
    let operator = mode == AgentMode::Operator;
    let can_send_parent = has_parent && !operator;
    let can_ask_parent = has_parent && !operator;
    let commands: Vec<String> = scoped_commands(mode, app, has_parent, team)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["command"].as_str().map(str::to_owned))
        .collect();
    let mut caps = json!({
        "canReadOwnSession": true,
        "canReadChildren": orchestrate || operator,
        "canReadAnySession": operator,
        "canStartAgents": orchestrate || operator,
        "canSendParent": can_send_parent,
        "canSendChildren": orchestrate,
        "canSendAnySession": operator,
        "canQueueOrInterruptChildren": minicode && orchestrate,
        "canPassiveSend": minicode && (orchestrate || can_send_parent),
        "canAskParent": can_ask_parent,
        "canAskChildren": orchestrate,
        "canInspectDeliveries": true,
        "canUseTeam": minicode && team != TeamAccess::None,
        "canManageAutomations": orchestrate || operator,
        "canUseStickyNotes": minicode,
        "canUseBadges": minicode,
        "commands": commands,
    });
    if can_send_parent {
        caps["parentSendPolicy"] = json!(if minicode { "wake" } else { "passive" });
    }
    caps
}

fn log_failed(error: &std::io::Error) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "agents.models_catalog",
        subsystem = "agents",
        outcome = "error",
        "cannot write the model catalog: {error}"
    );
}
