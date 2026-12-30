use super::*;

fn config_options() -> Value {
    json!({
        "sessionId": "s1",
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-3.5-pro",
                "options": [
                    {"group": "gemini", "name": "Gemini", "options": [
                        {"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"},
                        {"value": "gemini-3.5-flash", "name": "Gemini 3.5 Flash", "description": "Fast"}
                    ]},
                    {"group": "other", "name": "Other", "options": [
                        {"value": "claude-sonnet-5", "name": "Claude Sonnet 5"}
                    ]}
                ]
            },
            {
                "id": "thinking",
                "name": "Thinking level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "medium",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"},
                    {"value": "max", "name": "Max"}
                ]
            },
            {"id": "verbose", "name": "Verbose", "type": "boolean", "currentValue": true}
        ]
    })
}

#[test]
fn runtime_config_options_become_the_model_catalog_with_its_thinking_levels() {
    let models = SessionConfig::read(&config_options()).catalog();
    let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(
        ids,
        ["gemini-3.5-pro", "gemini-3.5-flash", "claude-sonnet-5"]
    );
    assert!(models[0].default);
    assert!(!models[1].default);
    assert_eq!(models[1].description.as_deref(), Some("Fast"));
    let effort = &models[2].settings[0];
    assert_eq!(effort.id, EFFORT);
    assert_eq!(effort.default, "medium");
    let values: Vec<_> = effort
        .options
        .iter()
        .map(|choice| choice.value.as_str())
        .collect();
    assert_eq!(values, ["low", "medium", "max"]);
}

#[test]
fn legacy_model_and_mode_state_is_read_when_config_options_are_absent() {
    let config = SessionConfig::read(&json!({
        "models": {"currentModelId": "m1", "availableModels": [{"modelId": "m1", "name": "One"}]},
        "modes": {"currentModeId": "default", "availableModes": [
            {"id": "default", "name": "Default"},
            {"id": "accept-edits", "name": "Accept edits"}
        ]}
    }));
    assert_eq!(config.catalog()[0].name, "One");
    let mode = config.mode.as_ref().expect("mode");
    assert_eq!(mode.config_id, None);
    assert_eq!(
        set_option_call(
            "s1",
            mode,
            "accept-edits",
            Some(("session/set_mode", "modeId"))
        ),
        Some((
            "session/set_mode",
            json!({"sessionId": "s1", "modeId": "accept-edits"})
        ))
    );
    assert_eq!(set_option_call("s1", mode, "default", None), None);
}

#[test]
fn a_config_option_is_set_by_its_id() {
    let config = SessionConfig::read(&config_options());
    let model = config.model.as_ref().expect("model");
    assert_eq!(
        set_option_call(
            "s1",
            model,
            "gemini-3.5-flash",
            Some(("session/set_model", "modelId"))
        ),
        Some((
            "session/set_config_option",
            json!({"sessionId": "s1", "configId": "model", "value": "gemini-3.5-flash"})
        ))
    );
}

fn modes(current: &str, offered: &[&str]) -> Selector {
    Selector {
        config_id: Some("mode".into()),
        current: current.into(),
        choices: offered
            .iter()
            .map(|value| Choice {
                value: (*value).into(),
                name: (*value).into(),
                description: None,
            })
            .collect(),
    }
}

#[test]
fn supervised_leaves_agys_auto_mode_for_the_asking_mode() {
    let selector = modes("auto", &["default", "accept-edits", "auto", "plan"]);
    assert_eq!(
        mode_plan(Some(&selector), RuntimeMode::Supervised),
        ModePlan::Set("default".into())
    );
    assert_eq!(
        mode_plan(Some(&selector), RuntimeMode::AutoAcceptEdits),
        ModePlan::Set("accept-edits".into())
    );
    assert_eq!(
        mode_plan(Some(&selector), RuntimeMode::FullAccess),
        ModePlan::Set("default".into())
    );
    for asking in [
        RuntimeMode::Supervised,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ] {
        assert_eq!(
            mode_plan(None, asking),
            ModePlan::Missing {
                offered: Vec::new()
            }
        );
    }
    assert_eq!(mode_plan(None, RuntimeMode::FullAccess), ModePlan::Keep);
}

