use super::*;

#[tokio::test]
async fn a_config_change_restarts_the_cli_on_the_same_conversation() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_dir().join("34-live-access"),
        &fake_harness(),
        Start::Fresh,
    );
    let home = PathBuf::from(fixture.request.env.0.get(OsStr::new("HOME")).unwrap());
    let expected = transcript(&home, &fixture.request.cwd, SESSION_ID);
    let mut direct = Direct::open(fixture.request).await;
    let opus = TurnConfig {
        model: Some("claude-opus-5-5".into()),
        ..TurnConfig::default()
    };
    let first = TurnInput {
        config: opus.clone(),
        ..prompt("first")
    };
    assert_eq!(direct.session.submit(first).await, Admission::Accepted);
    direct.until(|signals| settled(signals).len() == 1).await;
    let second = TurnInput {
        config: TurnConfig {
            runtime_mode: RuntimeMode::AutoAcceptEdits,
            ..opus
        },
        ..prompt("second")
    };
    assert_eq!(direct.session.submit(second).await, Admission::Accepted);
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    direct.close().await;
    let bound: Vec<&HarnessSignal> = signals
        .iter()
        .filter(|s| matches!(s, HarnessSignal::Bound { .. }))
        .collect();
    let bound_to = |model: &str| HarnessSignal::Bound {
        resume: ResumeRef(SESSION_ID.into()),
        model: Some(model.into()),
        transcript: expected.clone(),
    };
    assert_eq!(bound, [&bound_to(MODEL), &bound_to("claude-opus-5-5")]);
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    assert_eq!(
        count(&signals, |s| matches!(s, HarnessSignal::Exited { .. })),
        0,
        "{signals:#?}"
    );
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(started(&log).len(), 2, "{log:?}");
}

#[tokio::test]
async fn the_hooks_setting_reaches_the_cli() {
    for (user_hooks, settings) in [
        (
            false,
            r#"{"showThinkingSummaries":true,"disableAllHooks":true}"#,
        ),
        (true, r#"{"showThinkingSummaries":true}"#),
    ] {
        let lab = Lab::new();
        let mut fixture = lab.fixture(
            "turn",
            &scenario_path("09-fresh-start"),
            &fake_harness(),
            Start::Fresh,
        );
        fixture.request.user_hooks = user_hooks;
        let direct = Direct::open(fixture.request).await;
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).expect("log");
        let [(_, args)] = started(&log)[..] else {
            panic!("{log:?}");
        };
        let mut expected: Value = serde_json::from_str(settings).unwrap();
        expected["hooks"] = json!({"SessionStart":[{"matcher":"compact","hooks":[{
            "type":"command","command":format!("cat '{}'", lab.path("state/objectives/session-turn.md").display())
        }]}]});
        assert!(
            scenario::args_contain(args, &["--settings".into(), expected.to_string()]),
            "{user_hooks}: {args:?}"
        );
    }
}

#[tokio::test]
async fn task_tracking_remains_available_with_or_without_native_subagents() {
    for off in [true, false] {
        let lab = Lab::new();
        let mut fixture = lab.fixture(
            "turn",
            &scenario_path("09-fresh-start"),
            &fake_harness(),
            Start::Fresh,
        );
        fixture.request.disable_builtin_subagents = off;
        Lab::log_env(&mut fixture.request, &["CLAUDE_CODE_ENABLE_TODO_TOOLS"]);
        let direct = Direct::open(fixture.request).await;
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).expect("log");
        let [(_, args)] = started(&log)[..] else {
            panic!("{log:?}");
        };
        let env = log
            .iter()
            .find_map(|event| match event {
                FakeLogRecord::Started { env, .. } => Some(env),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            env.get("CLAUDE_CODE_ENABLE_TODO_TOOLS").map(String::as_str),
            Some("1")
        );
        let denied =
            scenario::args_contain(args, &["--disallowedTools".into(), "Agent,Workflow".into()]);
        assert_eq!(denied, off, "{args:?}");
        assert_eq!(
            args.iter().any(|arg| arg == "--disallowedTools"),
            off,
            "{args:?}"
        );
    }
}

