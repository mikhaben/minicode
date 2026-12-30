use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};

use minicode_harness::api::tool_preview::{
    approval_preview as shell_approval_preview, extract_shell_command, extract_tool_preview,
};
use minicode_harness::api::{ModelInfo, ModelSetting, SettingChoice};
use minicode_protocol::sessions::{
    PreviewKind, RuntimeMode, TaskItem, TaskStatus, ToolPreview, TurnMetrics, UserQuestion,
    UserQuestionOption,
};

pub(crate) const PROTOCOL_VERSION: u64 = 1;

pub(crate) const AUTH_REQUIRED: i64 = -32000;
pub(crate) const RESOURCE_NOT_FOUND: i64 = -32002;
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;

pub(crate) const EFFORT: &str = "effort";

pub(crate) const SIGN_IN_HINT: &str = "Antigravity isn't signed in on this machine. Choose Sign in, or sign in once with `agy` on this machine, then try again.";

pub(crate) fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "clientCapabilities": {
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
        },
        "clientInfo": {
            "name": "minicode",
            "title": "Minicode",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

pub(crate) fn initialize_params_with_terminal_auth() -> Value {
    let mut params = initialize_params();
    params["clientCapabilities"]["auth"] = json!({"terminal": true});
    params
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentCapabilities {
    pub resume: bool,
    pub fork: bool,
    pub close: bool,
    pub load: bool,
    pub image: bool,
    pub system_prompt_append: bool,
}

pub(crate) fn capabilities(initialized: &Value) -> AgentCapabilities {
    let agent = initialized.get("agentCapabilities");
    let sessions = agent.and_then(|agent| agent.get("sessionCapabilities"));
    let offered = |value: Option<&Value>, key: &str| {
        value
            .and_then(|value| value.get(key))
            .is_some_and(|value| !value.is_null() && value != &Value::Bool(false))
    };
    AgentCapabilities {
        resume: offered(sessions, "resume"),
        fork: offered(sessions, "fork"),
        close: offered(sessions, "close"),
        load: agent
            .and_then(|agent| agent.get("loadSession"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        image: agent
            .and_then(|agent| agent.get("promptCapabilities"))
            .and_then(|prompt| prompt.get("image"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        system_prompt_append: initialized
            .pointer("/agentCapabilities/_meta/antigravity/systemPrompt/append")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub(crate) fn protocol_version(initialized: &Value) -> Option<u64> {
    initialized.get("protocolVersion").and_then(Value::as_u64)
}

pub(crate) fn session_params(cwd: &Path, session_id: Option<&str>) -> Value {
    let mut params = json!({
        "cwd": cwd.to_string_lossy(),
        "mcpServers": [],
    });
    if let Some(id) = session_id {
        params["sessionId"] = Value::from(id);
    }
    params
}

pub(crate) fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selector {
    pub config_id: Option<String>,
    pub current: String,
    pub choices: Vec<Choice>,
}

impl Selector {
    fn offers(&self, value: &str) -> bool {
        self.choices.iter().any(|choice| choice.value == value)
    }

    pub(crate) fn reported(&self) -> Option<&str> {
        Some(self.current.as_str())
            .filter(|current| !current.is_empty() && !is_placeholder(current))
    }
}

const PLACEHOLDER_MODEL: &str = "MODEL_PLACEHOLDER_";

pub(crate) fn is_placeholder(value: &str) -> bool {
    value
        .trim()
        .strip_prefix(PLACEHOLDER_MODEL)
        .is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

pub(crate) fn names_lost_model(words: &str) -> bool {
    words.split("unknown model key ").skip(1).any(|after| {
        after
            .split(|c: char| c.is_whitespace() || c == ':')
            .next()
            .is_some_and(is_placeholder)
    })
}

pub(crate) fn error_words(message: &str, data: Option<&Value>) -> String {
    let details = data.map(|data| match data {
        Value::String(text) => text.clone(),
        Value::Object(fields) => fields
            .get("details")
            .and_then(Value::as_str)
            .map_or_else(|| data.to_string(), str::to_owned),
        other => other.to_string(),
    });
    match details {
        Some(details) => format!("{message}\n{details}"),
        None => message.to_owned(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SessionConfig {
    pub model: Option<Selector>,
    pub effort: Option<Selector>,
    pub mode: Option<Selector>,
    available_models: Vec<String>,
}

impl SessionConfig {
    pub(crate) fn read(result: &Value) -> SessionConfig {
        let mut config = SessionConfig::default();
        config.absorb(result);
        config
    }

    pub(crate) fn absorb(&mut self, result: &Value) {
        if let Some(available) = result
            .get("models")
            .and_then(|models| models.get("availableModels"))
            .and_then(Value::as_array)
        {
            let ids: Vec<String> = available
                .iter()
                .filter_map(|model| str_field(model, "modelId").map(str::to_owned))
                .collect();
            if !ids.is_empty() {
                self.available_models = ids;
            }
        }
        if let Some(options) = result.get("configOptions").and_then(Value::as_array) {
            let (mut model, mut effort, mut mode) = (None, None, None);
            for option in options {
                let category = str_field(option, "category");
                let Some(selector) = select_option(option) else {
                    continue;
                };
                match category {
                    Some("model") => model = Some(selector),
                    Some("thought_level") => effort = Some(selector),
                    Some("mode") => mode = Some(selector),
                    _ => {}
                }
            }
            self.model = model.or_else(|| legacy_only(self.model.take()));
            self.effort = effort.or_else(|| legacy_only(self.effort.take()));
            self.mode = mode.or_else(|| legacy_only(self.mode.take()));
        }
        if self.model.is_none()
            && let Some(models) = result.get("models")
        {
            self.model = legacy_models(models);
        }
        if self.mode.is_none()
            && let Some(modes) = result.get("modes")
        {
            self.mode = legacy_modes(modes);
        }
    }

    pub(crate) fn mode_current(&mut self, mode: &str) {
        if let Some(selector) = &mut self.mode {
            mode.clone_into(&mut selector.current);
        }
    }

    pub(crate) fn catalog(&self) -> Vec<ModelInfo> {
        let Some(model) = &self.model else {
            return Vec::new();
        };
        let use_available = model.config_id.is_some() && !self.available_models.is_empty();
        let fallback_settings: Vec<ModelSetting> = self.effort.iter().map(effort_setting).collect();
        let base_ids: HashSet<&str> = model
            .choices
            .iter()
            .map(|choice| choice.value.as_str())
            .collect();
        model
            .choices
            .iter()
            .filter(|choice| !is_placeholder(&choice.value))
            .map(|choice| {
                let settings = if use_available {
                    model_effort_setting(
                        &choice.value,
                        &base_ids,
                        &self.available_models,
                        self.effort.as_ref(),
                    )
                    .into_iter()
                    .collect()
                } else {
                    fallback_settings.clone()
                };
                ModelInfo {
                    id: choice.value.clone(),
                    name: choice.name.clone(),
                    description: choice.description.clone(),
                    provider: None,
                    hidden: false,
                    default: choice.value == model.current,
                    context_window: None,
                    settings,
                }
            })
            .collect()
    }
}

const EFFORT_ORDER: [&str; 8] = [
    "none", "off", "minimal", "low", "medium", "high", "xhigh", "max",
];

fn model_effort_setting(
    base_id: &str,
    base_ids: &HashSet<&str>,
    available_models: &[String],
    effort: Option<&Selector>,
) -> Option<ModelSetting> {
    let prefix = format!("{base_id}-");
    let mut found: Vec<&str> = Vec::new();
    for id in available_models {
        if base_ids.contains(id.as_str()) {
            continue;
        }
        let Some(level) = id.strip_prefix(&prefix) else {
            continue;
        };
        if level.is_empty() || level.contains('-') || found.contains(&level) {
            continue;
        }
        found.push(level);
    }
    let first_listed = *found.first()?;
    let mut ordered = found;
    ordered.sort_by_key(|level| {
        if let Some(pos) = EFFORT_ORDER
            .iter()
            .position(|known| known.eq_ignore_ascii_case(level))
        {
            (0usize, pos)
        } else if let Some(pos) = effort.and_then(|sel| {
            sel.choices
                .iter()
                .position(|choice| choice.value.eq_ignore_ascii_case(level))
        }) {
            (1usize, pos)
        } else {
            (2usize, usize::MAX)
        }
    });
    let default = effort
        .map(|sel| sel.current.as_str())
        .filter(|current| ordered.contains(current))
        .unwrap_or(first_listed)
        .to_owned();
    let options = ordered
        .into_iter()
        .map(|level| {
            let label = effort
                .and_then(|sel| {
                    sel.choices
                        .iter()
                        .find(|choice| choice.value == level)
                        .map(|choice| choice.name.clone())
                })
                .unwrap_or_else(|| default_effort_label(level));
            SettingChoice::new(level, label)
        })
        .collect();
    Some(ModelSetting::select(EFFORT, "Thinking", default, options))
}

fn default_effort_label(level: &str) -> String {
    if level.eq_ignore_ascii_case("xhigh") {
        return "Extra".to_owned();
    }
    let mut chars = level.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn legacy_only(selector: Option<Selector>) -> Option<Selector> {
    selector.filter(|selector| selector.config_id.is_none())
}

fn effort_setting(selector: &Selector) -> ModelSetting {
    let options = selector
        .choices
        .iter()
        .map(|choice| SettingChoice::new(&choice.value, &choice.name))
        .collect();
    ModelSetting::select(EFFORT, "Thinking", selector.current.clone(), options)
}

fn select_option(option: &Value) -> Option<Selector> {
    if str_field(option, "type") != Some("select") {
        return None;
    }
    let mut choices = Vec::new();
    for entry in option.get("options")?.as_array()? {
        match entry.get("options").and_then(Value::as_array) {
            Some(group) => choices.extend(group.iter().filter_map(choice)),
            None => choices.extend(choice(entry)),
        }
    }
    Some(Selector {
        config_id: Some(str_field(option, "id")?.to_owned()),
        current: str_field(option, "currentValue")?.to_owned(),
        choices,
    })
}

fn choice(entry: &Value) -> Option<Choice> {
    let value = str_field(entry, "value")?.to_owned();
    Some(Choice {
        name: str_field(entry, "name").unwrap_or(&value).to_owned(),
        description: str_field(entry, "description").map(str::to_owned),
        value,
    })
}

fn legacy_models(models: &Value) -> Option<Selector> {
    let choices = models
        .get("availableModels")?
        .as_array()?
        .iter()
        .filter_map(|model| {
            let value = str_field(model, "modelId")?.to_owned();
            Some(Choice {
                name: str_field(model, "name").unwrap_or(&value).to_owned(),
                description: str_field(model, "description").map(str::to_owned),
                value,
            })
        })
        .collect();
    Some(Selector {
        config_id: None,
        current: str_field(models, "currentModelId")?.to_owned(),
        choices,
    })
}

fn legacy_modes(modes: &Value) -> Option<Selector> {
    let choices = modes
        .get("availableModes")?
        .as_array()?
        .iter()
        .filter_map(|mode| {
            let value = str_field(mode, "id")?.to_owned();
            Some(Choice {
                name: str_field(mode, "name").unwrap_or(&value).to_owned(),
                description: str_field(mode, "description").map(str::to_owned),
                value,
            })
        })
        .collect();
    Some(Selector {
        config_id: None,
        current: str_field(modes, "currentModeId")?.to_owned(),
        choices,
    })
}

const ASKING_MODES: [&str; 2] = ["default", "request-review"];
const EDIT_MODES: [&str; 2] = ["accept-edits", "acceptEdits"];
const AUTO_MODES: [&str; 1] = ["auto"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModePlan {
    Keep,
    Set(String),
    Missing { offered: Vec<String> },
}

pub(crate) fn mode_plan(selector: Option<&Selector>, runtime_mode: RuntimeMode) -> ModePlan {
    if runtime_mode == RuntimeMode::FullAccess {
        let Some(selector) = selector else {
            return ModePlan::Keep;
        };
        if AUTO_MODES.contains(&selector.current.as_str())
            && let Some(mode) = ASKING_MODES.iter().find(|mode| selector.offers(mode))
        {
            return ModePlan::Set((*mode).to_owned());
        }
        return ModePlan::Keep;
    }
    let Some(selector) = selector else {
        return ModePlan::Missing {
            offered: Vec::new(),
        };
    };
    if runtime_mode == RuntimeMode::Auto {
        return pick(selector, &AUTO_MODES);
    }
    let edits = runtime_mode == RuntimeMode::AutoAcceptEdits
        && EDIT_MODES.iter().any(|mode| selector.offers(mode));
    pick(selector, if edits { &EDIT_MODES } else { &ASKING_MODES })
}

fn pick(selector: &Selector, wanted: &[&str]) -> ModePlan {
    if wanted.contains(&selector.current.as_str()) {
        return ModePlan::Keep;
    }
    match wanted.iter().find(|mode| selector.offers(mode)) {
        Some(mode) => ModePlan::Set((*mode).to_owned()),
        None => ModePlan::Missing {
            offered: selector
                .choices
                .iter()
                .map(|choice| choice.value.clone())
                .collect(),
        },
    }
}

pub(crate) fn set_option_call(
    session_id: &str,
    selector: &Selector,
    value: &str,
    legacy: Option<(&'static str, &'static str)>,
) -> Option<(&'static str, Value)> {
    match (&selector.config_id, legacy) {
        (Some(config_id), _) => Some((
            "session/set_config_option",
            json!({"sessionId": session_id, "configId": config_id, "value": value}),
        )),
        (None, Some((method, key))) => Some((method, json!({"sessionId": session_id, key: value}))),
        (None, None) => None,
    }
}

pub(crate) fn plan_items(update: &Value) -> Option<Vec<TaskItem>> {
    let entries = update.get("entries")?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| {
                let text = str_field(entry, "content")?.trim();
                (!text.is_empty()).then(|| TaskItem {
                    id: None,
                    text: text.to_owned(),
                    status: match str_field(entry, "status") {
                        Some("pending") => TaskStatus::Pending,
                        Some("in_progress") => TaskStatus::InProgress,
                        Some("completed") => TaskStatus::Completed,
                        _ => TaskStatus::Unknown,
                    },
                })
            })
            .collect(),
    )
}

const CHECKLIST_TITLE: &str = "Run update_steps";

pub(crate) fn is_checklist(update: &Value) -> bool {
    str_field(update, "title") == Some(CHECKLIST_TITLE)
        && matches!(str_field(update, "kind"), None | Some("other"))
}

pub(crate) fn checklist_items(update: &Value) -> Option<Vec<TaskItem>> {
    let steps = update.get("rawInput")?.get("steps")?.as_array()?;
    Some(
        steps
            .iter()
            .filter_map(|step| {
                let text = str_field(step, "title")?.trim();
                (!text.is_empty()).then(|| TaskItem {
                    id: None,
                    text: text.to_owned(),
                    status: match str_field(step, "status") {
                        Some("pending") | None => TaskStatus::Pending,
                        Some("in_progress") => TaskStatus::InProgress,
                        Some("done" | "completed") => TaskStatus::Completed,
                        Some("cancelled") => TaskStatus::Cancelled,
                        Some(_) => TaskStatus::Unknown,
                    },
                })
            })
            .collect(),
    )
}

const QUESTION_PREFIX: &str = "interaction_";

pub(crate) fn is_question(tool: &Value) -> bool {
    str_field(tool, "toolCallId").is_some_and(|id| id.starts_with(QUESTION_PREFIX))
}

pub(crate) fn question(params: &Value) -> Option<UserQuestion> {
    let tool = params.get("toolCall")?;
    let id = str_field(tool, "toolCallId")?;
    let mut options = Vec::new();
    for option in params.get("options")?.as_array()? {
        let value = str_field(option, "optionId").filter(|value| !value.trim().is_empty())?;
        if options
            .iter()
            .any(|known: &UserQuestionOption| known.id == value)
        {
            return None;
        }
        let label = str_field(option, "name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(value);
        options.push(UserQuestionOption {
            id: value.to_owned(),
            label: label.to_owned(),
            description: None,
        });
    }
    (!options.is_empty()).then(|| UserQuestion {
        id: id.to_owned(),
        header: None,
        prompt: str_field(tool, "title")
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("Antigravity asks you to choose")
            .to_owned(),
        multi_select: false,
        allow_custom: false,
        options,
    })
}

pub(crate) fn chunk_text(update: &Value) -> Option<&str> {
    let content = update.get("content")?;
    (str_field(content, "type") == Some("text"))
        .then(|| str_field(content, "text"))
        .flatten()
}

pub(crate) fn tool_paths(update: &Value) -> Vec<String> {
    update
        .get("locations")
        .and_then(Value::as_array)
        .map(|locations| {
            locations
                .iter()
                .filter_map(|location| str_field(location, "path").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn tool_preview(update: &Value) -> Option<ToolPreview> {
    let command = extract_shell_command(&[update]);
    match extract_tool_preview(update, update) {
        Some(mut preview) => {
            if preview.kind == PreviewKind::Shell && preview.command.is_none() {
                preview.command = command;
            }
            Some(preview)
        }
        None => command.map(|command| ToolPreview {
            title: str_field(update, "title").map(str::to_owned),
            command: Some(command),
            ..ToolPreview::new(PreviewKind::Shell)
        }),
    }
}

pub(crate) fn approval_preview(tool: &Value) -> Option<ToolPreview> {
    shell_approval_preview(tool_preview(tool), extract_shell_command(&[tool]))
}

pub(crate) fn tool_detail(update: &Value) -> Option<String> {
    let mut parts = Vec::new();
    for item in update.get("content").and_then(Value::as_array)? {
        match str_field(item, "type") {
            Some("content") => {
                if let Some(text) = item.get("content").and_then(|content| {
                    (str_field(content, "type") == Some("text"))
                        .then(|| str_field(content, "text"))
                        .flatten()
                }) {
                    parts.push(text.to_owned());
                }
            }
            Some("diff") => {
                if let Some(path) = str_field(item, "path") {
                    parts.push(format!("Edited {path}"));
                }
            }
            _ => {}
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PermissionOption {
    pub id: String,
    pub allows: bool,
    pub once: bool,
}

pub(crate) fn permission_options(params: &Value) -> Vec<PermissionOption> {
    params
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| {
                    let id = str_field(option, "optionId")?.to_owned();
                    let (allows, once) = match str_field(option, "kind")? {
                        "allow_once" => (true, true),
                        "allow_always" => (true, false),
                        "reject_once" => (false, true),
                        "reject_always" => (false, false),
                        _ => return None,
                    };
                    Some(PermissionOption { id, allows, once })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn choose(options: &[PermissionOption], allow: bool) -> Option<&PermissionOption> {
    options
        .iter()
        .find(|option| option.allows == allow && option.once)
}

pub(crate) fn selected(option_id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
}

pub(crate) fn cancelled_outcome() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

const PATH_KEYS: [&str; 11] = [
    "path",
    "file",
    "source",
    "destination",
    "target",
    "dir",
    "from",
    "to",
    "src",
    "dst",
    "dest",
];

pub(crate) fn edits_inside(tool: &Value, workspace: &Path) -> bool {
    let fewest = match str_field(tool, "kind") {
        Some("edit" | "delete") => 1,
        Some("move") => 2,
        _ => return false,
    };
    let mut targets = tool_paths(tool);
    for item in tool
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if str_field(item, "type") == Some("diff") {
            targets.extend(str_field(item, "path").map(str::to_owned));
        }
    }
    if let Some(input) = tool.get("rawInput") {
        input_paths(input, false, &mut targets);
    }
    targets.sort();
    targets.dedup();
    let paths: Vec<std::path::PathBuf> = targets.iter().map(std::path::PathBuf::from).collect();
    paths.len() >= fewest
        && paths.iter().all(|path| path.is_absolute())
        && minicode_harness::shared::files::inside_workspace(&paths, None, workspace)
}

fn input_paths(value: &Value, named: bool, found: &mut Vec<String>) {
    match value {
        Value::String(text) if named => found.push(text.clone()),
        Value::Array(items) => {
            for item in items {
                input_paths(item, named, found);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                let key = key.to_ascii_lowercase();
                let path_like = PATH_KEYS
                    .iter()
                    .any(|name| key == *name || (name.len() >= 3 && key.ends_with(name)));
                input_paths(value, path_like, found);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Default)]
pub(crate) struct TurnUsage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cache_reported: bool,
}

impl TurnUsage {
    pub(crate) fn add(&mut self, result: &Value) -> Option<TurnMetrics> {
        let usage = result.get("usage")?.as_object()?;
        let count = |key: &str| {
            usage.get(key).and_then(|value| {
                value.as_u64().or_else(|| {
                    value
                        .as_f64()
                        .filter(|number| number.is_finite() && *number >= 0.0)
                        .map(|number| number.round() as u64)
                })
            })
        };
        let input = count("inputTokens").unwrap_or(0);
        let output = count("outputTokens").unwrap_or(0);
        let read = count("cachedReadTokens");
        let write = count("cachedWriteTokens");
        let cache_reported = read.is_some() || write.is_some();
        self.input = self.input.saturating_add(input);
        self.output = self.output.saturating_add(output);
        self.cache_read = self.cache_read.saturating_add(read.unwrap_or(0));
        self.cache_write = self.cache_write.saturating_add(write.unwrap_or(0));
        self.cache_reported |= cache_reported;
        minicode_harness::api::turn_metrics(
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.cache_reported,
        )
    }
}

#[cfg(test)]
#[path = "acp_tests.rs"]
mod tests;
