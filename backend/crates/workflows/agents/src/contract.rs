use minicode_kernel::LogCause;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use minicode_protocol::AppId;
use minicode_protocol::agent::AgentErrorCode;
use minicode_sessions::agents::AgentMode;

const ACTIONS_JSON: &str = include_str!("actions.json");

#[derive(Debug, Deserialize)]
struct Descriptor {
    actions: BTreeMap<String, ActionSpec>,
}

#[derive(Debug, Deserialize)]
struct ActionSpec {
    modes: Vec<String>,
    #[serde(default)]
    app: Option<String>,
    effectful: bool,
    fields: BTreeMap<String, FieldSpec>,
    #[serde(default)]
    variants: Vec<VariantSpec>,
    example: String,
}

#[derive(Debug, Deserialize)]
struct FieldSpec {
    app: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    modes: Option<Vec<String>>,
    #[serde(default, rename = "enum")]
    allowed: Option<Vec<Value>>,
    #[serde(default)]
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VariantSpec {
    when: Map<String, Value>,
    #[serde(default)]
    required: Vec<String>,
    #[serde(default)]
    forbidden: Vec<String>,
    #[serde(default, rename = "oneOf")]
    one_of: Option<Vec<Vec<String>>>,
    #[serde(default)]
    requires: BTreeMap<String, Vec<String>>,
}

static CONTRACT: LazyLock<Descriptor> = LazyLock::new(|| {
    serde_json::from_str(ACTIONS_JSON).unwrap_or_else(|error| {
        tracing::error!(
            error_kind = %error.cause(),
            event = "agent.contract",
            subsystem = "agents",
            outcome = "error",
            "actions.json does not decode, so no agent action is allowed: {error}"
        );
        Descriptor {
            actions: BTreeMap::new(),
        }
    })
});

static CATALOG: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(ACTIONS_JSON).unwrap_or(Value::Null));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AgentAction {
    Help,
    Whoami,
    DeliveriesGet,
    TeamList,
    TeamUpdate,
    TeamSend,
    TeamAsk,
    TeamRead,
    AccountsUsage,
    MachinesList,
    MachinesStatus,
    ModelsList,
    ProjectsList,
    SessionsList,
    SessionsGet,
    SessionsRead,
    SessionsStart,
    SessionsSend,
    SessionsAsk,
    SessionsAnswer,
    SessionsPause,
    SessionsStop,
    SessionsArchive,
    SessionsUnarchive,
    SessionsWatch,
    SessionsUnwatch,
    SessionsFocus,
    SessionsClose,
    SessionsRename,
    SessionsDraft,
    WorktreesList,
    WorktreesCreate,
    WorktreesRemove,
    FoldersList,
    FoldersMove,
    NotesList,
    NotesRead,
    NotesWrite,
    ArtifactsWrite,
    ArtifactsList,
    ArtifactsRead,
    AutomationsList,
    AutomationsGet,
    AutomationsSave,
    AutomationsDelete,
    AutomationsRun,
    AutomationsRuns,
    BadgeSet,
    BadgeClear,
    StickyAdd,
    StickyAsyncAsk,
    StickyDecide,
    StickyResolve,
    StickyList,
    VisualsShow,
}