#[tokio::test]
async fn a_named_place_restarts_with_a_new_model_on_the_same_conversation() {
    let lab = Lab::new();
    let dir = scenario_dir().join("35-turns");
    let mut fixture = lab.fixture("turn", &dir, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("ANTHROPIC_API_KEY".into(), "sk-ant-foreign".into());
    fixture.request.account = Some(work_place(&lab));
    Lab::log_env(
        &mut fixture.request,
        &[
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            "ANTHROPIC_API_KEY",
        ],
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("first")).await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    let opus = turn_with(
        "what did I ask before?",
        TurnConfig {
            model: Some("claude-opus-5".into()),
            ..model_config()
        },
    );
    assert_eq!(direct.session.submit(opus).await, Admission::Accepted);
    direct.until(|signals| settled(signals).len() == 2).await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    let starts: Vec<(&[String], &BTreeMap<String, String>)> = log
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, env, .. } => Some((args.as_slice(), env)),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 2, "{log:?}");
    let (second, _) = starts[1];
    assert!(scenario::args_contain(
        second,
        &["--model".into(), "claude-opus-5".into()]
    ));
    assert!(scenario::args_contain(
        second,
        &["--resume".into(), SESSION_ID.into()]
    ));
    assert!(
        !second.iter().any(|arg| arg == "--session-id"),
        "{second:?}"
    );
    let folder = lab.path(".claude-work").display().to_string();
    for (_, env) in starts {
        assert_eq!(env.get("CLAUDE_CONFIG_DIR"), Some(&folder));
        assert_eq!(env.get("CLAUDE_SECURESTORAGE_CONFIG_DIR"), Some(&folder));
        assert_eq!(env.get("ANTHROPIC_API_KEY"), None);
    }
}

#[tokio::test]
async fn changed_instructions_restart_the_cli_with_the_new_prompt() {
    let lab = Lab::new();
    let dir = scenario_dir().join("35-turns");
    let mut fixture = lab.fixture("turn", &dir, &fake_harness(), Start::Fresh);
    fixture.request.instructions = Some("Operator context".into());
    let mut direct = Direct::open(fixture.request).await;
    let with = |text: &str, instructions: &str| TurnInput {
        instructions: Some(instructions.into()),
        ..prompt(text)
    };
    for (n, turn) in [
        with("one", "Operator context"),
        with("two", "Operator context"),
        with("three", "Orchestrate context"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(direct.session.submit(turn).await, Admission::Accepted);
        direct
            .until(|signals| settled(signals).len() == n + 1)
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    let starts = started(&log);
    assert_eq!(starts.len(), 2, "{log:?}");
    for ((_, args), prompt) in starts
        .iter()
        .zip(["Operator context", "Orchestrate context"])
    {
        assert!(
            scenario::args_contain(args, &["--append-system-prompt".into(), prompt.into()]),
            "{args:?}"
        );
    }
}

#[tokio::test]
async fn a_signed_out_cli_asks_for_sign_in() {
    let lab = Lab::new();
    let mut failed = opening_on(SESSION_ID);
    failed.extend([
        json!({"emit": {"type": "assistant", "error": "authentication_failed", "session_id": SESSION_ID,
            "message": {"id": "synthetic-auth", "model": "<synthetic>", "role": "assistant",
                "content": [{"type": "text", "text": "Not logged in · Please run /login"}]}}}).to_string(),
        json!({"emit": {"type": "result", "subtype": "success", "is_error": true, "session_id": SESSION_ID, "result": "Not logged in · Please run /login"}}).to_string(),
        idle_on(SESSION_ID),
    ]);
    let scenario = lab.scenario("signed-out", &failed);
    let fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("go")).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 1).await;
    direct.close().await;
    assert!(
        !signals.iter().any(|signal| matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
        )),
        "the sign-in failure shows once, as the turn's error: {signals:?}"
    );
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Failed {
            message: "Not logged in · Please run /login".into(),
            auth_required: true,
            unavailable: None,
        }]
    );

    let at_start = lab.scenario(
        "signed-out-at-start",
        &[
            r#"{"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}"#.to_owned(),
            r#"{"emit": "Not logged in · Please run /login"}"#.to_owned(),
            r#"{"exit": 1}"#.to_owned(),
        ],
    );
    let fixture = lab.fixture("start", &at_start, &fake_harness(), Start::Fresh);
    let opened = tokio::time::timeout(
        TIMEOUT,
        minicode_integrations::claude::harness().open(fixture.request),
    )
    .await
    .expect("open in time");
    assert!(
        matches!(
            &opened,
            Err(HarnessError::NotAuthenticated { hint }) if hint.contains("Not logged in")
        ),
        "{:?}",
        opened.as_ref().err()
    );
}
