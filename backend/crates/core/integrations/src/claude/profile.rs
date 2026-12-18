use minicode_harness::api::TurnConfig;
use minicode_protocol::sessions::RuntimeMode;

pub(crate) const BYPASS_PERMISSIONS: &str = "bypassPermissions";

pub(crate) const EFFORT: &str = "effort";
pub(crate) const CONTEXT: &str = "context";
pub(crate) const THINKING: &str = "thinking";
pub(crate) const FAST: &str = "fast";

const ULTRATHINK: &str = "ultrathink";
const ULTRACODE: &str = "ultracode";

const LEGACY_XHIGH_AS_MAX: [&str; 8] = [
    "claude-opus-4-6",
    "claude-sonnet-4-6",
    "claude-opus-4-5",
    "claude-haiku-4-5",
    "claude-opus-4-1",
    "claude-opus-4-0",
    "claude-sonnet-4-0",
    "claude-sonnet-4-5",
];

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Flags {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub settings: String,
    pub permission_mode: &'static str,
}

pub(crate) fn flags(config: &TurnConfig, isolated: bool, user_hooks: bool) -> Flags {
    let effort = option(config, EFFORT);
    Flags {
        model: config
            .model
            .as_deref()
            .map(|model| cli_model(model, option(config, CONTEXT))),
        effort: cli_effort(effort, config.model.as_deref()),
        settings: settings(config, isolated, user_hooks),
        permission_mode: permission_mode(config),
    }
}

pub(crate) fn permission_mode(config: &TurnConfig) -> &'static str {
    match config.runtime_mode {
        RuntimeMode::Supervised | RuntimeMode::Unknown => "default",
        RuntimeMode::AutoAcceptEdits => "acceptEdits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => BYPASS_PERMISSIONS,
    }
}

pub(crate) fn ultrathink(config: &TurnConfig) -> bool {
    option(config, EFFORT) == Some(ULTRATHINK)
}

pub(crate) fn live_settings(config: &TurnConfig) -> serde_json::Value {
    serde_json::json!({
        "effortLevel": cli_effort(option(config, EFFORT), config.model.as_deref()),
        "ultracode": option(config, EFFORT) == Some(ULTRACODE),
        "fastMode": option(config, FAST) == Some("true"),
    })
}

pub(crate) fn same_process(running: &TurnConfig, next: &TurnConfig) -> bool {
    let before = flags(running, false, true);
    let after = flags(next, false, true);
    before.model == after.model
        && (option(running, THINKING) == Some("true")) == (option(next, THINKING) == Some("true"))
        && (running.runtime_mode == RuntimeMode::FullAccess)
            == (next.runtime_mode == RuntimeMode::FullAccess)
        && ((before.effort.as_deref() != Some("max") && after.effort.as_deref() != Some("max"))
            || before.effort == after.effort)
}

pub(crate) fn ultrathink_prefix(text: &str) -> String {
    if text.is_empty() {
        return "Ultrathink:".into();
    }
    format!("Ultrathink:\n{text}")
}

fn cli_model(model: &str, context: Option<&str>) -> String {
    if context == Some("1m") {
        return format!("{model}[1m]");
    }
    model.to_owned()
}

pub(crate) fn session_effort(config: &TurnConfig) -> Option<String> {
    cli_effort(option(config, EFFORT), config.model.as_deref())
}

fn cli_effort(effort: Option<&str>, model: Option<&str>) -> Option<String> {
    let effort = effort.filter(|effort| !effort.is_empty() && *effort != ULTRATHINK)?;
    let legacy = model.is_some_and(|model| LEGACY_XHIGH_AS_MAX.contains(&model));
    let cli = match effort {
        ULTRACODE => "xhigh",
        "xhigh" if legacy => "max",
        "max" if model == Some("claude-sonnet-4-6") => "high",
        other => other,
    };
    Some(cli.to_owned())
}

fn settings(config: &TurnConfig, isolated: bool, user_hooks: bool) -> String {
    let mut keys = Vec::new();
    if !isolated {
        keys.push("showThinkingSummaries");
    }
    if option(config, THINKING) == Some("true") {
        keys.push("alwaysThinkingEnabled");
    }
    if option(config, FAST) == Some("true") {
        keys.push("fastMode");
    }
    if option(config, EFFORT) == Some(ULTRACODE) {
        keys.push("ultracode");
    }
    if isolated || !user_hooks {
        keys.push("disableAllHooks");
    }
    let fields: Vec<String> = keys.iter().map(|key| format!("\"{key}\":true")).collect();
    format!("{{{}}}", fields.join(","))
}