impl AgentAction {
    fn named(name: &str) -> Option<AgentAction> {
        Some(match name {
            "help" => AgentAction::Help,
            "whoami" => AgentAction::Whoami,
            "deliveries.get" => AgentAction::DeliveriesGet,
            "team.list" => AgentAction::TeamList,
            "team.update" => AgentAction::TeamUpdate,
            "team.send" => AgentAction::TeamSend,
            "team.ask" => AgentAction::TeamAsk,
            "team.read" => AgentAction::TeamRead,
            "accounts.usage" => AgentAction::AccountsUsage,
            "machines.list" => AgentAction::MachinesList,
            "machines.status" => AgentAction::MachinesStatus,
            "models.list" => AgentAction::ModelsList,
            "projects.list" => AgentAction::ProjectsList,
            "sessions.list" => AgentAction::SessionsList,
            "sessions.get" => AgentAction::SessionsGet,
            "sessions.read" => AgentAction::SessionsRead,
            "sessions.start" => AgentAction::SessionsStart,
            "sessions.send" => AgentAction::SessionsSend,
            "sessions.ask" => AgentAction::SessionsAsk,
            "sessions.answer" => AgentAction::SessionsAnswer,
            "sessions.pause" => AgentAction::SessionsPause,
            "sessions.stop" => AgentAction::SessionsStop,
            "sessions.archive" => AgentAction::SessionsArchive,
            "sessions.unarchive" => AgentAction::SessionsUnarchive,
            "sessions.watch" => AgentAction::SessionsWatch,
            "sessions.unwatch" => AgentAction::SessionsUnwatch,
            "sessions.focus" => AgentAction::SessionsFocus,
            "sessions.close" => AgentAction::SessionsClose,
            "sessions.rename" => AgentAction::SessionsRename,
            "sessions.draft" => AgentAction::SessionsDraft,
            "worktrees.list" => AgentAction::WorktreesList,
            "worktrees.create" => AgentAction::WorktreesCreate,
            "worktrees.remove" => AgentAction::WorktreesRemove,
            "folders.list" => AgentAction::FoldersList,
            "folders.move" => AgentAction::FoldersMove,
            "notes.list" => AgentAction::NotesList,
            "notes.read" => AgentAction::NotesRead,
            "notes.write" => AgentAction::NotesWrite,
            "artifacts.write" => AgentAction::ArtifactsWrite,
            "artifacts.list" => AgentAction::ArtifactsList,
            "artifacts.read" => AgentAction::ArtifactsRead,
            "automations.list" => AgentAction::AutomationsList,
            "automations.get" => AgentAction::AutomationsGet,
            "automations.save" => AgentAction::AutomationsSave,
            "automations.delete" => AgentAction::AutomationsDelete,
            "automations.run" => AgentAction::AutomationsRun,
            "automations.runs" => AgentAction::AutomationsRuns,
            "badge.set" => AgentAction::BadgeSet,
            "badge.clear" => AgentAction::BadgeClear,
            "sticky.add" => AgentAction::StickyAdd,
            "sticky.async-ask" => AgentAction::StickyAsyncAsk,
            "sticky.decide" => AgentAction::StickyDecide,
            "sticky.resolve" => AgentAction::StickyResolve,
            "sticky.list" => AgentAction::StickyList,
            "visuals.show" => AgentAction::VisualsShow,
            _ => return None,
        })
    }
}

pub(crate) fn action_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(".")
}

pub(crate) fn spoken(action: &str) -> String {
    action.replace('.', " ")
}

fn missing_permission(allowed: &[String]) -> (&'static str, &'static str) {
    if allowed.iter().any(|mode| mode == "orchestrate") {
        (
            "start-agents",
            "it needs permission to start agents, which the session that started this one \
             didn't give, or the user turned off for it",
        )
    } else {
        (
            "operator",
            "it needs Operator access over the whole app, which only the user turns on for a \
             session in Minicode",
        )
    }
}

fn other_app(command: &str, only: &str, app: AppId) -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::Forbidden,
        format!(
            "{command} serves only {only} sessions; this session belongs to app {app}. Run \
             minicode-cli help for what it can do."
        ),
    )
    .with_data(json!({ "reason": format!("{only}_app_only") }))
}

fn other_app_only(action: &str, app: AppId) -> Option<&'static str> {
    CONTRACT
        .actions
        .get(action)
        .and_then(|spec| spec.app.as_deref())
        .filter(|only| *only != app.as_str())
}

fn not_permitted(what: String, allowed: &[String]) -> AgentFailure {
    let (permission, why) = missing_permission(allowed);
    AgentFailure::new(
        AgentErrorCode::Forbidden,
        format!("{what} isn't available to this session: {why}. Run minicode-cli help for what it can do."),
    )
    .with_data(json!({ "permission": permission }))
}

pub(crate) fn coerce(action: &str, input: &mut Map<String, Value>) {
    let Some(spec) = CONTRACT.actions.get(action) else {
        return;
    };
    for (key, value) in input.iter_mut() {
        let (Some(field), Value::String(text)) = (spec.fields.get(key), &*value) else {
            continue;
        };
        let parsed = match field.kind.as_str() {
            "integer" | "number" | "boolean" | "object" | "stringArray" | "objectArray" => {
                serde_json::from_str::<Value>(text.trim()).ok()
            }
            _ => None,
        };
        if let Some(parsed) = parsed.filter(|parsed| !parsed.is_string()) {
            *value = parsed;
        }
    }
}

