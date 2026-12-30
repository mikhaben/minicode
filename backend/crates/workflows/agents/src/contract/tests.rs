use super::*;
use minicode_protocol::minibot::MINIBOT_APP;

const MINICODE: AppId = AppId::new("minicode");

#[test]
fn a_full_disk_in_the_agents_store_reaches_the_agent_as_storage_full() {
    let full = minicode_platform::store::StoreError::Sqlite(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
        None,
    ));
    let failure = AgentFailure::from(full);
    assert_eq!(failure.code, AgentErrorCode::Blocked);
    assert_eq!(
        failure
            .data
            .and_then(|data| data["reason"].as_str().map(str::to_owned)),
        Some("storage_full".to_owned())
    );
}

#[test]
fn the_triggers_help_names_every_event_and_filter() {
    let help = CATALOG["actions"]["automations.save"]["fields"]["triggers"]["description"]
        .as_str()
        .unwrap();
    let mut names: Vec<&str> = vec!["actor", "labels", "ignoreBots", "ignoreDrafts"];
    for descriptor in [
        minicode_forges::github::DESCRIPTOR,
        minicode_forges::gitlab::DESCRIPTOR,
    ] {
        let words = descriptor.events;
        names.extend(words.all());
    }
    for name in names {
        assert!(help.contains(name), "{name} is not in: {help}");
    }
}

const AUTOMATIONS: [&str; 6] = [
    "automations list",
    "automations get",
    "automations save",
    "automations delete",
    "automations run",
    "automations runs",
];

