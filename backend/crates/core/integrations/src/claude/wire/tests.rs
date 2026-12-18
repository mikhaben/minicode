use minicode_protocol::sessions::{RuntimeMode, TaskStatus};

use super::*;

fn launch(config: &TurnConfig, resume: Option<&'static str>) -> Vec<String> {
    spawn_args(&Launch {
        config,
        isolated: false,
        user_hooks: true,
        disable_subagents: false,
        resume,
        session_id: Some("new"),
        instructions: None,
        agent_socket: None,
        objectives_file: None,
    })
}

#[test]
fn error_results_labelled_success_fail_the_turn() {
    let rate_limited = json!({
        "type": "result", "subtype": "success", "is_error": true,
        "api_error_status": 429, "result": "API Error: 429 rate_limit_error",
    });
    assert_eq!(
        result_outcome(&rate_limited),
        TurnOutcome::Failed {
            message: "API Error: 429 rate_limit_error".into(),
            auth_required: false,
            unavailable: Some(FallbackReason::RateLimited),
        }
    );
    let signed_out = json!({
        "type": "result", "subtype": "success", "is_error": true,
        "terminal_reason": "api_error",
    });
    assert_eq!(
        result_outcome(&signed_out),
        TurnOutcome::Failed {
            message: "Claude gave up after repeated API errors.".into(),
            auth_required: false,
            unavailable: None,
        }
    );
    let logged_out = json!({
        "type": "result", "subtype": "success", "is_error": true,
        "result": "Not logged in · Please run /login",
    });
    assert_eq!(
        result_outcome(&logged_out),
        TurnOutcome::Failed {
            message: "Not logged in · Please run /login".into(),
            auth_required: true,
            unavailable: None,
        }
    );
    let stopped = json!({
        "type": "result", "subtype": "error_during_execution", "is_error": true,
        "terminal_reason": "aborted_streaming",
    });
    assert_eq!(result_outcome(&stopped), TurnOutcome::Cancelled);
    let ok = json!({"type": "result", "subtype": "success", "is_error": false});
    assert_eq!(result_outcome(&ok), TurnOutcome::Completed);
}

#[test]
fn the_config_reaches_the_command_line() {
    let config = TurnConfig {
        model: Some("claude-opus-4-6".into()),
        model_settings: [("effort", "xhigh"), ("context", "1m"), ("fast", "true")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
        ..TurnConfig::default()
    };
    let args = launch(&config, None);
    for run in [
        &[
            "--settings",
            r#"{"showThinkingSummaries":true,"fastMode":true}"#,
        ][..],
        &["--model", "claude-opus-4-6[1m]", "--effort", "max"],
        &["--permission-mode", "default", "--session-id", "new"],
    ] {
        assert!(
            args.windows(run.len()).any(|w| w == run),
            "{run:?} in {args:?}"
        );
    }
}

#[test]
fn instructions_append_to_the_system_prompt() {
    let config = TurnConfig::default();
    let with = |instructions| {
        spawn_args(&Launch {
            config: &config,
            isolated: false,
            user_hooks: true,
            disable_subagents: false,
            resume: None,
            session_id: Some("new"),
            instructions,
            agent_socket: None,
            objectives_file: None,
        })
    };
    let args = with(Some("Operator context"));
    assert_eq!(
        args[args.len() - 2..],
        ["--append-system-prompt", "Operator context"]
    );
    for none in [None, Some("")] {
        let args = with(none);
        assert!(
            !args.iter().any(|arg| arg == "--append-system-prompt"),
            "{args:?}"
        );
    }
}

#[test]
fn objectives_hook_changes_only_settings_and_quotes_the_path() {
    let config = TurnConfig::default();
    let mut launch = Launch {
        config: &config,
        isolated: false,
        user_hooks: false,
        disable_subagents: false,
        resume: None,
        session_id: Some("new"),
        instructions: None,
        agent_socket: None,
        objectives_file: None,
    };
    let before = spawn_args(&launch);
    launch.objectives_file = Some(Path::new("/tmp/it's/objectives.md"));
    let mut after = spawn_args(&launch);
    let at = after.iter().position(|arg| arg == "--settings").unwrap() + 1;
    let settings: Value = serde_json::from_str(&after[at]).unwrap();
    assert_eq!(
        settings,
        json!({
            "showThinkingSummaries":true, "disableAllHooks":true,
            "hooks":{"SessionStart":[{"matcher":"compact","hooks":[{"type":"command","command":"cat '/tmp/it'\"'\"'s/objectives.md'"}]}]},
        })
    );
    after[at] = before[at].clone();
    assert_eq!(after, before);
    launch.isolated = true;
    let isolated = spawn_args(&launch);
    let at = isolated.iter().position(|arg| arg == "--settings").unwrap() + 1;
    let settings: Value = serde_json::from_str(&isolated[at]).unwrap();
    assert!(settings.get("hooks").is_none());
}

#[test]
fn resume_wins_over_a_new_session_id() {
    let config = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..TurnConfig::default()
    };
    let args = launch(&config, Some("abc"));
    assert!(args.windows(2).any(|w| w == ["--resume", "abc"]));
    assert!(!args.iter().any(|a| a == "--session-id"));
    assert!(
        args.iter()
            .any(|a| a == "--allow-dangerously-skip-permissions")
    );
}