#[test]
fn auto_accept_edits_falls_back_to_an_asking_mode_when_agy_has_no_edit_mode() {
    let asking_only = modes("auto", &["default", "auto"]);
    assert_eq!(
        mode_plan(Some(&asking_only), RuntimeMode::AutoAcceptEdits),
        ModePlan::Set("default".into())
    );
    let already_asking = modes("default", &["default", "auto"]);
    assert_eq!(
        mode_plan(Some(&already_asking), RuntimeMode::AutoAcceptEdits),
        ModePlan::Keep
    );
    let neither = modes("auto", &["auto", "plan"]);
    assert_eq!(
        mode_plan(Some(&neither), RuntimeMode::AutoAcceptEdits),
        ModePlan::Missing {
            offered: vec!["auto".into(), "plan".into()]
        }
    );
}

#[test]
fn supervised_refuses_when_agy_offers_no_asking_mode() {
    let selector = modes("auto", &["auto", "plan"]);
    assert_eq!(
        mode_plan(Some(&selector), RuntimeMode::Supervised),
        ModePlan::Missing {
            offered: vec!["auto".into(), "plan".into()]
        }
    );
}

#[test]
fn auto_mode_selects_agys_auto_and_refuses_when_absent() {
    let offered = modes("default", &["default", "accept-edits", "auto", "plan"]);
    assert_eq!(
        mode_plan(Some(&offered), RuntimeMode::Auto),
        ModePlan::Set("auto".into())
    );
    let active = modes("auto", &["default", "accept-edits", "auto", "plan"]);
    assert_eq!(mode_plan(Some(&active), RuntimeMode::Auto), ModePlan::Keep);
    let unavailable = modes("default", &["default", "accept-edits", "plan"]);
    assert_eq!(
        mode_plan(Some(&unavailable), RuntimeMode::Auto),
        ModePlan::Missing {
            offered: vec!["default".into(), "accept-edits".into(), "plan".into()]
        }
    );
}

#[test]
fn capabilities_are_read_from_initialize() {
    let caps = capabilities(&json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {"image": true},
            "sessionCapabilities": {"resume": {}, "close": {}, "list": null},
            "_meta": {"antigravity": {"systemPrompt": {"append": true}}}
        }
    }));
    assert_eq!(
        caps,
        AgentCapabilities {
            resume: true,
            fork: false,
            close: true,
            load: true,
            image: true,
            system_prompt_append: true,
        }
    );
    assert_eq!(capabilities(&json!({})), AgentCapabilities::default());
}

#[test]
fn permission_replies_choose_only_the_one_time_choice() {
    let options = permission_options(&json!({"options": [
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "once", "name": "Allow", "kind": "allow_once"},
        {"optionId": "no", "name": "Deny", "kind": "reject_once"},
        {"optionId": "odd", "name": "Odd", "kind": "mystery"}
    ]}));
    assert_eq!(options.len(), 3);
    assert_eq!(choose(&options, true).map(|o| o.id.as_str()), Some("once"));
    assert_eq!(choose(&options, false).map(|o| o.id.as_str()), Some("no"));
    let lasting = permission_options(&json!({"options": [
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "never", "name": "Always deny", "kind": "reject_always"}
    ]}));
    assert!(choose(&lasting, true).is_none());
    assert!(choose(&lasting, false).is_none());
    assert_eq!(
        selected("once"),
        json!({"outcome": {"outcome": "selected", "optionId": "once"}})
    );
}

#[test]
fn plans_and_tool_details_read_acp_content() {
    let items = plan_items(&json!({"entries": [
        {"content": "Read the code", "priority": "high", "status": "completed"},
        {"content": "  ", "priority": "low", "status": "pending"},
        {"content": "Write the fix", "priority": "high", "status": "in_progress"}
    ]}))
    .expect("plan");
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].status, TaskStatus::InProgress);
    let update = json!({
        "locations": [{"path": "/w/a.rs", "line": 3}],
        "content": [
            {"type": "content", "content": {"type": "text", "text": "ok"}},
            {"type": "diff", "path": "/w/a.rs", "oldText": "a", "newText": "b"},
            {"type": "terminal", "terminalId": "t1"}
        ]
    });
    assert_eq!(tool_paths(&update), ["/w/a.rs"]);
    assert_eq!(tool_detail(&update).as_deref(), Some("ok\nEdited /w/a.rs"));
}

