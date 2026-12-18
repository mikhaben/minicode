use super::*;

#[tokio::test]
async fn context_reply_cannot_complete_initialization() {
    const HELD: &str = "claude.context_only";
    let lab = Lab::new();
    let path = lab.scenario(
        "context-only",
        &[
            opening_on(SESSION_ID).remove(0),
            json!({"expect_stdin": {"type": "control_request", "request_id": "mc_context_1"}})
                .to_string(),
            json!({"emit": {"type": "control_response", "response": {
                "request_id": "mc_context_1", "subtype": "success", "response": {}
            }}})
            .to_string(),
            json!({"pause": HELD}).to_string(),
        ],
    );
    let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let opening = tokio::spawn(async move {
        minicode_integrations::claude::harness()
            .open(fixture.request)
            .await
    });
    let reached = lab.path(&format!("pause/{HELD}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    let result = tokio::time::timeout(TIMEOUT, opening)
        .await
        .unwrap()
        .unwrap();
    assert_blocked_open(result, &lab, |error| {
        matches!(error, HarnessError::StartTimedOut { .. })
    })
    .await;
}

#[tokio::test]
async fn initialize_refusals_keep_their_reason_and_block_dispatch() {
    for (reason, auth) in [
        ("Please sign in to Claude Code", true),
        ("Permission denied: /synthetic/workspace", false),
    ] {
        let lab = Lab::new();
        let path = lab.scenario(
            "refused-initialize",
            &[
                opening_on(SESSION_ID).remove(0),
                json!({"emit": {"type": "control_response", "response": {
                    "request_id": "mc_1", "subtype": "error", "error": reason
                }}})
                .to_string(),
                json!({"expect_stdin": {"type": "control_request", "request_id": "mc_context_1"}})
                    .to_string(),
                json!({"expect_stdin": {"type": "user"}}).to_string(),
                json!({"read_stdin_lines": 1}).to_string(),
            ],
        );
        let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
        let result = tokio::time::timeout(
            TIMEOUT,
            minicode_integrations::claude::harness().open(fixture.request),
        )
        .await
        .unwrap();
        assert_blocked_open(result, &lab, |error| match error {
            HarnessError::NotAuthenticated { hint } => auth && hint.contains(reason),
            HarnessError::Spawn { message } => !auth && message.contains(reason),
            _ => false,
        })
        .await;
    }
}

async fn assert_blocked_open(
    result: Result<OpenedSession, HarnessError>,
    lab: &Lab,
    matches_cause: impl FnOnce(&HarnessError) -> bool,
) {
    match result {
        Ok(opened) => {
            let admission = opened.session.submit(prompt("must not dispatch")).await;
            opened.session.close().await;
            panic!("startup admitted the session and submit answered {admission:?}");
        }
        Err(error) => assert!(matches_cause(&error), "{error:?}"),
    }
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert!(!stdin(&log).iter().any(|line| line["type"] == "user"));
}

#[tokio::test]
async fn a_root_system_initialize_can_open_without_a_control_reply() {
    let lab = Lab::new();
    let path = lab.scenario(
        "system-initialize",
        &[
            opening_on(SESSION_ID).remove(0),
            json!({"emit": {"type": "system", "subtype": "initialized", "session_id": SESSION_ID}})
                .to_string(),
            json!({"read_stdin_lines": 2}).to_string(),
        ],
    );
    let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    Direct::open(fixture.request).await.close().await;
}

#[tokio::test]
async fn claude_initialization_survives_slow_reply_and_reports_expiry_by_cause() {
    const HELD: &str = "claude.initialize";
    const WARNING: &str = "Connector warning: please sign in to the optional connector";
    for (elapsed, release) in [(30, true), (60, false)] {
        let lab = Lab::new();
        let opening = opening_on(SESSION_ID);
        let path = lab.scenario(
            "initialization",
            &[
                opening[0].clone(),
                json!({"emit_text": WARNING}).to_string(),
                json!({"pause": HELD}).to_string(),
                opening[1].clone(),
                json!({"expect_stdin": {"type": "user"}}).to_string(),
            ],
        );
        let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
        fixture
            .request
            .env
            .0
            .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
        let opened = tokio::spawn(async move {
            minicode_integrations::claude::harness()
                .open(fixture.request)
                .await
        });
        let reached = lab.path(&format!("pause/{HELD}.reached"));
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(elapsed)).await;
        tokio::time::resume();
        if release {
            std::fs::write(lab.path(&format!("pause/{HELD}.release")), b"").unwrap();
        }
        let result = tokio::time::timeout(TIMEOUT, opened)
            .await
            .unwrap()
            .unwrap();
        if release {
            let session = result.expect("Claude can answer after 30 seconds").session;
            tokio::time::timeout(TIMEOUT, session.close())
                .await
                .unwrap();
        } else {
            let Err(HarnessError::StartTimedOut { message }) = result else {
                panic!("an optional connector warning must leave the cause as startup timeout");
            };
            assert!(message.starts_with("Claude Code did not answer initialize within 60 s"));
            assert!(message.contains(&format!("Recent Claude Code output:\n{WARNING}")));
        }
    }
}

#[tokio::test]
async fn claude_startup_exit_preserves_confirmed_sign_in_and_permission_errors() {
    for (diagnostic, needs_login) in [
        ("Please sign in to Claude Code", true),
        ("Permission denied: /synthetic/workspace", false),
    ] {
        let lab = Lab::new();
        let script = lab.scenario(
            "startup-exit",
            &[
                opening_on(SESSION_ID).remove(0),
                json!({"emit_text": diagnostic}).to_string(),
                json!({"exit": 1}).to_string(),
            ],
        );
        let fixture = lab.fixture("turn", &script, &fake_harness(), Start::Fresh);
        let error = tokio::time::timeout(
            TIMEOUT,
            minicode_integrations::claude::harness().open(fixture.request),
        )
        .await
        .unwrap()
        .err()
        .expect("the process exited before it answered");
        match error {
            HarnessError::NotAuthenticated { hint } if needs_login => {
                assert!(hint.contains(diagnostic));
            }
            HarnessError::Spawn { message } if !needs_login => {
                assert!(message.contains(diagnostic));
            }
            other => panic!("{other:?}"),
        }
    }
}

fn live_turn(text: &str) -> Vec<String> {
    let mut turn = turn_on(SESSION_ID, Vec::new());
    turn.drain(..2);
    turn[0] = json!({"expect_stdin":{"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}}}).to_string();
    turn
}

#[tokio::test]
async fn live_settings_reuse_the_process_and_normalize_noops() {
    let lab = Lab::new();
    let mut first = opening_on(SESSION_ID);
    first.truncate(2);
    first.extend(live_turn("before"));
    let changes = [
        json!({"subtype":"set_permission_mode","mode":"acceptEdits"}),
        json!({"subtype":"set_permission_mode","mode":"auto"}),
        json!({"subtype":"set_permission_mode","mode":"default"}),
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high","ultracode":false,"fastMode":true}}),
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"xhigh","ultracode":true,"fastMode":false}}),
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":null,"ultracode":false,"fastMode":false}}),
    ];
    let texts = [
        "edits",
        "auto",
        "supervised",
        "high fast",
        "ultracode",
        "Ultrathink:\nultrathink",
    ];
    for (index, (request, text)) in changes.iter().zip(texts).enumerate() {
        first.extend(live_control(
            &format!("mc_{}", index + 2),
            request.clone(),
            true,
        ));
        first.extend(live_turn(text));
    }
    first.extend(live_turn("default"));
    first.extend(live_turn("noop"));
    let path = lab.scenario("live-settings", &first);
    let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    let set = |effort: &str, fast: bool| TurnConfig {
        model_settings: [
            ("effort".into(), effort.into()),
            ("fast".into(), fast.to_string()),
        ]
        .into(),
        ..model_config()
    };
    let configs = [
        model_config(),
        TurnConfig {
            runtime_mode: RuntimeMode::AutoAcceptEdits,
            ..model_config()
        },
        TurnConfig {
            runtime_mode: RuntimeMode::Auto,
            ..model_config()
        },
        model_config(),
        set("high", true),
        set("ultracode", false),
        set("ultrathink", false),
        model_config(),
        TurnConfig {
            model_settings: [
                ("thinking".into(), "false".into()),
                ("fast".into(), "false".into()),
                ("context".into(), "200k".into()),
            ]
            .into(),
            ..model_config()
        },
    ];
    for (index, (config, text)) in configs
        .into_iter()
        .zip([
            "before",
            "edits",
            "auto",
            "supervised",
            "high fast",
            "ultracode",
            "ultrathink",
            "default",
            "noop",
        ])
        .enumerate()
    {
        assert_eq!(
            direct.session.submit(turn_with(text, config)).await,
            Admission::Accepted
        );
        direct
            .until(|signals| settled(signals).len() == index + 1)
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    let actual: Vec<_> = live_lines(&lab)
        .into_iter()
        .filter(|line| {
            line["type"] == "control_request" && line["request"]["subtype"] != "initialize"
        })
        .map(|line| line["request"].clone())
        .collect();
    assert_eq!(actual, changes);
}

#[tokio::test]
async fn live_spawn_only_changes_still_resume_in_new_processes() {
    let lab = Lab::new();
    let configs = [
        model_config(),
        full_access(),
        model_config(),
        TurnConfig {
            model_settings: [("effort".into(), "max".into())].into(),
            ..model_config()
        },
        TurnConfig {
            model_settings: [("context".into(), "1m".into())].into(),
            ..model_config()
        },
        TurnConfig {
            model_settings: [("thinking".into(), "true".into())].into(),
            ..model_config()
        },
        model_config(),
    ];
    let scripts: Vec<_> = configs
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let mut lines = opening_on(SESSION_ID);
            lines.truncate(2);
            lines.extend(live_turn(&format!("turn {index}")));
            lines
        })
        .collect();
    let path = lab.scenarios("live-spawn-fields", &scripts);
    let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    for (index, config) in configs.into_iter().enumerate() {
        assert_eq!(
            direct
                .session
                .submit(turn_with(&format!("turn {index}"), config))
                .await,
            Admission::Accepted
        );
        direct
            .until(|signals| settled(signals).len() == index + 1)
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    let starts = started(&log);
    assert_eq!(starts.len(), 7);
    assert!(
        starts[1]
            .1
            .iter()
            .any(|arg| arg == "--allow-dangerously-skip-permissions")
    );
    assert!(
        !starts[2]
            .1
            .iter()
            .any(|arg| arg == "--allow-dangerously-skip-permissions")
    );
    for (_, args) in &starts[1..] {
        assert!(scenario::args_contain(
            args,
            &["--resume".into(), SESSION_ID.into()]
        ));
    }
    let requests: Vec<_> = live_lines(&lab)
        .into_iter()
        .filter(|line| line["type"] == "control_request")
        .map(|line| line["request"].clone())
        .collect();
    assert_eq!(requests, vec![json!({"subtype":"initialize"}); 7]);
}

#[tokio::test]
async fn a_relaunch_inside_submit_never_starts_fresh() {
    let lab = Lab::new();
    let mut first = opening_on(SESSION_ID);
    first.truncate(2);
    first.extend(live_turn("turn 0"));
    let relaunched = vec![
        format!(r#"{{"expect_args_contain": ["--resume", "{SESSION_ID}"]}}"#),
        r#"{"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}"#
            .to_owned(),
        format!(r#"{{"emit": "No conversation found with session ID: {SESSION_ID}"}}"#),
        r#"{"exit": 1}"#.to_owned(),
    ];
    let path = lab.scenarios("relaunch-lost", &[first, relaunched]);
    let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(turn_with("turn 0", model_config()))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    let admission = direct
        .session
        .submit(turn_with("turn 1", full_access()))
        .await;
    assert!(
        matches!(
            &admission,
            Admission::Rejected { cause: Some(HarnessError::ConversationLost { message }), .. }
                if *message == format!("Claude Code has no conversation {SESSION_ID} to resume")
        ),
        "{admission:?}"
    );
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 2, "{log:?}");
    let users = live_lines(&lab)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .count();
    assert_eq!(users, 1);
    let signals = direct.seen.borrow().signals.clone();
    assert!(
        !signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
        "{signals:?}"
    );
    direct.close().await;
}

#[tokio::test]
async fn live_control_error_and_timeout_respawn_and_run_the_same_owner_turn() {
    for failure in ["refused", "timeout", "exit"] {
        let timeout = failure == "timeout";
        let lab = Lab::new();
        let mut first = opening_on(SESSION_ID);
        first.truncate(2);
        first.extend(live_turn("before"));
        first.push(json!({"expect_stdin":{"type":"control_request","request_id":"mc_2","request":{"subtype":"set_permission_mode","mode":"acceptEdits"}}}).to_string());
        if timeout {
            first.push(json!({"pause":"claude.live.pending"}).to_string());
        } else if failure == "exit" {
            first.push(json!({"exit":3}).to_string());
        } else {
            first.push(json!({"emit":{"type":"control_response","response":{"subtype":"success","request_id":"unrelated","response":{}}}}).to_string());
            first.push(json!({"emit":{"type":"control_response","response":{"subtype":"error","request_id":"mc_2","error":"Unsupported live mode"}}}).to_string());
        }
        let mut second = opening_on(SESSION_ID);
        second.truncate(2);
        second.extend(live_turn("changed"));
        let path = lab.scenarios("live-fallback", &[first, second]);
        let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
        if timeout {
            fixture
                .request
                .env
                .0
                .insert("MINICODE_TEST_PAUSE".into(), "claude.live.pending".into());
        }
        let mut direct = Direct::open(fixture.request).await;
        assert_eq!(
            direct.session.submit(prompt("before")).await,
            Admission::Accepted
        );
        direct.until(|signals| settled(signals).len() == 1).await;
        let session = Arc::clone(&direct.session);
        let changed = tokio::spawn(async move {
            session
                .submit(turn_with(
                    "changed",
                    TurnConfig {
                        runtime_mode: RuntimeMode::AutoAcceptEdits,
                        ..model_config()
                    },
                ))
                .await
        });
        if timeout {
            let reached = lab.path("pause/claude.live.pending.reached");
            tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
                .await
                .unwrap();
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(8)).await;
            tokio::time::resume();
        }
        assert_eq!(changed.await.unwrap(), Admission::Accepted);
        let signals = direct.until(|signals| settled(signals).len() == 2).await;
        assert!(
            !signals
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
            "{failure}: {signals:?}"
        );
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).unwrap();
        let starts = started(&log);
        assert_eq!(starts.len(), 2);
        assert!(scenario::args_contain(
            starts[1].1,
            &[
                "--permission-mode".into(),
                "acceptEdits".into(),
                "--resume".into(),
                SESSION_ID.into()
            ]
        ));
        let prompts: Vec<_> = live_lines(&lab)
            .into_iter()
            .filter(|line| line["type"] == "user")
            .map(|line| line["message"]["content"].clone())
            .collect();
        assert_eq!(
            prompts,
            vec![
                json!([{"type":"text","text":"before"}]),
                json!([{"type":"text","text":"changed"}])
            ]
        );
    }
}

