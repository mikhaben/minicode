use super::*;

#[tokio::test]
async fn fifty_minutes_reopens_exactly_once_and_toggles_do_not_rearm() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let (engine, id, mut observed) = started(harness, &clock).await;
    tokio::time::pause();
    clock.set_ms(START + 15 * 60 * 1000);
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "normal process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES - 1).await;
    assert_eq!(compact_count(&engine.harness), 0);
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    let calls = engine.harness.calls();
    let requests = opens(&calls);
    assert_eq!(requests.len(), 2);
    assert!(requests[1].resume_required);
    assert!(!requests[1].resume_empty);
    assert_eq!(
        requests[1].resume.as_ref().map(|resume| resume.0.as_str()),
        Some("scripted-0")
    );
    assert_eq!(super::super::submits(&calls).len(), 1);
    let value = engine.fixture.find(&id).await.unwrap();
    let compactions: Vec<_> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if user.text == "/compact" => Some(user.compaction.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        compactions,
        [Some(Compaction {
            origin: CompactionOrigin::Automatic
        })]
    );
    for on in [false, true] {
        engine
            .fixture
            .settings()
            .set(SettingChange::SessionsIdleCompaction(on))
            .await
            .unwrap();
    }
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 1);
    let rows = engine
        .fixture
        .rows(&format!(
            "SELECT json_extract(body, '$.idleCompaction.attempted') FROM sessions WHERE id='{id}'"
        ))
        .await;
    assert_eq!(rows, vec![vec![Some("1".into())]]);
    engine.stop().await;
}

#[tokio::test]
async fn a_parked_session_holding_the_agent_grant_is_compacted() {
    use minicode_sessions::agents::{AgentCli, AgentEndpoint};
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let fixture = Fixture::with_agents().await;
    let wiring = Wiring {
        agents: Some(Arc::new(minicode_agents::ledger::Ledger::new())),
        agent_endpoint: Some(AgentEndpoint {
            socket: fixture.sandbox.root().join("agent.sock"),
            cli: AgentCli::link(
                fixture.sandbox.root().join("agent-bin"),
                crate::support::HOST.into(),
            ),
        }),
        ..Wiring::default()
    };
    let (engine, mut observed) = observed_wired(fixture, harness, &clock, wiring).await;
    let id = first_settled(&engine).await;
    assert!(opens(&engine.harness.calls())[0].grant.is_some());
    tokio::time::pause();
    clock.set_ms(START + HARNESS_IDLE_PARK.as_millis() as i64);
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "normal process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    engine.stop().await;
}

#[tokio::test]
async fn disabled_waits_and_a_refusal_stays_consumed_across_boot() {
    let clock = ManualClock::new(START);
    let refused = ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::rejected(
        "not safe now",
    ))));
    let (engine, id, mut observed) = started(
        ScriptedHarness::new(vec![refused.clone()]).then(vec![
            ScriptStep::Submit(Admission::Accepted),
            completed(),
            quiescent(),
            refused,
        ]),
        &clock,
    )
    .await;
    engine
        .fixture
        .settings()
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "disabled process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    engine
        .fixture
        .settings()
        .set(SettingChange::SessionsIdleCompaction(true))
        .await
        .unwrap();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    let fixture = engine.stop().await;
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let (engine, mut observed) = observed_engine(fixture, harness, &clock).await;
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    assert!(
        engine.harness.calls().is_empty(),
        "boot continued optional maintenance"
    );
    let mut events = engine.events();
    engine
        .send(&id, "new-activity", "New substantive work")
        .await
        .unwrap();
    saved_at(&mut events, &id, 1, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    barrier(&engine).await;
    clock.set_ms(START + 2 * FIFTY_MINUTES + 15 * 60 * 1000);
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "normal process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    barrier(&engine).await;
    fire(&engine, &clock, START + 3 * FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    engine.stop().await;
}

#[tokio::test]
async fn interrupted_maintenance_is_not_auto_continued_or_repeated() {
    let clock = ManualClock::new(START);
    let gate = minicode_testkit::Gate::default();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        ScriptStep::Emit(HarnessSignal::Event(
            minicode_harness::api::HarnessEvent::Status {
                text: "Compacting".into(),
            },
        )),
        ScriptStep::Wait(gate),
    ])
    .then(first_turn());
    let (engine, id, mut observed) = started(harness, &clock).await;
    tokio::time::pause();
    clock.set_ms(START + 15 * 60 * 1000);
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    signaled_calls(&engine, &mut observed, "native compact accepted", |calls| {
        calls.iter().any(|call| {
            matches!(
                call,
                Call::Control {
                    op: SessionControl::IdleCompact { .. },
                    ..
                }
            )
        })
    })
    .await;
    barrier(&engine).await;
    let mut crashed = engine.fixture.find(&id).await.unwrap();
    assert_eq!(crashed.status, SessionStatus::Running);
    let fixture = engine.stop().await;
    let stopped = fixture.find(&id).await.unwrap();
    crashed.revision = stopped.revision + 1;
    let changed = minicode_transcript::apply::ChangedBlocks {
        ids: crashed
            .session
            .blocks
            .iter()
            .map(|block| block.id().to_owned())
            .collect(),
        fields: true,
    };
    fixture
        .save(
            &crashed,
            Some(&stopped),
            changed,
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    assert!(
        engine.harness.calls().is_empty(),
        "optional maintenance was recovered as model work"
    );
    assert_eq!(
        engine.fixture.find(&id).await.unwrap().status,
        SessionStatus::Interrupted
    );
    engine.stop().await;
}