#[test]
fn agys_internal_placeholder_model_is_never_offered_or_taken_as_the_current_model() {
    let config = SessionConfig::read(&json!({"configOptions": [{
        "id": "model", "category": "model", "type": "select",
        "currentValue": "MODEL_PLACEHOLDER_M532",
        "options": [
            {"value": "MODEL_PLACEHOLDER_M532", "name": "Placeholder"},
            {"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"}
        ]
    }]}));
    let models = config.catalog();
    let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["gemini-3.5-pro"]);
    assert!(!models[0].default);
    assert_eq!(config.model.as_ref().map(Selector::reported), Some(None));
}

#[test]
fn prompt_usage_becomes_turn_metrics_and_accumulates_steers() {
    let mut usage = TurnUsage::default();
    assert_eq!(usage.add(&json!({"stopReason": "end_turn"})), None);
    assert_eq!(
        usage.add(&json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 0,
                "outputTokens": 0,
                "cachedReadTokens": 0,
                "cachedWriteTokens": 0
            }
        })),
        None
    );
    let first = usage
        .add(&json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 100,
                "outputTokens": 40,
                "cachedReadTokens": 900,
                "cachedWriteTokens": 0,
                "thoughtTokens": 10,
                "totalTokens": 1040
            }
        }))
        .expect("first turn metrics");
    assert_eq!(first.input_tokens, Some(100));
    assert_eq!(first.output_tokens, Some(40));
    assert_eq!(first.cache_read_tokens, Some(900));
    assert_eq!(first.cache_write_tokens, None);
    assert!((first.cache_hit_percent.expect("cache hit") - 90.0).abs() < 1e-6);

    let second = usage
        .add(&json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 300,
                "outputTokens": 60,
                "cachedReadTokens": 600,
                "cachedWriteTokens": 100,
                "totalTokens": 1060
            }
        }))
        .expect("accumulated turn metrics");
    assert_eq!(second.input_tokens, Some(400));
    assert_eq!(second.output_tokens, Some(100));
    assert_eq!(second.cache_read_tokens, Some(1500));
    assert_eq!(second.cache_write_tokens, Some(100));
    assert!((second.cache_hit_percent.expect("cache hit") - 75.0).abs() < 1e-6);
}

#[test]
fn null_cache_counters_do_not_report_zero_cache_hit_while_explicit_zero_does() {
    let mut unknown = TurnUsage::default();
    let null_metrics = unknown
        .add(&json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 200,
                "outputTokens": 50,
                "cachedReadTokens": null,
                "cachedWriteTokens": null
            }
        }))
        .expect("usage with null cache counters");
    assert_eq!(null_metrics.input_tokens, Some(200));
    assert_eq!(null_metrics.output_tokens, Some(50));
    assert_eq!(null_metrics.cache_hit_percent, None);

    let mut zero = TurnUsage::default();
    let zero_metrics = zero
        .add(&json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 200,
                "outputTokens": 50,
                "cachedReadTokens": 0,
                "cachedWriteTokens": null
            }
        }))
        .expect("usage with explicit zero cache read");
    assert_eq!(zero_metrics.cache_hit_percent, Some(0.0));
}

