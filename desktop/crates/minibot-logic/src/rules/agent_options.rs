use std::collections::BTreeMap;

use minicode_app_client::rules::accounts::harness_title_text;
use minicode_app_client::rules::model_availability::{
    Decision, Input, Preference, new_model_selection, resolve_model_availability,
};
use minicode_app_client::rules::models::{
    is_effort_setting_id, menu_visible_settings, project_model_settings,
};
use minicode_app_client::rules::new_chat::HARNESS_ORDER;
use minicode_app_client::rules::remote_models::codex_effort_label;
use minicode_protocol::HarnessId;
use minicode_protocol::minibot::MinibotSideChatAgent;
use minicode_protocol::sessions::{
    AgentModel, HostModelCatalog, ModelSetting, ModelSettingKind, RuntimeMode,
};
use minicode_protocol::settings::{
    FallbackModel, FavoriteModel, LastUsedModel, ModelDefaults, Settings,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentChoice {
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentOptions {
    pub catalog: HostModelCatalog,
    pub harnesses: Vec<HarnessId>,
    pub favorites: Vec<FavoriteModel>,
    pub choice: Option<AgentChoice>,
    pub fallbacks: Vec<FallbackModel>,
    pub defaults: ModelDefaults,
    pub last_used: LastUsedModel,
    pub hidden: Vec<HarnessId>,
}

pub fn agent_options(settings: &Settings, catalog: &HostModelCatalog) -> AgentOptions {
    let availability = resolve_model_availability(&Input {
        catalog: catalog.clone(),
        hidden: settings.models_picker_hidden.clone(),
        default_ids: settings.models_defaults.default_models.clone(),
        selection: new_model_selection(&settings.models_defaults, &settings.models_last_used, &[]),
        ..Default::default()
    });
    AgentOptions {
        harnesses: HARNESS_ORDER
            .into_iter()
            .filter(|id| availability.models.contains_key(id))
            .collect(),
        favorites: settings.models_favorites.clone(),
        fallbacks: settings.models_fallbacks.clone(),
        defaults: settings.models_defaults.clone(),
        last_used: settings.models_last_used.clone(),
        hidden: settings.models_picker_hidden.clone(),
        choice: match availability.selection {
            Decision::Chosen { effective, .. } => Some(AgentChoice {
                harness: effective.harness,
                model: effective.model,
                model_settings: effective.model_settings,
                runtime_mode: effective.runtime_mode,
            }),
            _ => None,
        },
        catalog: catalog.clone(),
    }
}

pub fn agent_draft(options: &AgentOptions, picks: &[Preference]) -> Decision {
    resolve_model_availability(&Input {
        catalog: options.catalog.clone(),
        hidden: options.hidden.clone(),
        default_ids: options.defaults.default_models.clone(),
        selection: new_model_selection(&options.defaults, &options.last_used, picks),
        ..Default::default()
    })
    .selection
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeAgent {
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
}

pub fn home_agent(
    options: &AgentOptions,
    harness: &HarnessId,
    model_id: Option<&str>,
    kept: Option<&BTreeMap<String, String>>,
) -> Option<HomeAgent> {
    if !options.harnesses.contains(harness) {
        return None;
    }
    let models = options
        .catalog
        .models
        .get(harness)
        .map_or(&[][..], Vec::as_slice);
    let choice = options
        .choice
        .as_ref()
        .filter(|choice| choice.harness == *harness);
    let wanted = model_id.or(choice.map(|choice| choice.model.as_str()));
    let model = match wanted.and_then(|id| models.iter().find(|model| model.id == id)) {
        Some(model) => model,
        None if model_id.is_none() => models.first()?,
        None => return None,
    };
    let model_settings = match (kept, choice) {
        (None, Some(choice)) if choice.model == model.id => choice.model_settings.clone(),
        _ => project_model_settings(&model.settings, kept.unwrap_or(&BTreeMap::new())),
    };
    Some(HomeAgent {
        harness: *harness,
        model: model.id.clone(),
        model_settings,
    })
}

pub fn picked_agent(
    options: &AgentOptions,
    row_harness: &HarnessId,
    row_settings: &BTreeMap<String, String>,
    model: &AgentModel,
) -> Option<HomeAgent> {
    let kept = (model.harness == *row_harness).then_some(row_settings);
    home_agent(options, &model.harness, Some(&model.id), kept)
}

pub fn row_model<'o>(
    options: Option<&'o AgentOptions>,
    harness: &HarnessId,
    model: &str,
) -> Option<&'o AgentModel> {
    let options = options.filter(|options| options.harnesses.contains(harness))?;
    options
        .catalog
        .models
        .get(harness)?
        .iter()
        .find(|item| item.id == model)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchQuestion {
    pub title: String,
    pub body: String,
}

pub fn switch_question(harness: &str, name: Option<&str>) -> SwitchQuestion {
    let to = harness_title_text(harness);
    match name {
        Some(name) if !name.is_empty() => SwitchQuestion {
            title: format!("Switch {name} to {to}?"),
            body: format!("{name} continues on {to} with a summary of your recent conversation."),
        },
        _ => SwitchQuestion {
            title: format!("Switch this chat to {to}?"),
            body: format!(
                "This chat continues on {to} with a summary of your recent conversation."
            ),
        },
    }
}

pub fn side_chat_agent(
    side_chat: Option<&MinibotSideChatAgent>,
    home_harness: &HarnessId,
    home_model: &str,
    home_settings: &BTreeMap<String, String>,
) -> HomeAgent {
    match side_chat {
        Some(agent) => HomeAgent {
            harness: agent.harness,
            model: agent.model.clone(),
            model_settings: agent.model_settings.clone(),
        },
        None => HomeAgent {
            harness: *home_harness,
            model: home_model.to_owned(),
            model_settings: home_settings.clone(),
        },
    }
}

pub fn new_side_chat_agent(
    side_chat: Option<&MinibotSideChatAgent>,
    default: Option<&HomeAgent>,
    home_harness: &HarnessId,
    home_model: &str,
    home_settings: &BTreeMap<String, String>,
) -> HomeAgent {
    match (side_chat, default) {
        (None, Some(default)) => default.clone(),
        _ => side_chat_agent(side_chat, home_harness, home_model, home_settings),
    }
}

pub fn effort_setting(model: &AgentModel) -> Option<&ModelSetting> {
    menu_visible_settings(model).into_iter().find(|setting| {
        setting.kind == ModelSettingKind::Select && is_effort_setting_id(&setting.id)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortChoice {
    pub value: String,
    pub shown: String,
    pub labels: Vec<String>,
}

fn effort_label(effort: &ModelSetting, value: &str, label: &str) -> String {
    if effort.id == "reasoningEffort" && value == label {
        codex_effort_label(value)
    } else {
        label.to_owned()
    }
}

pub fn effort_choice(effort: &ModelSetting, settings: &BTreeMap<String, String>) -> EffortChoice {
    let value = settings.get(&effort.id).unwrap_or(&effort.value).clone();
    let labels: Vec<_> = effort
        .options
        .iter()
        .map(|option| effort_label(effort, &option.value, &option.label))
        .collect();
    let shown = effort
        .options
        .iter()
        .position(|option| option.value == value)
        .map_or_else(
            || effort_label(effort, &value, &value),
            |index| labels[index].clone(),
        );
    EffortChoice {
        labels,
        value,
        shown,
    }
}

pub fn effort_value_of<'e>(effort: &'e ModelSetting, label: &str) -> Option<&'e str> {
    effort
        .options
        .iter()
        .find(|option| effort_label(effort, &option.value, &option.label) == label)
        .map(|option| option.value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(harness: &str, model: &str, effort: &str) -> HomeAgent {
        HomeAgent {
            harness: HarnessId::new(harness),
            model: model.to_owned(),
            model_settings: BTreeMap::from([("effort".to_owned(), effort.to_owned())]),
        }
    }

    #[test]
    fn a_pinned_default_starts_new_side_chats_unless_side_chats_have_their_own_model() {
        let home = agent("claude", "sonnet", "low");
        let pinned = agent("codex", "gpt", "high");
        let start = |side: Option<&MinibotSideChatAgent>, default: Option<&HomeAgent>| {
            new_side_chat_agent(
                side,
                default,
                &home.harness,
                &home.model,
                &home.model_settings,
            )
        };
        assert_eq!(start(None, None), home, "last used: Mini's current model");
        assert_eq!(
            start(None, Some(&pinned)),
            pinned,
            "a fixed default wins over Mini's"
        );
        let own = MinibotSideChatAgent {
            harness: HarnessId::new("pi"),
            model: "local".to_owned(),
            model_settings: BTreeMap::new(),
        };
        assert_eq!(start(Some(&own), Some(&pinned)).model, "local");
    }
}