mod addressing;
pub(crate) use addressing::addressed;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgentFailure {
    pub code: AgentErrorCode,
    pub message: String,
    pub data: Option<Value>,
}

impl AgentFailure {
    pub(crate) fn new(code: AgentErrorCode, message: impl Into<String>) -> AgentFailure {
        AgentFailure {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub(crate) fn blocked(reason: &str, message: impl Into<String>) -> AgentFailure {
        AgentFailure::new(AgentErrorCode::Blocked, message).with_data(json!({ "reason": reason }))
    }

    pub(crate) fn with_data(mut self, data: Value) -> AgentFailure {
        self.data = Some(data);
        self
    }
}

pub(crate) fn validate_agent_input(
    mode: AgentMode,
    app: AppId,
    action: &str,
    input: &Map<String, Value>,
) -> Result<(AgentAction, bool), AgentFailure> {
    let invalid = |message: String| AgentFailure::new(AgentErrorCode::InvalidInput, message);
    let mode_name = mode.as_str();
    let command = spoken(action);
    let (Some(spec), Some(named)) = (CONTRACT.actions.get(action), AgentAction::named(action))
    else {
        return Err(invalid(unknown_command_message(action, &command)));
    };
    if let Some(only) = other_app_only(action, app) {
        return Err(other_app(&command, only, app));
    }
    if !spec.modes.iter().any(|allowed| allowed == mode_name) {
        return Err(not_permitted(command, &spec.modes));
    }
    for (key, value) in input {
        let available =
            |field: &FieldSpec| field.app.as_deref().is_none_or(|only| only == app.as_str());
        let Some(field) = spec.fields.get(key).filter(|field| available(field)) else {
            let fields: Vec<String> = spec
                .fields
                .iter()
                .filter(|(_, field)| available(field) && in_mode(field, mode_name))
                .map(|(name, _)| format!("--{name}"))
                .collect();
            let fields = if fields.is_empty() {
                "none".to_owned()
            } else {
                fields.join(", ")
            };
            return Err(invalid(format!(
                "{command} has no field --{key}. Its fields: {fields}. Example: {}",
                spec.example
            )));
        };
        if !in_mode(field, mode_name) {
            if mode == AgentMode::Operator {
                return Err(AgentFailure::new(
                    AgentErrorCode::Forbidden,
                    format!(
                        "{command} --{key} applies only to a session starting its own child \
                         agents. Run minicode-cli help {command} for this session's fields."
                    ),
                ));
            }
            let allowed = field.modes.clone().unwrap_or_default();
            return Err(not_permitted(format!("{command} --{key}"), &allowed));
        }
        if !matches_field(value, field) {
            let expected = match &field.allowed {
                Some(allowed) => format!(
                    "one of {}",
                    allowed
                        .iter()
                        .map(|value| value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => match field.kind.as_str() {
                    "object" => "a JSON object".to_owned(),
                    "stringArray" => "a JSON list of strings".to_owned(),
                    "objectArray" => "a JSON list of objects".to_owned(),
                    "nullableString" => "text or null".to_owned(),
                    kind => kind.to_owned(),
                },
            };
            let unparsed = match value {
                Value::String(text) if field.kind == "object" => {
                    serde_json::from_str::<Value>(text)
                        .err()
                        .map(|error| format!(" ({error})"))
                        .unwrap_or_default()
                }
                _ => String::new(),
            };
            return Err(invalid(format!(
                "Invalid --{key}: expected {expected}{unparsed}"
            )));
        }
    }
    let missing: Vec<String> = spec
        .fields
        .iter()
        .filter(|(key, field)| field.required && !input.contains_key(*key))
        .filter(|(key, _)| {
            !(action == "sessions.send" && *key == "sessionId" && input.contains_key("to"))
        })
        .map(|(key, _)| format!("--{key}"))
        .collect();
    if !missing.is_empty() {
        return Err(invalid(format!(
            "Missing {}. Example: {}",
            missing.join(", "),
            spec.example
        )));
    }
    let has = |key: &String| input.contains_key(key);
    for variant in &spec.variants {
        if !variant
            .when
            .iter()
            .all(|(key, value)| input.get(key) == Some(value))
        {
            continue;
        }
        if !variant.required.iter().all(has) || variant.forbidden.iter().any(has) {
            return Err(invalid("Conflicting or missing response fields".to_owned()));
        }
        if let Some(one_of) = &variant.one_of
            && one_of.iter().filter(|keys| keys.iter().all(has)).count() != 1
        {
            return Err(invalid(
                "Exactly one response variant is required".to_owned(),
            ));
        }
        if variant
            .requires
            .iter()
            .any(|(key, needed)| has(key) && !needed.iter().all(has))
        {
            return Err(invalid("Missing response fields".to_owned()));
        }
    }
    Ok((named, spec.effectful))
}

fn in_mode(field: &FieldSpec, mode: &str) -> bool {
    field
        .modes
        .as_ref()
        .is_none_or(|modes| modes.iter().any(|allowed| allowed == mode))
}

fn matches_field(value: &Value, field: &FieldSpec) -> bool {
    let typed = match field.kind.as_str() {
        "object" => value.is_object(),
        "integer" => is_safe_integer(value),
        "stringArray" => value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string)),
        "objectArray" => value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_object)),
        "nullableString" => value.is_null() || value.is_string(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        _ => false,
    };
    typed
        && field
            .allowed
            .as_ref()
            .is_none_or(|allowed| allowed.contains(value))
        && (field.format.as_deref() != Some("uuid") || value.as_str().is_some_and(is_uuid))
}

fn is_safe_integer(value: &Value) -> bool {
    const MAX_SAFE: i64 = (1 << 53) - 1;
    if let Some(n) = value.as_i64() {
        return (-MAX_SAFE..=MAX_SAFE).contains(&n);
    }
    if value.as_u64().is_some() {
        return false;
    }
    value
        .as_f64()
        .is_some_and(|n| n.fract() == 0.0 && n.abs() <= MAX_SAFE as f64)
}

fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn catalog(mode: AgentMode, app: AppId) -> Vec<(&'static str, &'static Value)> {
    let mode_name = Value::String(mode.as_str().to_owned());
    CATALOG
        .get("actions")
        .and_then(Value::as_object)
        .map(|all| {
            all.iter()
                .filter(|(_, spec)| {
                    spec.get("modes")
                        .and_then(Value::as_array)
                        .is_some_and(|modes| modes.contains(&mode_name))
                        && spec
                            .get("app")
                            .and_then(Value::as_str)
                            .is_none_or(|only| only == app.as_str())
                })
                .map(|(name, spec)| (name.as_str(), spec))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn known(action: &str) -> Option<&'static str> {
    CATALOG
        .get("actions")
        .and_then(Value::as_object)
        .and_then(|all| all.keys().find(|name| *name == action))
        .map(String::as_str)
}

pub(crate) fn allows(mode: AgentMode, app: AppId, action: &str) -> bool {
    catalog(mode, app).iter().any(|(name, _)| *name == action)
}

fn help_text(spec: &Value, field: &str, mode: AgentMode, app: AppId) -> String {
    match spec
        .get(app.as_str())
        .and_then(|overrides| overrides.get(field))
        .or_else(|| spec.get(field))
    {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(by_mode)) => by_mode
            .get(mode.as_str())
            .or_else(|| by_mode.values().next())
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

pub(crate) fn commands(mode: AgentMode, app: AppId) -> Value {
    let commands: Vec<Value> = catalog(mode, app)
        .into_iter()
        .filter(|(name, _)| *name != "help")
        .map(|(name, spec)| {
            json!({
                "command": spoken(name),
                "does": help_text(spec, "summary", mode, app),
                "example": example(spec, mode),
            })
        })
        .collect();
    Value::Array(commands)
}

fn example(spec: &Value, mode: AgentMode) -> &Value {
    if mode == AgentMode::Own
        && let Some(example) = spec.get("ownExample")
    {
        return example;
    }
    &spec["example"]
}

pub(crate) fn command_help(
    mode: AgentMode,
    app: AppId,
    action: &str,
) -> Result<Value, AgentFailure> {
    let command = spoken(action);
    let Some(spec) = CATALOG.get("actions").and_then(|all| all.get(action)) else {
        let group = format!("{action} ");
        let listed: Vec<Value> = commands(mode, app)
            .as_array()
            .into_iter()
            .flatten()
            .filter(|listed| {
                listed["command"]
                    .as_str()
                    .is_some_and(|name| name.starts_with(&group))
            })
            .cloned()
            .collect();
        if !listed.is_empty() {
            let mut group = json!({ "group": action, "commands": listed });
            if let Some(examples) = CATALOG["groups"][action].get("examples") {
                group["examples"] = examples.clone();
            }
            return Ok(group);
        }
        return Err(AgentFailure::new(
            AgentErrorCode::InvalidInput,
            unknown_command_message(action, &command),
        ));
    };
    if let Some(only) = other_app_only(action, app) {
        return Err(other_app(&command, only, app));
    }
    if !allows(mode, app, action) {
        let allowed = CONTRACT
            .actions
            .get(action)
            .map(|spec| spec.modes.clone())
            .unwrap_or_default();
        return Err(not_permitted(command, &allowed));
    }
    let mode_name = Value::String(mode.as_str().to_owned());
    let mut fields = Map::new();
    if let Some(all) = spec.get("fields").and_then(Value::as_object) {
        for (name, field) in all {
            let allowed = field
                .get("modes")
                .and_then(Value::as_array)
                .is_none_or(|modes| modes.contains(&mode_name));
            if !allowed
                || field["app"]
                    .as_str()
                    .is_some_and(|only| only != app.as_str())
            {
                continue;
            }
            let kind = match &field["enum"] {
                Value::Array(values) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("|"),
                _ => field["type"].as_str().unwrap_or("string").to_owned(),
            };
            let addressed = action == "sessions.send" && name == "sessionId";
            if addressed && mode != AgentMode::Operator {
                continue;
            }
            let required = if field["required"] == true && !addressed {
                ", required"
            } else {
                ""
            };
            let description = field["description"].as_str().unwrap_or_default();
            let flag = if name == "includeParked" {
                "include-parked"
            } else {
                name
            };
            fields.insert(
                format!("--{flag}"),
                Value::String(format!("{kind}{required}: {description}")),
            );
        }
    }
    let target = match (action, mode) {
        ("sessions.send" | "sessions.ask", AgentMode::Own) => {
            Some("string: parent, the session that started this worker.")
        }
        ("sessions.send" | "sessions.ask", AgentMode::Orchestrate) => {
            Some("string: parent or an attached child's session id.")
        }
        ("sessions.send", AgentMode::Operator) => {
            Some("string: session id (alias for --sessionId).")
        }
        _ => None,
    };
    if let Some(target) = target {
        fields.insert("--to".to_owned(), json!(target));
    }
    if action == "sessions.send" && app == AppId::MINICODE {
        match mode {
            AgentMode::Own => {
                fields.insert(
                    "--mode".to_owned(),
                    json!(
                        "passive: FYI-only when no parent action is needed; steers a running \
                         parent or rides its next turn without waking it while idle. Omit --mode \
                         for milestones or handoffs awaiting review or merge."
                    ),
                );
            }
            AgentMode::Orchestrate => {
                fields.insert(
                    "--mode".to_owned(),
                    json!(
                        "passive|queue|interrupt: Omit --mode for standard wake-on-handoff \
                         (milestones or handoffs awaiting review or merge). passive is FYI-only \
                         when no action is needed (steers running, rides next turn without waking \
                         idle); queue and interrupt apply only to your attached child."
                    ),
                );
            }
            AgentMode::Operator => {}
        }
    }
    Ok(json!({
        "command": command,
        "does": help_text(spec, "summary", mode, app),
        "example": example(spec, mode),
        "returns": help_text(spec, "returns", mode, app),
        "fields": fields,
    }))
}

fn unknown_command_message(action: &str, command: &str) -> String {
    let group = action.split('.').next().unwrap_or(action);
    if matches!(
        group.to_ascii_lowercase().as_str(),
        "todo" | "todos" | "task" | "tasks" | "checklist"
    ) {
        return format!(
            "There is no command {command}. minicode-cli has no todo or checklist commands; use \
             your harness's native progress/todo tools instead. Run minicode-cli help for the \
             commands this session has."
        );
    }
    format!(
        "There is no command {command}. Run minicode-cli help for the commands this session has."
    )
}

#[cfg(test)]
mod tests;