pub(crate) fn allow_socket(settings: &str, socket: &str) -> String {
    let path = serde_json::Value::String(socket.to_owned());
    let entry = format!(r#""sandbox":{{"network":{{"allowUnixSockets":[{path}]}}}}"#);
    match settings.strip_suffix('}') {
        Some("{") => format!("{{{entry}}}"),
        Some(head) => format!("{head},{entry}}}"),
        None => settings.to_owned(),
    }
}

fn option<'a>(config: &'a TurnConfig, key: &str) -> Option<&'a str> {
    config.model_settings.get(key).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(model: Option<&str>, settings: &[(&str, &str)]) -> TurnConfig {
        TurnConfig {
            model: model.map(String::from),
            model_settings: settings
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            ..TurnConfig::default()
        }
    }

    #[test]
    fn the_context_setting_suffixes_the_model() {
        let long = flags(
            &config(Some("claude-opus-5-5"), &[(CONTEXT, "1m")]),
            false,
            true,
        );
        assert_eq!(long.model.as_deref(), Some("claude-opus-5-5[1m]"));
        let short = flags(
            &config(Some("claude-opus-5-5"), &[(CONTEXT, "200k")]),
            false,
            true,
        );
        assert_eq!(short.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(
            flags(&config(None, &[(CONTEXT, "1m")]), false, true).model,
            None
        );
    }

    #[test]
    fn effort_is_normalized_per_model() {
        let effort = |model: &str, effort: &str| {
            flags(&config(Some(model), &[(EFFORT, effort)]), false, true).effort
        };
        assert_eq!(effort("claude-opus-5-5", "high").as_deref(), Some("high"));
        assert_eq!(effort("claude-opus-5-5", "xhigh").as_deref(), Some("xhigh"));
        assert_eq!(effort("claude-opus-4-6", "xhigh").as_deref(), Some("max"));
        assert_eq!(effort("claude-sonnet-4-6", "max").as_deref(), Some("high"));
        assert_eq!(
            effort("claude-opus-5-5", "ultracode").as_deref(),
            Some("xhigh")
        );
        assert_eq!(effort("claude-opus-5-5", "ultrathink"), None);
        assert_eq!(
            flags(&config(Some("claude-opus-5-5"), &[]), false, true).effort,
            None
        );
    }

    #[test]
    fn settings_carry_the_toggles_in_todays_order() {
        assert_eq!(
            flags(&config(None, &[]), false, true).settings,
            r#"{"showThinkingSummaries":true}"#
        );
        let all = config(
            None,
            &[(THINKING, "true"), (FAST, "true"), (EFFORT, "ultracode")],
        );
        assert_eq!(
            flags(&all, false, false).settings,
            r#"{"showThinkingSummaries":true,"alwaysThinkingEnabled":true,"fastMode":true,"ultracode":true,"disableAllHooks":true}"#
        );
        let off = config(None, &[(THINKING, "false"), (FAST, "false")]);
        assert_eq!(
            flags(&off, false, true).settings,
            r#"{"showThinkingSummaries":true}"#
        );
        assert_eq!(
            flags(&config(None, &[]), true, true).settings,
            r#"{"disableAllHooks":true}"#
        );
    }

    #[test]
    fn ultrathink_is_a_prompt_prefix() {
        assert!(ultrathink(&config(None, &[(EFFORT, "ultrathink")])));
        assert!(!ultrathink(&config(None, &[(EFFORT, "high")])));
        assert_eq!(ultrathink_prefix("fix it"), "Ultrathink:\nfix it");
        assert_eq!(ultrathink_prefix(""), "Ultrathink:");
    }

    #[test]
    fn live_settings_normalize_the_spawn_equivalent_values() {
        let base = config(Some("claude-opus-5-5"), &[]);
        assert!(same_process(
            &base,
            &config(
                Some("claude-opus-5-5"),
                &[(THINKING, "false"), (FAST, "false"), (CONTEXT, "200k")]
            )
        ));
        assert_eq!(
            live_settings(&base),
            serde_json::json!({"effortLevel":null,"ultracode":false,"fastMode":false})
        );
        for settings in [
            vec![(EFFORT, "max")],
            vec![(THINKING, "true")],
            vec![(CONTEXT, "1m")],
        ] {
            let changed = config(Some("claude-opus-5-5"), &settings);
            assert!(!same_process(&base, &changed));
            assert!(!same_process(&changed, &base));
        }
    }
}