#[test]
fn an_isolated_run_never_bypasses_permissions() {
    let config = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..TurnConfig::default()
    };
    let args = spawn_args(&Launch {
        config: &config,
        isolated: true,
        user_hooks: true,
        disable_subagents: false,
        resume: None,
        session_id: Some("new"),
        instructions: None,
        agent_socket: None,
        objectives_file: None,
    });
    for absent in [
        "--permission-mode",
        "--allow-dangerously-skip-permissions",
        "--permission-prompt-tool",
    ] {
        assert!(!args.iter().any(|a| a == absent), "{absent} in {args:?}");
    }
    assert_eq!(args, catalog_args("new"));
}

#[test]
fn each_runtime_mode_has_its_own_permission_mode() {
    let mode_args = |runtime_mode| {
        let config = TurnConfig {
            runtime_mode,
            ..TurnConfig::default()
        };
        let args = launch(&config, None);
        let at = args
            .iter()
            .position(|a| a == "--permission-mode")
            .expect("a permission mode");
        let dangerous = args
            .iter()
            .any(|a| a == "--allow-dangerously-skip-permissions");
        (args[at + 1].clone(), dangerous)
    };
    for (runtime_mode, mode, dangerous) in [
        (RuntimeMode::Supervised, "default", false),
        (RuntimeMode::Unknown, "default", false),
        (RuntimeMode::AutoAcceptEdits, "acceptEdits", false),
        (RuntimeMode::Auto, "auto", false),
        (RuntimeMode::FullAccess, "bypassPermissions", true),
    ] {
        assert_eq!(
            mode_args(runtime_mode),
            (mode.to_owned(), dangerous),
            "{runtime_mode:?}"
        );
    }
}

#[test]
fn only_notable_status_lines_and_compactions_show() {
    let status = |message: &str| {
        status_text(&json!({"type": "system", "subtype": "status", "message": message}))
    };
    assert_eq!(status("Responding…"), None);
    assert_eq!(status("requesting"), None);
    assert_eq!(
        status("Retrying in 5s (attempt 2)"),
        Some(("Retrying in 5s (attempt 2)".into(), false))
    );
    assert_eq!(
        status_text(&json!({"type": "system", "subtype": "compact_boundary"})),
        Some(("Compacted context".into(), true))
    );
    assert_eq!(
        status_text(&json!({"type": "system", "subtype": "init"})),
        None
    );
}

#[test]
fn a_compaction_shows_while_it_runs() {
    assert_eq!(
        status_text(&json!({"type": "system", "subtype": "status", "status": "compacting"})),
        Some(("Compacting context…".into(), false))
    );
    assert_eq!(
        status_text(
            &json!({"type": "system", "subtype": "status", "status": null,
                "compact_result": "success"})
        ),
        None
    );
}

#[test]
fn todo_items_keep_text_and_status() {
    let items = todo_items(&json!({"todos": [
        {"content": "Read", "status": "completed"},
        {"content": "Write", "status": "in_progress", "id": 7},
        {"content": " ", "activeForm": "Testing", "status": "canceled"},
        {"content": " "},
    ]}))
    .expect("a todo list");
    let got: Vec<(Option<&str>, &str, TaskStatus)> = items
        .iter()
        .map(|item| (item.id.as_deref(), item.text.as_str(), item.status))
        .collect();
    assert_eq!(
        got,
        [
            (None, "Read", TaskStatus::Completed),
            (Some("7"), "Write", TaskStatus::InProgress),
            (None, "Testing", TaskStatus::Cancelled),
        ]
    );
    assert!(todo_items(&json!({"items": []})).is_none());
}

#[test]
fn a_failed_turn_infers_sign_in_from_its_text_unless_the_status_already_said_so() {
    for (message, auth) in crate::test_helpers::FAILURE_TEXTS {
        let outcome = crate::test_helpers::failure_text_outcome;
        assert_eq!(
            TurnOutcome::failed(message.into()),
            outcome(message, auth),
            "{message}"
        );
        assert_eq!(
            TurnOutcome::failed_as(message.into(), true),
            outcome(message, true),
            "{message}"
        );
    }
}