#[test]
fn per_model_effort_comes_from_available_models_and_omits_models_without_levels() {
    let mut config = SessionConfig::read(&json!({
        "sessionId": "s1",
        "models": {
            "currentModelId": "model-alpha-xhigh",
            "availableModels": [
                {"modelId": "model-alpha-high", "name": "Alpha (High)"},
                {"modelId": "model-alpha-xhigh", "name": "Alpha (XHigh)"},
                {"modelId": "model-alpha-medium", "name": "Alpha (Medium)"},
                {"modelId": "model-alpha-low", "name": "Alpha (Low)"},
                {"modelId": "model-beta-medium", "name": "Beta (Medium)"},
                {"modelId": "model-beta-high", "name": "Beta (High)"},
                {"modelId": "model-beta-low", "name": "Beta (Low)"},
                {"modelId": "model-orchestrator-alpha", "name": "Orchestrator (Alpha)"},
                {"modelId": "model-orchestrator", "name": "Orchestrator (Beta)"}
            ]
        },
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "model-alpha",
                "options": [
                    {"value": "model-alpha", "name": "Alpha"},
                    {"value": "model-beta", "name": "Beta"},
                    {"value": "model-orchestrator-alpha", "name": "Orchestrator (Alpha)"},
                    {"value": "model-orchestrator", "name": "Orchestrator (Beta)"}
                ]
            },
            {
                "id": "thought_level",
                "name": "Thinking Level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "xhigh",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"},
                    {"value": "high", "name": "High"},
                    {"value": "xhigh", "name": "Extra"}
                ]
            }
        ]
    }));

    let check = |models: &[ModelInfo]| {
        let find = |id: &str| models.iter().find(|m| m.id == id).expect(id);
        let alpha = &find("model-alpha").settings[0];
        let alpha_vals: Vec<&str> = alpha.options.iter().map(|c| c.value.as_str()).collect();
        let alpha_labels: Vec<&str> = alpha.options.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(alpha_vals, ["low", "medium", "high", "xhigh"]);
        assert_eq!(alpha_labels, ["Low", "Medium", "High", "Extra"]);
        assert_eq!(alpha.default, "xhigh");

        let beta = &find("model-beta").settings[0];
        let beta_vals: Vec<&str> = beta.options.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(beta_vals, ["low", "medium", "high"]);
        assert!(
            beta_vals.contains(&beta.default.as_str()),
            "beta default {:?} must be offered by beta",
            beta.default
        );

        assert!(find("model-orchestrator-alpha").settings.is_empty());
        assert!(find("model-orchestrator").settings.is_empty());
    };

    check(&config.catalog());

    config.absorb(&json!({
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "model-alpha",
                "options": [
                    {"value": "model-alpha", "name": "Alpha"},
                    {"value": "model-beta", "name": "Beta"},
                    {"value": "model-orchestrator-alpha", "name": "Orchestrator (Alpha)"},
                    {"value": "model-orchestrator", "name": "Orchestrator (Beta)"}
                ]
            },
            {
                "id": "thought_level",
                "name": "Thinking Level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "xhigh",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"},
                    {"value": "high", "name": "High"},
                    {"value": "xhigh", "name": "Extra"}
                ]
            }
        ]
    }));
    check(&config.catalog());
}

#[test]
fn fork_capability_is_read_from_session_capabilities() {
    let advertised = capabilities(&json!({
        "agentCapabilities": {
            "sessionCapabilities": {
                "resume": {},
                "close": {},
                "fork": {}
            }
        }
    }));
    assert!(advertised.fork);
    assert!(advertised.resume);
    assert!(advertised.close);

    let absent = capabilities(&json!({
        "agentCapabilities": {
            "sessionCapabilities": {
                "resume": {}
            }
        }
    }));
    assert!(!absent.fork);

    let disabled = capabilities(&json!({
        "agentCapabilities": {
            "sessionCapabilities": {
                "fork": false
            }
        }
    }));
    assert!(!disabled.fork);
}

#[test]
fn full_access_leaves_auto_mode_and_keeps_default_or_absent() {
    let from_auto = SessionConfig::read(&json!({
        "configOptions": [{
            "id": "mode",
            "category": "mode",
            "type": "select",
            "currentValue": "auto",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "auto", "name": "Auto"}
            ]
        }]
    }));
    assert_eq!(
        mode_plan(from_auto.mode.as_ref(), RuntimeMode::FullAccess),
        ModePlan::Set("default".into())
    );

    let from_default = SessionConfig::read(&json!({
        "configOptions": [{
            "id": "mode",
            "category": "mode",
            "type": "select",
            "currentValue": "default",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "auto", "name": "Auto"}
            ]
        }]
    }));
    assert_eq!(
        mode_plan(from_default.mode.as_ref(), RuntimeMode::FullAccess),
        ModePlan::Keep
    );
    assert_eq!(mode_plan(None, RuntimeMode::FullAccess), ModePlan::Keep);
}
