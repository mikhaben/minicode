use std::collections::BTreeMap;

use minicode_protocol::sessions::{AgentModel, ModelSetting, ModelSettingKind, ModelSettingOption};

fn comparable(id: &str) -> String {
    let id = id
        .split_once(':')
        .filter(|(prefix, _)| !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_lowercase()))
        .map_or(id, |(_, rest)| rest);
    let id = id.to_lowercase();
    id.strip_suffix("[1m]")
        .unwrap_or(&id)
        .strip_prefix("claude-")
        .unwrap_or(id.strip_suffix("[1m]").unwrap_or(&id))
        .replace('.', "-")
}

pub fn find_remote_model<'a>(models: &'a [AgentModel], id: &str) -> Option<&'a AgentModel> {
    if id.is_empty() {
        return None;
    }
    models.iter().find(|model| model.id == id).or_else(|| {
        let wanted = comparable(id);
        models.iter().find(|model| {
            comparable(&model.id) == wanted
                || model
                    .native_id
                    .as_deref()
                    .is_some_and(|id| comparable(id) == wanted)
        })
    })
}

fn label(value: &str) -> &str {
    match value {
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        "ultracode" => "Ultracode",
        "ultrathink" => "Ultrathink",
        _ => value,
    }
}

fn setting(id: &str, title: &str, value: &str, values: &[&str]) -> ModelSetting {
    ModelSetting {
        id: id.into(),
        label: title.into(),
        kind: ModelSettingKind::Select,
        value: value.into(),
        options: values
            .iter()
            .map(|value| ModelSettingOption {
                value: (*value).into(),
                label: label(value).into(),
            })
            .collect(),
        description: None,
    }
}

fn known(provider: &str, id: &str) -> Option<ModelSetting> {
    Some(match (provider, id) {
        ("codex", "reasoningEffort") => {
            setting(id, "Reasoning", "high", &["low", "medium", "high", "xhigh"])
        }
        ("codex", "serviceTier") => {
            let mut setting = setting(id, "Service Tier", "default", &["default", "fast"]);
            setting.options[0].label = "Standard".into();
            setting.options[1].label = "Fast".into();
            setting
        }
        ("claude", "effort") => setting(
            id,
            "Reasoning",
            "high",
            &["low", "medium", "high", "max", "ultrathink"],
        ),
        ("claude", "fast" | "thinking") => {
            let mut setting = setting(
                id,
                if id == "fast" { "Fast" } else { "Thinking" },
                "false",
                &["true", "false"],
            );
            setting.kind = ModelSettingKind::Toggle;
            setting.options[0].label = "On".into();
            setting.options[1].label = "Off".into();
            setting
        }
        ("claude", "context") => {
            let mut setting = setting(id, "Context", "200k", &["200k", "1m"]);
            setting.options[1].label = "1M".into();
            setting
        }
        _ => return None,
    })
}

fn bundled(provider: &str, model: &str) -> Vec<ModelSetting> {
    if provider != "claude" {
        return Vec::new();
    }
    let model = comparable(model);
    let mut result = Vec::new();
    if model == "haiku-4-5" {
        return vec![known(provider, "thinking").expect("Claude thinking definition")];
    }
    let modern =
        ["sonnet-5", "opus-5", "opus-5-5", "fable-5", "opus-4-8"].contains(&model.as_str());
    if modern || ["opus-4-7", "opus-4-6", "sonnet-4-6", "opus-4-5"].contains(&model.as_str()) {
        let values: &[&str] = if modern {
            &[
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "ultracode",
                "ultrathink",
            ]
        } else if model == "opus-4-7" {
            &["low", "medium", "high", "xhigh", "max", "ultrathink"]
        } else if model == "opus-4-5" {
            &["low", "medium", "high", "max"]
        } else {
            &["low", "medium", "high", "max", "ultrathink"]
        };
        result.push(setting(
            "effort",
            "Reasoning",
            if model == "opus-4-7" { "xhigh" } else { "high" },
            values,
        ));
        if model.starts_with("opus-") {
            result.push(known(provider, "fast").expect("Claude fast-mode definition"));
        }
    }
    result
}

