use super::*;

async fn real_pi_compaction_list_visibility(automatic: bool) {
    use minicode_sessions::metadata::SessionPatch;
    const READY: &str = "idle-pi.ready";
    const RECEIVED: &str = "idle-pi.compact-received";
    let fixture = Fixture::new().await;
    let clock = ManualClock::new(START);
    let scenario = fixture.sandbox.root().join("idle-pi.jsonl");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios/pi");
    let mut lines = std::fs::read_to_string(source.join("turn.jsonl")).unwrap();
    if automatic {
        lines.push_str("\n{\"expect_stdin\":{\"type\":\"get_state\"}}\n");
        lines.push_str(&json!({"pause":READY}).to_string());
        lines.push('\n');
        lines.push_str("{\"respond\":{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_state\",\"success\":true,\"data\":{\"isStreaming\":false,\"isCompacting\":false,\"pendingMessageCount\":0}}}\n");
    } else {
        lines.push('\n');
    }
    lines.push_str("{\"expect_stdin\":{\"type\":\"compact\"}}\n");
    lines.push_str(&json!({"pause":RECEIVED}).to_string());
    lines.push('\n');
    lines.push_str(
        &std::fs::read_to_string(source.join("compact.jsonl"))
            .unwrap()
            .lines()
            .skip(3)
            .collect::<Vec<_>>()
            .join("\n"),
    );
    std::fs::write(&scenario, lines).unwrap();
    let log = fixture.sandbox.root().join("idle-pi.log");
    let mut request = native_request(&fixture, &scenario, &log);
    request.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        format!("{READY},{RECEIVED}").into(),
    );
    let launcher = Arc::new(NativeLauncher {
        epoch: uuid::Uuid::now_v7().to_string(),
        request,
        native: Arc::from(minicode_integrations::pi::harness()),
    });
    let started = start_with(&fixture, launcher, clock.clock(), Wiring::default()).await;
    let core = started.module.core();
    let created = core.command(SessionsCreate::NAME, json!({"projectId":fixture.project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"supervised"}), super::super::ctx("create")).await.unwrap();
    let id = created.session_id;
    core.command(
        minicode_protocol::sessions::SessionsSend::NAME,
        json!({"sessionId":id,"text":"First"}),
        super::super::ctx("first"),
    )
    .await
    .unwrap();
    let mut events = started.module.api().events();
    saved_at(&mut events, &id, 1, async || {
        fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle && value.run_id.is_some())
    })
    .await;
    assert!(
        core.command(
            SessionsUsageLimitUpdate::NAME,
            json!({"sessionId":"absent","resumeAtReset":true}),
            super::super::ctx("barrier")
        )
        .await
        .is_err()
    );
    let key = SessionId(id.clone());
    let before = started
        .module
        .api()
        .update_session(
            AppId::MINICODE,
            &key,
            SessionPatch {
                seen_at: Some(START),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    clock.set_ms(START + FIFTY_MINUTES);
    if automatic {
        tokio::time::pause();
        tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
        tokio::time::resume();
    } else {
        core.command(
            minicode_protocol::sessions::SessionsCompact::NAME,
            json!({"sessionId":id}),
            super::super::ctx("manual-compact"),
        )
        .await
        .unwrap();
    }
    let received = async |point: &str| {
        let path = fixture
            .sandbox
            .root()
            .join(format!("pause/{point}.reached"));
        let reached =
            tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&path)).await;
        assert!(
            reached.is_ok(),
            "{point}: {reached:?}; session: {:#?}; native log: {}",
            fixture.find(&id).await,
            std::fs::read_to_string(&log).unwrap_or_default()
        );
    };
    let release = |point: &str| {
        std::fs::write(
            fixture
                .sandbox
                .root()
                .join(format!("pause/{point}.release")),
            b"",
        )
        .unwrap()
    };
    if automatic {
        received(READY).await;
        release(READY);
    }
    received(RECEIVED).await;
    let during = started
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    if automatic {
        unchanged_list_state(&before, &during);
    } else {
        assert_eq!(during.status, SessionStatus::Running);
    }
    release(RECEIVED);
    saved_at(&mut events, &id, 1, async || fixture.find(&id).await.is_some_and(|value| value.status == SessionStatus::Idle && value.session.blocks.iter().any(|block| matches!(&**block, minicode_protocol::sessions::Block::User(user) if user.text == "/compact" && user.turn.as_ref().is_some_and(|turn| turn.state == minicode_protocol::sessions::TurnState::Settled))))).await;
    let after = started
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    if automatic {
        unchanged_list_state(&before, &after);
    } else {
        assert!(unseen(&after));
        assert_ne!(after.latest_turn, before.latest_turn);
    }
    started.workers.stop().await;
    let lines = minicode_testkit::scenario::read_log(&log).unwrap();
    let inputs: Vec<serde_json::Value> = lines
        .iter()
        .filter_map(|record| match record {
            minicode_testkit::scenario::FakeLogRecord::Stdin { stdin, .. } => {
                serde_json::from_str(stdin).ok()
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        inputs
            .iter()
            .filter(|line| line["type"] == "prompt")
            .count(),
        1
    );
    assert_eq!(
        inputs
            .iter()
            .filter(|line| line["type"] == "compact")
            .count(),
        1
    );
}

#[tokio::test]
async fn the_core_drives_real_pi_idle_control_without_another_prompt() {
    real_pi_compaction_list_visibility(true).await;
}

#[tokio::test]
async fn the_same_pi_native_compaction_events_keep_manual_work_visible() {
    real_pi_compaction_list_visibility(false).await;
}