#[tokio::test]
async fn draft_queue_and_native_execution_win_over_maintenance() {
    for blocker in ["draft", "queue", "tool", "child", "unknown"] {
        let clock = ManualClock::new(START);
        let mut script = first_turn();
        if matches!(blocker, "child" | "unknown") {
            script.push(ScriptStep::Emit(HarnessSignal::ExecutionState {
                running: if blocker == "child" {
                    vec!["native-child".into()]
                } else {
                    Vec::new()
                },
                agents: Vec::new(),
                known: blocker != "unknown",
            }));
        }
        if blocker == "tool" {
            script.push(ScriptStep::Emit(HarnessSignal::Event(
                minicode_harness::api::HarnessEvent::ToolStarted {
                    call_id: "still-executing".into(),
                    title: "Foreground tool".into(),
                    kind: None,
                    status: Some("in_progress".into()),
                    background: false,
                    preview: None,
                    paths: Vec::new(),
                    agent_model: None,
                },
            )));
        }
        if blocker == "queue" {
            script.extend([
                ScriptStep::Submit(Admission::Accepted),
                ScriptStep::Interrupt,
                completed(),
                quiescent(),
            ]);
        }
        let (engine, id, _) = started(ScriptedHarness::new(script), &clock).await;
        if blocker == "draft" {
            run::<SessionsDraft>(&engine, "draft", &id, json!({"text":"Keep this draft"}))
                .await
                .unwrap();
        } else if blocker == "queue" {
            engine
                .send(&id, "working", "Work before the queue")
                .await
                .unwrap();
            let value = engine.fixture.find(&id).await.unwrap();
            run::<minicode_protocol::sessions::SessionsQueue>(
                &engine,
                "queued",
                &id,
                json!({"text":"Real work", "followUp":"queue"}),
            )
            .await
            .unwrap();
            run::<minicode_protocol::sessions::SessionsCancel>(
                &engine,
                "stop",
                &id,
                json!({"runId":value.run_id}),
            )
            .await
            .unwrap();
            engine
                .until(&id, "paused queue", |value| {
                    value.status == SessionStatus::Idle && !value.session.queued_messages.is_empty()
                })
                .await;
        }
        tokio::time::pause();
        clock.set_ms(START + 15 * 60 * 1000);
        tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
        barrier(&engine).await;
        fire(&engine, &clock, START + FIFTY_MINUTES).await;
        assert_eq!(compact_count(&engine.harness), 0, "{blocker}");
        engine.stop().await;
        tokio::time::resume();
    }
}

#[tokio::test]
async fn native_and_unknown_ownership_never_schedule_host_work() {
    for owner in [
        minicode_harness::api::IdleCompactionOwner::Native,
        minicode_harness::api::IdleCompactionOwner::Unknown,
    ] {
        let clock = ManualClock::new(START);
        let (engine, _, _) = started(
            ScriptedHarness::new(first_turn()).with_idle_compaction_owner(owner),
            &clock,
        )
        .await;
        tokio::time::pause();
        fire(&engine, &clock, START + FIFTY_MINUTES).await;
        assert_eq!(compact_count(&engine.harness), 0, "{owner:?}");
        engine.stop().await;
        tokio::time::resume();
    }
}
