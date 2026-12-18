use std::collections::BTreeMap;

use minicode_protocol::sessions::{AgentModel, ModelSetting, ModelSettingKind};

use super::models::{is_effort_setting_id, menu_visible_settings};

pub const FAST_MODE: &str = "Fast mode";
pub const FAST_ON: &str = "Turn on fast mode";
pub const FAST_OFF: &str = "Turn off fast mode";
const SETTING_ORDER: [&str; 9] = [
    "fast",
    "effort",
    "reasoning",
    "reasoningEffort",
    "serviceTier",
    "thinking",
    "variant",
    "agent",
    "context",
];
const REASONING_LABELS: [&str; 3] = ["effort", "reasoning effort", "reasoning"];
const FAST_IDS: [&str; 2] = ["fast", "serviceTier"];
const FAST_LABELS: [&str; 2] = ["fast", "fast mode"];
const FAST_ON_VALUES: [&str; 3] = ["true", "fast", "priority"];
const FAST_ON_LABELS: [&str; 2] = ["on", "fast"];
const FAST_OFF_VALUES: [&str; 4] = ["false", "default", "standard", "normal"];
const FAST_OFF_LABELS: [&str; 3] = ["off", "standard", "normal"];
const EXTRA_LEVELS: [&str; 5] = ["xhigh", "extra_high", "extra-high", "max", "maximum"];
const ULTRACODE: &str = "ultracode";
const ULTRATHINK: &str = "ultrathink";

pub fn picker_settings(model: &AgentModel) -> Vec<&ModelSetting> {
    let rank = |id: &str| {
        SETTING_ORDER
            .iter()
            .position(|known| *known == id)
            .unwrap_or(99)
    };
    let mut settings = menu_visible_settings(model);
    settings.sort_by_key(|setting| rank(&setting.id));
    settings
}

pub fn setting_label(setting: &ModelSetting) -> &str {
    if setting.id == "effort" || setting.id == "reasoning" {
        "Effort"
    } else {
        &setting.label
    }
}

pub fn setting_value<'a>(
    setting: &'a ModelSetting,
    values: &'a BTreeMap<String, String>,
) -> &'a str {
    values.get(&setting.id).unwrap_or(&setting.value)
}

pub fn setting_value_label<'a>(
    setting: &'a ModelSetting,
    values: &'a BTreeMap<String, String>,
) -> &'a str {
    let value = setting_value(setting, values);
    setting
        .options
        .iter()
        .find(|option| option.value == value)
        .map_or(value, |option| option.label.as_str())
}

pub fn effort_setting(model: &AgentModel) -> Option<&ModelSetting> {
    model.settings.iter().find(|setting| {
        setting.kind == ModelSettingKind::Select && is_effort_setting_id(&setting.id)
    })
}

pub fn trigger_name(model: &AgentModel) -> &str {
    if model.harness.as_str() == "claude" {
        model.name.strip_prefix("Claude ").unwrap_or(&model.name)
    } else {
        &model.name
    }
}

fn named(text: &str, names: &[&str]) -> bool {
    names.iter().any(|name| text.eq_ignore_ascii_case(name))
}

pub fn reasoning_setting(model: &AgentModel) -> Option<&ModelSetting> {
    effort_setting(model).or_else(|| {
        model.settings.iter().find(|setting| {
            setting.kind == ModelSettingKind::Select && named(&setting.label, &REASONING_LABELS)
        })
    })
}