#[tokio::test]
async fn a_live_change_that_fails_during_a_wake_still_ends_the_session() {
    for failure in ["exit", "refused"] {
        let lab = Lab::new();
        let mut lines = opening_on(SESSION_ID);
        lines.truncate(2);
        lines.extend(live_turn("before"));
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.push(json!({"expect_stdin":{"type":"control_request","request_id":"mc_2","request":{"subtype":"set_permission_mode","mode":"acceptEdits"}}}).to_string());
        if failure == "refused" {
            lines.push(json!({"emit":{"type":"control_response","response":{"subtype":"error","request_id":"mc_2","error":"Unsupported live mode"}}}).to_string());
        }
        lines.push(json!({"exit":3}).to_string());
        let path = lab.scenario("live-fails-during-wake", &lines);
        let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
        let mut direct = Direct::open(fixture.request).await;
        assert_eq!(
            direct.session.submit(prompt("before")).await,
            Admission::Accepted
        );
        direct.until(|signals| !wakes(signals).is_empty()).await;
        let changed = direct
            .session
            .submit(turn_with(
                "changed",
                TurnConfig {
                    runtime_mode: RuntimeMode::AutoAcceptEdits,
                    ..model_config()
                },
            ))
            .await;
        assert!(
            matches!(changed, Admission::Rejected { .. }),
            "{failure}: {changed:?}"
        );
        let signals = direct
            .until(|signals| {
                signals
                    .iter()
                    .any(|signal| matches!(signal, HarnessSignal::Exited { .. }))
            })
            .await;
        let outcomes = settled(&signals);
        assert_eq!(outcomes.len(), 2, "{failure}: {signals:#?}");
        assert!(
            matches!(outcomes[1], TurnOutcome::Failed { .. }),
            "{failure}: {signals:#?}"
        );
        assert!(
            matches!(signals.last(), Some(HarnessSignal::Exited { .. })),
            "{failure}: {signals:#?}"
        );
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).unwrap();
        assert_eq!(started(&log).len(), 1, "{failure}");
    }
}
