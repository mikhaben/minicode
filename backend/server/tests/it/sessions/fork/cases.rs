use super::*;

#[tokio::test]
async fn fork_of_off_child_drops_parent_link_and_keeps_off_agent_mode() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), reply("Child answer."), completed()])
        .then(vec![submit(), reply("Fork answer."), completed()]);
    let engine = Engine::start(harness).await;
    let orig_id = engine
        .command(
            SessionsCreate::NAME,
            "create-off-child",
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
                "agentMode": "off",
            }),
        )
        .await
        .unwrap()
        .session_id;
    engine
        .send(&orig_id, "child-t1", "Work alone")
        .await
        .unwrap();
    engine.until(&orig_id, "child t1", idle_with(1)).await;
    let mut stored = engine.fixture.find(&orig_id).await.unwrap();
    stored.session.parent_session_id = Some("parent-1".to_owned());
    engine
        .fixture
        .save(&stored, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()).then(vec![submit(), reply("Fork answer."), completed()]),
        Clock::system(),
    )
    .await;

    let forked_id = fork(&engine, "fork-off-child", &orig_id)
        .await
        .unwrap()
        .session_id;
    let forked = engine.fixture.find(&forked_id).await.unwrap();
    assert_eq!(forked.agent_mode, Some(AgentModeSetting::Off));
    assert!(forked.session.parent_session_id.is_none());
    assert_eq!(
        minicode_sessions::agents::AgentMode::grant(forked.agent_mode),
        Some(minicode_sessions::agents::AgentMode::Own)
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_refuses_session_with_pending_native_agent_interaction() {
    let waiting = NativeAgentObservation {
        key: "thread-a".into(),
        parent_key: None,
        call_id: None,
        name: Some("Worker".into()),
        agent_type: None,
        model: None,
        effort: None,
        profile: NativeControlProfile::StopOnly,
        execution: Some(NativeExecutionObservation {
            key: "turn-1".into(),
            state: NativeExecutionState::Waiting,
        }),
        interactions: vec![NativeInteractionObservation {
            request_id: RequestId("na-req-1".into()),
            kind: NativeInteractionKind::Approval,
            title: "Run command".into(),
            command: None,
            questions: Vec::new(),
        }],
    };
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        reply("Done."),
        completed(),
        ScriptStep::Emit(HarnessSignal::NativeAgent(waiting)),
    ]))
    .await;
    let id = engine.create("create-native-wait").await;
    engine.send(&id, "t1", "Spawn worker").await.unwrap();
    engine
        .until(&id, "idle with pending native interaction", |value| {
            idle_with(1)(value)
                && value
                    .session
                    .native_agents
                    .iter()
                    .any(|agent| !agent.interactions.is_empty())
        })
        .await;

    let err = fork(&engine, "fork-native-wait", &id).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Busy, Some("session_needs_input"))
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_refuses_edit_last_turn_until_fork_completes_its_own_turn() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), reply("Original answer."), completed()])
        .then(vec![
            submit(),
            reply("Fork answer."),
            completed(),
            ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
            submit(),
            reply("Edited fork answer."),
            completed(),
        ]);
    let engine = Engine::start(harness).await;
    let orig = engine.create("create-edit").await;
    engine.send(&orig, "t1", "Original prompt").await.unwrap();
    engine.until(&orig, "orig t1", idle_with(1)).await;

    let forked = fork(&engine, "fork-edit", &orig).await.unwrap().session_id;
    let err = engine
        .command(
            SessionsEditLastTurn::NAME,
            "edit-before-turn",
            json!({ "sessionId": forked, "text": "Rewrite original" }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Unsupported, Some("nothing_to_edit"))
    );
    assert_eq!(opens(&engine.harness.calls()).len(), 1);

    engine
        .send(&forked, "fork-t1", "Fork own prompt")
        .await
        .unwrap();
    engine.until(&forked, "fork t1", idle_with(2)).await;

    engine
        .command(
            SessionsEditLastTurn::NAME,
            "edit-after-turn",
            json!({ "sessionId": forked, "text": "Edited fork prompt" }),
        )
        .await
        .unwrap();
    let edited = engine
        .until(&forked, "edited settled", |value| {
            value.status == SessionStatus::Idle
                && !value.session.busy
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Assistant(a) if a.text.contains("Edited fork answer."))
                })
        })
        .await;
    assert!(edited.session.handoff.is_none());
    engine.stop().await;
}

#[tokio::test]
async fn antigravity_fork_discards_native_open_and_hands_over_when_original_moves_during_launch() {
    let agy_desc = antigravity::harness().descriptor().clone();
    let agy = ScriptedHarness::new(Vec::new())
        .with_descriptor(agy_desc)
        .then(vec![
            submit(),
            reply("Reply one."),
            completed(),
            submit(),
            reply("Reply two on original."),
            completed(),
        ])
        .then(vec![submit(), reply("Should be discarded."), completed()])
        .then(vec![
            submit(),
            reply("Reopened handoff reply."),
            completed(),
        ]);
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        Wiring {
            also: vec![agy.clone()],
            ..Wiring::default()
        },
    )
    .await;
    let orig = engine
        .command(
            SessionsCreate::NAME,
            "create-agy-race",
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "antigravity",
                "model": "antigravity:gemini-3.5-pro",
                "runtimeMode": "supervised",
            }),
        )
        .await
        .unwrap()
        .session_id;
    engine.send(&orig, "o1", "Turn one").await.unwrap();
    let orig_t1 = engine.until(&orig, "orig t1", idle_with(1)).await;
    let orig_conv = orig_t1.session.provider_session_id.clone().unwrap();

    let forked = fork(&engine, "fork-race", &orig).await.unwrap().session_id;
    let launch_gate = agy.gate_opens();
    engine
        .send(&forked, "f1", "Continue after race")
        .await
        .unwrap();
    while opens(&agy.calls()).len() < 2 {
        tokio::task::yield_now().await;
    }

    engine
        .send(&orig, "o2", "Turn two on original")
        .await
        .unwrap();
    engine.until(&orig, "orig t2", idle_with(2)).await;

    launch_gate.release();
    let done = engine.until(&forked, "fork settled", idle_with(2)).await;

    let calls = agy.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 3);
    assert_eq!(opened[1].fork_from, Some(ResumeRef(orig_conv.clone())));
    assert_eq!(opened[2].fork_from, None);
    assert_eq!(opened[2].resume, None);
    let submitted = submits(&calls);
    assert_eq!(submitted.len(), 3);
    let fork_prompt = &submitted[2].text;
    assert!(
        fork_prompt.contains("<minicode kind=\"handoff\""),
        "{fork_prompt}"
    );
    assert!(fork_prompt.contains("Turn one"), "{fork_prompt}");
    assert!(fork_prompt.contains("Reply one."), "{fork_prompt}");
    assert!(
        !fork_prompt.contains("Turn two on original"),
        "{fork_prompt}"
    );
    assert_eq!(
        done.session.provider_session_id.as_deref(),
        Some("scripted-2")
    );
    assert_ne!(
        done.session.provider_session_id.as_deref(),
        Some(orig_conv.as_str())
    );
    engine.stop().await;
}