pub fn reasoning_index(setting: &ModelSetting, values: &BTreeMap<String, String>) -> usize {
    let value = setting_value(setting, values);
    setting
        .options
        .iter()
        .position(|option| option.value == value)
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FastToggle {
    pub id: String,
    pub on: String,
    pub off: String,
    pub enabled: bool,
}

pub fn fast_toggle(model: &AgentModel, values: &BTreeMap<String, String>) -> Option<FastToggle> {
    let setting = model.settings.iter().find(|setting| {
        FAST_IDS.contains(&setting.id.as_str()) || named(&setting.label, &FAST_LABELS)
    })?;
    let pick = |values: &[&str], labels: &[&str]| {
        setting
            .options
            .iter()
            .find(|option| named(&option.value, values) || named(&option.label, labels))
            .map(|option| option.value.clone())
    };
    let on = pick(&FAST_ON_VALUES, &FAST_ON_LABELS)?;
    let off = pick(&FAST_OFF_VALUES, &FAST_OFF_LABELS)?;
    Some(FastToggle {
        id: setting.id.clone(),
        enabled: setting_value(setting, values) == on,
        on,
        off,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffortTier {
    Plain,
    Extra,
    Ultracode,
    Ultrathink,
}

impl EffortTier {
    pub fn of(value: &str, label: &str) -> Self {
        let named =
            |level: &str| value.eq_ignore_ascii_case(level) || label.eq_ignore_ascii_case(level);
        if named(ULTRATHINK) {
            Self::Ultrathink
        } else if named(ULTRACODE) {
            Self::Ultracode
        } else if EXTRA_LEVELS.iter().any(|level| named(level))
            || label.to_ascii_lowercase().starts_with("extra")
        {
            Self::Extra
        } else {
            Self::Plain
        }
    }
}

pub fn effort_and_fast(
    model: &AgentModel,
    values: &BTreeMap<String, String>,
) -> (Option<(String, EffortTier)>, bool) {
    let effort = reasoning_setting(model).map(|setting| {
        let label = setting_value_label(setting, values);
        (
            label.to_owned(),
            EffortTier::of(setting_value(setting, values), label),
        )
    });
    let fast = fast_toggle(model, values).is_some_and(|fast| fast.enabled);
    (effort, fast)
}

pub fn model_choice_label(model: &AgentModel, values: &BTreeMap<String, String>) -> String {
    let (effort, fast) = effort_and_fast(model, values);
    [
        Some(trigger_name(model).to_owned()),
        effort.map(|(effort, _)| effort),
        fast.then(|| FAST_MODE.to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

pub fn card_setting_rows<'a>(
    model: &'a AgentModel,
    values: &BTreeMap<String, String>,
) -> Vec<&'a ModelSetting> {
    let skip: Vec<String> = reasoning_setting(model)
        .map(|setting| setting.id.clone())
        .into_iter()
        .chain(fast_toggle(model, values).map(|fast| fast.id))
        .collect();
    picker_settings(model)
        .into_iter()
        .filter(|setting| !skip.contains(&setting.id))
        .filter(|setting| setting.kind == ModelSettingKind::Toggle || setting.options.len() > 1)
        .collect()
}

pub fn with_setting(
    values: &BTreeMap<String, String>,
    id: &str,
    value: &str,
) -> BTreeMap<String, String> {
    let mut next = values.clone();
    next.insert(id.to_owned(), value.to_owned());
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(settings: serde_json::Value) -> AgentModel {
        serde_json::from_value(serde_json::json!({
            "id": "codex:gpt", "harness": "codex", "name": "GPT", "settings": settings
        }))
        .expect("a model")
    }

    fn named_model(id: &str, harness: &str, name: &str) -> AgentModel {
        serde_json::from_value(serde_json::json!({ "id": id, "harness": harness, "name": name }))
            .expect("a model")
    }

    fn select(id: &str, label: &str, value: &str, options: &[(&str, &str)]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "label": label, "kind": "select", "value": value,
            "options": options.iter().map(|(value, label)| serde_json::json!({"value": value, "label": label})).collect::<Vec<_>>()
        })
    }

    #[test]
    fn settings_list_fast_before_effort_and_rename_effort_and_reasoning() {
        let model = model(serde_json::json!([
            { "id": "reasoning", "label": "Reasoning", "kind": "select", "value": "high",
              "options": [{ "value": "high", "label": "High" }] },
            { "id": "fast", "label": "Fast", "kind": "toggle", "value": "false", "options": [] },
            { "id": "zzz", "label": "Other", "kind": "toggle", "value": "false", "options": [] }
        ]));
        let ids: Vec<&str> = picker_settings(&model)
            .iter()
            .map(|setting| setting.id.as_str())
            .collect();
        assert_eq!(ids, ["fast", "reasoning", "zzz"]);
        assert_eq!(setting_label(picker_settings(&model)[1]), "Effort");
        assert_eq!(
            effort_setting(&model).map(|setting| setting.id.as_str()),
            Some("reasoning")
        );
        let values = BTreeMap::new();
        assert_eq!(
            setting_value_label(picker_settings(&model)[1], &values),
            "High"
        );
    }

    #[test]
    fn the_trigger_drops_claudes_prefix_only_for_claude() {
        assert_eq!(
            trigger_name(&named_model("claude:opus", "claude", "Claude Opus 5.5")),
            "Opus 5.5"
        );
        assert_eq!(
            trigger_name(&named_model("codex:gpt", "codex", "Claude-like")),
            "Claude-like"
        );
    }

    #[test]
    fn a_reasoning_select_is_found_by_its_label_when_its_id_is_unusual() {
        let found = model(serde_json::json!([select(
            "thinkingLevel",
            "Reasoning effort",
            "low",
            &[("low", "Low"), ("high", "High")]
        )]));
        assert_eq!(
            reasoning_setting(&found).map(|setting| setting.id.as_str()),
            Some("thinkingLevel")
        );
        let none = model(serde_json::json!([select(
            "tone",
            "Tone",
            "a",
            &[("a", "A")]
        )]));
        assert!(reasoning_setting(&none).is_none());
    }

    #[test]
    fn fast_mode_needs_both_an_on_and_an_off_option_and_reads_the_held_value() {
        let tier = model(serde_json::json!([select(
            "serviceTier",
            "Service tier",
            "default",
            &[("default", "Standard"), ("priority", "Fast")]
        )]));
        let off = fast_toggle(&tier, &BTreeMap::new()).expect("a fast toggle");
        assert_eq!(
            (off.on.as_str(), off.off.as_str(), off.enabled),
            ("priority", "default", false)
        );
        let held = BTreeMap::from([("serviceTier".to_owned(), "priority".to_owned())]);
        assert!(fast_toggle(&tier, &held).is_some_and(|fast| fast.enabled));
        let one_sided = model(serde_json::json!([select(
            "fast",
            "Fast",
            "true",
            &[("true", "On")]
        )]));
        assert!(
            fast_toggle(&one_sided, &BTreeMap::new()).is_none(),
            "a setting with no off option cannot be toggled"
        );
    }

    #[test]
    fn extra_high_and_max_are_extra_and_the_ultra_levels_have_their_own_tiers() {
        assert_eq!(EffortTier::of("xhigh", "Extra High"), EffortTier::Extra);
        assert_eq!(EffortTier::of("max", "Max"), EffortTier::Extra);
        assert_eq!(
            EffortTier::of("ultracode", "Ultracode"),
            EffortTier::Ultracode
        );
        assert_eq!(
            EffortTier::of("ultrathink", "Ultrathink"),
            EffortTier::Ultrathink
        );
        assert_eq!(EffortTier::of("high", "High"), EffortTier::Plain);
        assert_eq!(EffortTier::of("medium", "Medium"), EffortTier::Plain);
    }

    #[test]
    fn the_choice_label_names_the_model_its_effort_and_fast_mode() {
        let claude: AgentModel = serde_json::from_value(serde_json::json!({
            "id": "opus", "harness": "claude", "name": "Claude Opus 5.5",
            "settings": [
                select("effort", "Effort", "high", &[("low", "Low"), ("high", "High")]),
                select("fast", "Fast", "false", &[("false", "Off"), ("true", "On")])
            ]
        }))
        .expect("a model");
        let fast = BTreeMap::from([("fast".to_owned(), "true".to_owned())]);
        assert_eq!(
            model_choice_label(&claude, &fast),
            "Opus 5.5, High, Fast mode"
        );
        assert_eq!(
            model_choice_label(&claude, &BTreeMap::new()),
            "Opus 5.5, High"
        );
    }

    #[test]
    fn the_card_lists_only_settings_the_effort_rail_and_bolt_do_not_already_show() {
        let picked = model(serde_json::json!([
            select(
                "effort",
                "Effort",
                "high",
                &[("low", "Low"), ("high", "High")]
            ),
            select("fast", "Fast", "false", &[("false", "Off"), ("true", "On")]),
            select("tone", "Tone", "a", &[("a", "A"), ("b", "B")]),
            select("single", "Single", "a", &[("a", "A")]),
        ]));
        let ids: Vec<&str> = card_setting_rows(&picked, &BTreeMap::new())
            .iter()
            .map(|setting| setting.id.as_str())
            .collect();
        assert_eq!(ids, ["tone"]);
    }
}