fn names(mode: AgentMode, app: AppId) -> Vec<String> {
    commands(mode, app)
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["command"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn help_lists_what_the_session_may_do_with_an_example_each() {
    let orchestrate = names(AgentMode::Orchestrate, MINICODE);
    let operator = names(AgentMode::Operator, MINICODE);
    let own = names(AgentMode::Own, MINICODE);
    for name in [
        "sessions start",
        "sessions send",
        "worktrees remove",
        "artifacts write",
        "accounts usage",
    ] {
        assert!(orchestrate.contains(&name.to_owned()), "{name}");
        assert!(operator.contains(&name.to_owned()), "{name}");
    }
    for name in [
        "projects list",
        "sessions watch",
        "notes write",
        "folders move",
    ] {
        assert!(!orchestrate.contains(&name.to_owned()), "{name}");
        assert!(operator.contains(&name.to_owned()), "{name}");
    }
    assert_eq!(
        own,
        [
            "whoami",
            "deliveries get",
            "team list",
            "team update",
            "team send",
            "team ask",
            "team read",
            "sessions read",
            "sessions ask",
            "sessions answer",
            "sessions send",
            "artifacts write",
            "artifacts list",
            "artifacts read",
            "badge set",
            "badge clear",
            "sticky add",
            "sticky async-ask",
            "sticky decide",
            "sticky resolve",
            "sticky list",
            "visuals show",
            "machines list",
            "machines status"
        ]
    );
    assert!(!operator.iter().any(|name| name.contains("respond")));
    assert!(orchestrate.contains(&"sessions pause".to_owned()));
    assert!(!operator.contains(&"sessions pause".to_owned()));
    assert!(!names(AgentMode::Orchestrate, MINIBOT_APP).contains(&"sessions pause".to_owned()));
    assert_eq!(orchestrate.len(), 42);
    assert_eq!(operator.len(), 46);
    for mode in [AgentMode::Orchestrate, AgentMode::Operator, AgentMode::Own] {
        for command in commands(mode, MINICODE).as_array().unwrap() {
            let example = command["example"].as_str().unwrap();
            let name = command["command"].as_str().unwrap();
            assert!(
                example.starts_with(&format!("minicode-cli {name}")),
                "{example}"
            );
            assert!(!command["does"].as_str().unwrap().is_empty(), "{name}");
        }
        let text = commands(mode, MINICODE).to_string().to_lowercase();
        assert!(!text.contains("orchestrat"), "{text}");
    }
}

#[test]
fn command_help_shows_the_fields_of_the_mode_and_refusals_name_the_permission() {
    let start = command_help(AgentMode::Orchestrate, MINICODE, "sessions.start").unwrap();
    let fields = start["fields"].as_object().unwrap();
    assert!(
        fields["--prompt"]
            .as_str()
            .unwrap()
            .starts_with("string, required:")
    );
    assert!(fields.contains_key("--allowAgents"));
    for action in ["sessions.start", "sessions.send"] {
        let help = command_help(AgentMode::Orchestrate, MINICODE, action).unwrap();
        assert!(help["fields"].get("--after").is_some());
        for (mode, app) in [
            (AgentMode::Operator, MINICODE),
            (AgentMode::Orchestrate, MINIBOT_APP),
        ] {
            let other = command_help(mode, app, action).unwrap();
            assert!(other["fields"].get("--after").is_none());
        }
    }
    let pause = command_help(AgentMode::Orchestrate, MINICODE, "sessions.pause").unwrap();
    assert_eq!(pause["fields"], json!({}));
    for field in ["--projectCwd", "--workspaceMode", "--worktreeBase"] {
        assert!(fields.contains_key(field), "{field}");
    }
    for field in ["--runtimeMode", "--watch", "--draft", "--reveal"] {
        assert!(!fields.contains_key(field), "{field}");
    }
    for action in ["worktrees.list", "worktrees.create", "worktrees.remove"] {
        let help = command_help(AgentMode::Orchestrate, MINICODE, action).unwrap();
        assert!(help["fields"].get("--projectCwd").is_some(), "{help}");
    }
    let operator = command_help(AgentMode::Operator, MINICODE, "sessions.start").unwrap();
    assert!(operator["fields"].get("--projectCwd").is_some());
    assert!(operator["fields"].get("--allowAgents").is_none());
    let refused = command_help(AgentMode::Own, MINICODE, "sessions.start").unwrap_err();
    assert_eq!(refused.code, AgentErrorCode::Forbidden);
    assert_eq!(refused.data.unwrap()["permission"], "start-agents");
    let refused = validate_agent_input(
        AgentMode::Orchestrate,
        MINICODE,
        "projects.list",
        &Map::new(),
    )
    .unwrap_err();
    assert_eq!(refused.code, AgentErrorCode::Forbidden);
    assert_eq!(refused.data.unwrap()["permission"], "operator");
}

#[test]
fn flag_values_take_their_field_types_and_refusals_say_what_works() {
    let mut input = Map::new();
    input.insert("sessionId".into(), json!("s1"));
    input.insert("limit".into(), json!("2"));
    input.insert("before".into(), json!("42"));
    coerce("sessions.read", &mut input);
    assert_eq!(input["limit"], json!(2));
    assert_eq!(input["before"], json!("42"));
    validate_agent_input(AgentMode::Orchestrate, MINICODE, "sessions.read", &input).unwrap();
    let mut unknown = Map::new();
    unknown.insert("prompt".into(), json!("Go"));
    unknown.insert("brief".into(), json!("x"));
    let refused =
        validate_agent_input(AgentMode::Orchestrate, MINICODE, "sessions.start", &unknown)
            .unwrap_err();
    assert_eq!(refused.code, AgentErrorCode::InvalidInput);
    assert!(
        refused.message.contains("no field --brief"),
        "{}",
        refused.message
    );
    assert!(refused.message.contains("--prompt"), "{}", refused.message);
    let refused = validate_agent_input(
        AgentMode::Orchestrate,
        MINICODE,
        "sessions.send",
        &Map::new(),
    )
    .unwrap_err();
    assert!(
        refused
            .message
            .starts_with("Missing --prompt, --sessionId. Example: minicode-cli sessions send"),
        "{}",
        refused.message
    );
    assert_eq!(action_name("sessions  start"), "sessions.start");
}

#[test]
fn group_help_lists_the_groups_commands_of_the_mode() {
    let listed = |mode| -> Vec<String> {
        command_help(mode, MINICODE, "sessions").unwrap()["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command["command"].as_str().unwrap().to_owned())
            .collect()
    };
    let orchestrate = listed(AgentMode::Orchestrate);
    assert!(
        orchestrate.contains(&"sessions start".to_owned()),
        "{orchestrate:?}"
    );
    assert!(orchestrate.iter().all(|name| name.starts_with("sessions ")));
    assert!(!orchestrate.contains(&"sessions watch".to_owned()));
    assert!(listed(AgentMode::Operator).contains(&"sessions watch".to_owned()));
    assert!(command_help(AgentMode::Own, MINICODE, "nothing").is_err());
}

#[test]
fn automation_commands_serve_both_apps_agents() {
    for mode in [AgentMode::Orchestrate, AgentMode::Operator] {
        for app in [MINICODE, MINIBOT_APP] {
            let listed = names(mode, app);
            for name in AUTOMATIONS {
                assert!(listed.contains(&name.to_owned()), "{name}");
            }
            let group = command_help(mode, app, "automations").unwrap();
            assert_eq!(
                group["commands"].as_array().unwrap().len(),
                AUTOMATIONS.len()
            );
            validate_agent_input(mode, app, "automations.list", &Map::new()).unwrap();
        }
    }
    for app in [MINICODE, MINIBOT_APP] {
        assert!(!names(AgentMode::Own, app).contains(&"automations list".to_owned()));
        let refused =
            validate_agent_input(AgentMode::Own, app, "automations.list", &Map::new()).unwrap_err();
        assert_eq!(refused.code, AgentErrorCode::Forbidden, "{refused:?}");
        assert_eq!(refused.data.unwrap()["permission"], "start-agents");
    }
}

#[test]
fn badge_commands_serve_only_minicode_sessions() {
    let mut input = Map::new();
    input.insert("key".into(), json!("role"));
    input.insert("text".into(), json!("captain"));
    for mode in [AgentMode::Own, AgentMode::Orchestrate, AgentMode::Operator] {
        assert!(names(mode, MINICODE).contains(&"badge set".to_owned()));
        assert!(!names(mode, MINIBOT_APP).contains(&"badge set".to_owned()));
        validate_agent_input(mode, MINICODE, "badge.set", &input).unwrap();
        let refused = validate_agent_input(mode, MINIBOT_APP, "badge.set", &input).unwrap_err();
        assert_eq!(refused.code, AgentErrorCode::Forbidden);
        assert_eq!(refused.data.unwrap()["reason"], "minicode_app_only");
    }
}

#[test]
fn automation_save_takes_a_pause_and_triggers_as_a_flag_gives_them() {
    let mut pause = Map::new();
    pause.insert("id".into(), json!("x"));
    pause.insert("enabled".into(), json!("false"));
    coerce("automations.save", &mut pause);
    assert_eq!(pause["enabled"], json!(false));
    validate_agent_input(AgentMode::Orchestrate, MINICODE, "automations.save", &pause).unwrap();
    let mut triggers = Map::new();
    triggers.insert("triggers".into(), json!(r#"[{"kind": "time"}]"#));
    coerce("automations.save", &mut triggers);
    assert_eq!(triggers["triggers"], json!([{ "kind": "time" }]));
    validate_agent_input(
        AgentMode::Orchestrate,
        MINICODE,
        "automations.save",
        &triggers,
    )
    .unwrap();
    let mut wrong = Map::new();
    wrong.insert("triggers".into(), json!(["time"]));
    let refused =
        validate_agent_input(AgentMode::Orchestrate, MINICODE, "automations.save", &wrong)
            .unwrap_err();
    assert_eq!(refused.code, AgentErrorCode::InvalidInput);
}

#[test]
fn removed_delegation_verbs_and_flags_are_absent_from_help_and_refused() {
    for removed in ["sessions.report", "sessions.followup"] {
        for mode in [AgentMode::Own, AgentMode::Orchestrate, AgentMode::Operator] {
            let err = validate_agent_input(mode, MINICODE, removed, &Map::new()).unwrap_err();
            assert_eq!(err.code, AgentErrorCode::InvalidInput, "{removed} {mode:?}");
            assert!(command_help(mode, MINICODE, removed).is_err());
        }
    }
    for mode in [AgentMode::Own, AgentMode::Orchestrate] {
        for app in [MINICODE, MINIBOT_APP] {
            let send = command_help(mode, app, "sessions.send").unwrap();
            let does = send["does"].as_str().unwrap().to_lowercase();
            let example = send["example"].as_str().unwrap().to_lowercase();
            for forbidden in ["report", "info", "force-steer", "--wake", "--sessionid"] {
                assert!(!does.contains(forbidden), "{app} {mode:?} does: {does}");
                assert!(
                    !example.contains(forbidden),
                    "{app} {mode:?} example: {example}"
                );
            }
            let fields = send["fields"].as_object().unwrap();
            assert!(fields.contains_key("--to"), "{fields:?}");
            assert!(!fields.contains_key("--wake"), "{fields:?}");
            assert!(!fields.contains_key("--sessionId"), "{fields:?}");
            assert!(!fields.contains_key("--no-start"));
            if app == MINICODE && mode == AgentMode::Orchestrate {
                let mode_help = fields["--mode"].as_str().unwrap();
                assert!(
                    mode_help.contains("passive")
                        && mode_help.contains("queue")
                        && mode_help.contains("interrupt"),
                    "{mode_help}"
                );
            } else if app == MINICODE && mode == AgentMode::Own {
                let mode_help = fields["--mode"].as_str().unwrap();
                assert!(mode_help.contains("passive"), "{mode_help}");
                assert!(
                    !mode_help.contains("queue") && !mode_help.contains("interrupt"),
                    "{mode_help}"
                );
            } else {
                assert!(!fields.contains_key("--mode"));
            }
        }
    }
    for bad in [
        json!({"to": "parent", "mode": "info", "prompt": "x"}),
        json!({"to": "child", "mode": "force-steer", "prompt": "x"}),
        json!({"to": "parent", "wake": true, "prompt": "x"}),
        json!({"to": "parent", "noStart": true, "prompt": "x"}),
    ] {
        let input = bad.as_object().unwrap().clone();
        let err = validate_agent_input(AgentMode::Orchestrate, MINICODE, "sessions.send", &input)
            .unwrap_err();
        assert_eq!(err.code, AgentErrorCode::InvalidInput, "{bad}");
    }
    for kept in [
        "sessions.get",
        "sessions.read",
        "sessions.stop",
        "sessions.archive",
        "sessions.unarchive",
    ] {
        let help = command_help(AgentMode::Orchestrate, MINICODE, kept).unwrap();
        assert!(help["fields"].get("--sessionId").is_some(), "{kept}");
    }
}

#[test]
fn sticky_notes_serve_every_minicode_mode_and_say_how_responses_arrive() {
    for mode in [AgentMode::Orchestrate, AgentMode::Operator, AgentMode::Own] {
        let group = command_help(mode, MINICODE, "sticky").unwrap();
        let listed: Vec<&str> = group["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            listed,
            [
                "sticky add",
                "sticky async-ask",
                "sticky decide",
                "sticky resolve",
                "sticky list"
            ]
        );
        let refused =
            validate_agent_input(mode, MINIBOT_APP, "sticky.add", &Map::new()).unwrap_err();
        assert_eq!(refused.data.unwrap()["reason"], "minicode_app_only");
    }
    let ask = command_help(AgentMode::Own, MINICODE, "sticky.async-ask").unwrap();
    let does = ask["does"].as_str().unwrap();
    for promise in ["does not block", "arrives later as a message", "dismiss"] {
        assert!(does.contains(promise), "{promise}: {does}");
    }
    let mut input = Map::new();
    input.insert("prompt".to_owned(), json!("Ship it?"));
    input.insert("choices".to_owned(), json!("[\"yes\",\"no\"]"));
    coerce("sticky.async-ask", &mut input);
    assert_eq!(input["choices"], json!(["yes", "no"]));
    validate_agent_input(AgentMode::Own, MINICODE, "sticky.async-ask", &input).unwrap();
}

#[test]
fn guessed_todo_commands_point_to_native_progress_tools_and_deliveries_get_is_scoped() {
    for guessed in ["todo", "todos.list", "tasks.add"] {
        let err = validate_agent_input(AgentMode::Own, MINICODE, guessed, &Map::new()).unwrap_err();
        assert_eq!(err.code, AgentErrorCode::InvalidInput);
        assert!(
            err.message.contains("native progress/todo tools"),
            "{}",
            err.message
        );
        let help_err = command_help(AgentMode::Own, MINICODE, guessed).unwrap_err();
        assert!(
            help_err.message.contains("native progress/todo tools"),
            "{}",
            help_err.message
        );
    }
    for mode in [AgentMode::Own, AgentMode::Orchestrate, AgentMode::Operator] {
        for app in [MINICODE, MINIBOT_APP] {
            let help = command_help(mode, app, "deliveries.get").unwrap();
            assert!(help["fields"].get("--id").is_some(), "{help}");
            let mut input = Map::new();
            input.insert("id".into(), json!("coord:p:req-1"));
            validate_agent_input(mode, app, "deliveries.get", &input).unwrap();
        }
    }
    let own_read = command_help(AgentMode::Own, MINICODE, "sessions.read").unwrap();
    assert!(
        own_read["does"]
            .as_str()
            .unwrap()
            .contains("Cannot read your parent"),
        "{own_read}"
    );
    let mut passive_parent = Map::new();
    passive_parent.insert("to".into(), json!("parent"));
    passive_parent.insert("mode".into(), json!("passive"));
    passive_parent.insert("prompt".into(), json!("FYI"));
    let action = addressed(
        "sessions.send",
        AgentMode::Own,
        MINICODE,
        &mut passive_parent,
    )
    .unwrap();
    validate_agent_input(AgentMode::Own, MINICODE, action, &passive_parent).unwrap();
    let mut operator_passive = Map::new();
    operator_passive.insert("to".into(), json!("s1"));
    operator_passive.insert("mode".into(), json!("passive"));
    operator_passive.insert("prompt".into(), json!("FYI"));
    let err = addressed(
        "sessions.send",
        AgentMode::Operator,
        MINICODE,
        &mut operator_passive,
    )
    .unwrap_err();
    assert_eq!(err.code, AgentErrorCode::Forbidden);
}

#[test]
fn team_commands_and_start_flag_are_minicode_only_and_excluded_from_operator() {
    let team_cmds = [
        "team list",
        "team update",
        "team send",
        "team ask",
        "team read",
    ];
    for mode in [AgentMode::Own, AgentMode::Orchestrate] {
        let listed = names(mode, MINICODE);
        for cmd in team_cmds {
            assert!(listed.contains(&cmd.to_owned()), "{mode:?} missing {cmd}");
        }
        let minibot_listed = names(mode, MINIBOT_APP);
        for cmd in team_cmds {
            assert!(
                !minibot_listed.contains(&cmd.to_owned()),
                "minibot {mode:?} must not expose {cmd}"
            );
        }
        let refused =
            validate_agent_input(mode, MINIBOT_APP, "team.list", &Map::new()).unwrap_err();
        assert_eq!(refused.code, AgentErrorCode::Forbidden);
        assert_eq!(refused.data.unwrap()["reason"], "minicode_app_only");
    }
    let operator_listed = names(AgentMode::Operator, MINICODE);
    for cmd in team_cmds {
        assert!(!operator_listed.contains(&cmd.to_owned()), "{cmd}");
    }
    let op_refused =
        validate_agent_input(AgentMode::Operator, MINICODE, "team.list", &Map::new()).unwrap_err();
    assert_eq!(op_refused.code, AgentErrorCode::Forbidden);

    let start_help = command_help(AgentMode::Orchestrate, MINICODE, "sessions.start").unwrap();
    assert!(
        start_help["fields"]["--team"]
            .as_str()
            .unwrap()
            .contains("team_name_bytes=64"),
        "{start_help}"
    );
    let op_start_help = command_help(AgentMode::Operator, MINICODE, "sessions.start").unwrap();
    assert!(op_start_help["fields"].get("--team").is_none());
    let bot_start_help =
        command_help(AgentMode::Orchestrate, MINIBOT_APP, "sessions.start").unwrap();
    assert!(bot_start_help["fields"].get("--team").is_none());

    let mut update = Map::new();
    update.insert("summary".into(), json!("Wired store"));
    update.insert("claims".into(), json!(r#"["src/a.rs"]"#));
    update.insert("dependencies".into(), json!(r#"["schema"]"#));
    update.insert(
        "checks".into(),
        json!(r#"{"status":"pass","summary":"tests ok"}"#),
    );
    coerce("team.update", &mut update);
    validate_agent_input(AgentMode::Own, MINICODE, "team.update", &update).unwrap();
}

#[test]
fn minicode_parent_send_help_makes_wake_standard_and_passive_fyi_only() {
    for mode in [AgentMode::Own, AgentMode::Orchestrate] {
        let help = command_help(mode, MINICODE, "sessions.send").unwrap();
        let does = help["does"].as_str().unwrap();
        let mode_help = help["fields"]["--mode"].as_str().unwrap();
        assert!(
            does.contains("milestone") && does.contains("review"),
            "{mode:?} does: {does}"
        );
        assert!(
            does.contains("sessions ask") && does.contains("outcome"),
            "{mode:?} does: {does}"
        );
        assert!(
            does.contains("--mode passive") && does.contains("FYI"),
            "{mode:?} does: {does}"
        );
        assert!(
            mode_help.contains("FYI") && mode_help.contains("Omit --mode"),
            "{mode:?} --mode: {mode_help}"
        );

        let minibot_help = command_help(mode, MINIBOT_APP, "sessions.send").unwrap();
        let minibot_does = minibot_help["does"].as_str().unwrap();
        assert!(!minibot_does.contains("--mode passive"), "{minibot_does}");
        assert!(minibot_help["fields"].get("--mode").is_none());
    }
}