pub fn remote_settings(
    model: Option<&AgentModel>,
    provider: &str,
    model_id: &str,
    saved: &BTreeMap<String, String>,
) -> Vec<ModelSetting> {
    let mut settings = model.map_or_else(
        || bundled(provider, model_id),
        |model| model.settings.clone(),
    );
    let base = match provider {
        "claude" => Some("effort"),
        "codex" => Some("reasoningEffort"),
        _ => None,
    };
    let ids = base
        .filter(|_| model.is_none())
        .into_iter()
        .chain(saved.keys().map(String::as_str));
    for id in ids {
        if settings.iter().any(|setting| setting.id == id) {
            continue;
        }
        if let Some(known) = known(provider, id) {
            settings.push(known);
        } else if let Some(value) = saved.get(id) {
            let mut custom = setting(id, id, value, &[value]);
            custom.options[0].label = value.clone();
            settings.push(custom);
        }
    }
    for setting in &mut settings {
        let codex_effort = provider == "codex" && setting.id == "reasoningEffort";
        if codex_effort {
            for option in &mut setting.options {
                if option.label == option.value {
                    option.label = codex_effort_label(&option.value);
                }
            }
        }
        if let Some(value) = saved.get(&setting.id).filter(|value| !value.is_empty())
            && !setting.options.iter().any(|option| option.value == *value)
        {
            let display = if codex_effort {
                codex_effort_label(value)
            } else {
                label(value).to_owned()
            };
            setting.options.push(ModelSettingOption {
                value: value.clone(),
                label: format!("{display} (saved)"),
            });
        }
    }
    settings
}

pub fn codex_effort_label(value: &str) -> String {
    let mut display = label(value).to_owned();
    if value.bytes().all(|byte| byte.is_ascii_lowercase())
        && let Some(first) = display.get_mut(..1)
    {
        first.make_ascii_uppercase();
    }
    display
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_effort_labels_keep_provider_names_and_saved_values() {
        let saved = BTreeMap::from([("reasoningEffort".to_owned(), "persistent".to_owned())]);
        let mut model: AgentModel = serde_json::from_value(serde_json::json!({
            "id": "astra", "harness": "codex", "name": "GPT-6.3-Astra"
        }))
        .expect("a model");
        let mut effort = setting(
            "reasoningEffort",
            "Reasoning",
            "high",
            &["high", "ultra", "persistent", "future"],
        );
        effort.options[3].label = "Provider label".into();
        model.settings.push(effort);
        let shown = remote_settings(Some(&model), "codex", &model.id, &saved);
        assert_eq!(
            shown[0]
                .options
                .iter()
                .map(|option| option.label.as_str())
                .collect::<Vec<_>>(),
            ["High", "Ultra", "Persistent", "Provider label"]
        );
        assert_eq!(shown[0].options[2].value, "persistent");
        model.settings = shown;
        assert_eq!(
            crate::rules::model_choice::model_choice_label(&model, &saved),
            "GPT-6.3-Astra, Persistent"
        );
        let offline = remote_settings(None, "codex", &model.id, &saved);
        let last = offline[0].options.last().expect("saved choice");
        assert_eq!(last.label, "Persistent (saved)");
        assert_eq!(last.value, "persistent");
    }

    #[test]
    fn saved_unknown_values_and_effort_stay_selectable_without_a_catalog() {
        let saved = BTreeMap::from([
            ("reasoningEffort".into(), "max".into()),
            ("custom".into(), "my-choice".into()),
        ]);
        let settings = remote_settings(None, "codex", "codex:removed-model", &saved);
        assert_eq!(settings[0].id, "reasoningEffort");
        assert_eq!(
            settings[0]
                .options
                .last()
                .expect("valid synthetic fixture")
                .label,
            "Max (saved)"
        );
        assert!(
            settings
                .iter()
                .any(|setting| setting.id == "custom" && setting.options[0].value == "my-choice")
        );
    }
}
