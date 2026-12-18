use super::*;

fn running_in_background(tasks: &[&str]) -> ScriptStep {
    emit(HarnessEvent::BackgroundUpdated {
        tasks: tasks.iter().map(|task| (*task).to_owned()).collect(),
        agents: 0,
    })
}

async fn left_running(later: Vec<ScriptStep>) -> (Engine, String, tokio::time::Instant) {
    let mut script = vec![submit(), running_in_background(&["npm test"]), completed()];
    script.extend(later);
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(script)).await;
    let id = engine.create("create").await;
    let mut events = engine.events();
    engine.send(&id, "send", "Run the tests").await.unwrap();
    saved_at(&mut events, &id, 0, async || {
        engine.fixture.find(&id).await.is_some_and(|value| {
            value.status == SessionStatus::Idle && value.session.background_tasks == ["npm test"]
        })
    })
    .await;
    (engine, id, tokio::time::Instant::now())
}

async fn advance_to(start: tokio::time::Instant, at: Duration) {
    tokio::time::advance(start + at - tokio::time::Instant::now()).await;
    tokio::time::sleep(Duration::from_micros(1)).await;
}

async fn until_parked(
    engine: &Engine,
    id: &str,
    events: &mut tokio::sync::broadcast::Receiver<SessionEvent>,
) {
    saved_at(events, id, 0, async || {
        engine.fixture.find(id).await.is_some_and(|value| {
            notices(&value)
                .iter()
                .any(|(text, _)| text.contains("background_park_cap="))
        })
    })
    .await;
    let mut waited = 0;
    while !parked(&engine.harness.calls()) {
        waited += 1;
        assert!(waited < 1_000, "not parked");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_session_row_counts_its_background_agents() {
    let script = vec![
        submit(),
        emit(HarnessEvent::BackgroundUpdated {
            tasks: vec!["Review the change".into(), "npm test".into()],
            agents: 1,
        }),
        completed(),
    ];
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(script)).await;
    let id = engine.create("create").await;
    let mut events = engine.events();
    engine.send(&id, "send", "Review and test").await.unwrap();
    saved_at(&mut events, &id, 0, async || {
        engine.fixture.find(&id).await.is_some_and(|value| {
            value.status == SessionStatus::Idle && value.session.background_agents == 1
        })
    })
    .await;
    let summary = engine
        .module
        .api()
        .summary_any_app(&minicode_kernel::SessionId(id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (summary.background_tasks, summary.background_agents),
        (Some(2), Some(1))
    );
    engine.stop().await;
}

const HOUR: Duration = Duration::from_secs(60 * 60);
const MINUTE: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn background_work_holds_the_idle_park_until_its_silence_cap() {
    let captured = crate::support::logs::Captured::install();
    let (engine, id, start) = left_running(Vec::new()).await;
    let summary = engine
        .module
        .api()
        .summary_any_app(&minicode_kernel::SessionId(id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.background_tasks, Some(1));
    for at in [HARNESS_IDLE_PARK, HOUR, 3 * HOUR + 59 * MINUTE] {
        advance_to(start, at).await;
        assert_eq!(stopped(&engine.harness.calls()), 0, "parked at {at:?}");
    }
    let mut events = engine.events();
    advance_to(start, BACKGROUND_PARK_CAP).await;
    until_parked(&engine, &id, &mut events).await;
    let parked_log = captured
        .wait_for("sessions.park", |record| {
            record["reason"] == "background_silent"
        })
        .await;
    assert_eq!(parked_log["tasks"], 1);
    let value = engine.fixture.find(&id).await.unwrap();
    let (text, kind) = notices(&value).pop().unwrap();
    assert_eq!(kind, Some(NoticeKind::Error));
    assert!(
        text.ends_with("background_park_cap=4h, asked for 4h"),
        "{text}"
    );
    saved_at(&mut events, &id, 0, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.session.background_tasks.is_empty())
    })
    .await;
    assert_eq!(
        engine
            .module
            .api()
            .summary_any_app(&minicode_kernel::SessionId(id.clone()))
            .await
            .unwrap()
            .unwrap()
            .background_tasks,
        None
    );
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_signal_from_the_harness_restarts_the_silence_cap() {
    let gate = Gate::default();
    let (engine, id, start) = left_running(vec![
        ScriptStep::Wait(gate.clone()),
        running_in_background(&["npm test", "npm run lint"]),
    ])
    .await;
    advance_to(start, 3 * HOUR).await;
    let mut events = engine.events();
    gate.release();
    saved_at(&mut events, &id, 0, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.session.background_tasks.len() == 2)
    })
    .await;
    for at in [BACKGROUND_PARK_CAP, 6 * HOUR + 59 * MINUTE] {
        advance_to(start, at).await;
        assert_eq!(stopped(&engine.harness.calls()), 0, "parked at {at:?}");
    }
    let mut events = engine.events();
    advance_to(start, 7 * HOUR).await;
    until_parked(&engine, &id, &mut events).await;
    engine.stop().await;
}

fn native_jobs(jobs: &[&str]) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::ExecutionState {
        running: jobs.iter().map(|id| (*id).to_owned()).collect(),
        agents: Vec::new(),
        known: true,
    })
}

#[tokio::test(start_paused = true)]
async fn native_jobs_hold_idle_parking_and_timeout_visibly() {
    parking_clock(async {
        let activity = Gate::default();
        let harness = ScriptedHarness::new(Vec::new())
            .then(vec![
                submit(),
                native_jobs(&["build-1"]),
                completed(),
                ScriptStep::Wait(activity.clone()),
                native_jobs(&["build-1"]),
            ])
            .then(vec![submit(), completed()]);
        let engine = Engine::start(harness).await;
        let id = engine.create("create").await;
        engine.send(&id, "send", "Build").await.unwrap();
        engine.until(&id, "settled", idle).await;
        engine.core().rotation_pending().await.unwrap();
        let start = tokio::time::Instant::now();
        for at in [30 * MINUTE, 3 * HOUR] {
            parking_tick(&engine, start, at).await;
            assert_eq!(
                stopped(&engine.harness.calls()),
                0,
                "native job killed at {at:?}"
            );
        }
        let mut events = engine.events();
        activity.release();
        events.recv().await.unwrap();
        engine.core().rotation_pending().await.unwrap();
        for at in [4 * HOUR, 6 * HOUR + 59 * MINUTE] {
            parking_tick(&engine, start, at).await;
            assert_eq!(
                stopped(&engine.harness.calls()),
                0,
                "native activity ignored at {at:?}"
            );
        }
        parking_tick(&engine, start, 7 * HOUR).await;
        parking_finished(&engine).await;
        let value = engine.fixture.find(&id).await.unwrap();
        assert!(
            notices(&value)
                .iter()
                .any(|(text, kind)| *kind == Some(NoticeKind::Error)
                    && text.contains("background_park_cap=4h"))
        );
        engine.send(&id, "reopen", "Continue").await.unwrap();
        engine
            .until(&id, "replacement settled", |v| {
                idle(v) && user_ids(v).len() == 2
            })
            .await;
        engine.core().rotation_pending().await.unwrap();
        assert_eq!(opens(&engine.harness.calls()).len(), 2);
        parking_tick(&engine, start, 7 * HOUR + 30 * MINUTE).await;
        parking_count(&engine, 2).await;
        engine.stop().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn background_completion_restarts_the_full_idle_window() {
    parking_clock(async {
        for native in [false, true] {
            let done = Gate::default();
            let started = if native {
                native_jobs(&["build-1"])
            } else {
                running_in_background(&["build"])
            };
            let finished = if native {
                native_jobs(&[])
            } else {
                running_in_background(&[])
            };
            let engine = Engine::start(ScriptedHarness::new(vec![
                submit(),
                started,
                completed(),
                ScriptStep::Wait(done.clone()),
                finished,
                emit(HarnessEvent::Context {
                    used: Some(42),
                    window: Some(100),
                }),
            ]))
            .await;
            let id = engine.create("create").await;
            engine.send(&id, "send", "Build").await.unwrap();
            engine.until(&id, "settled", idle).await;
            engine.core().rotation_pending().await.unwrap();
            let start = tokio::time::Instant::now();
            parking_tick(&engine, start, 3 * HOUR + 59 * MINUTE).await;
            let mut changes = engine.module.api().rotation_changes();
            changes.borrow_and_update();
            done.release();
            loop {
                changes.changed().await.unwrap();
                let value = engine.fixture.find(&id).await.unwrap();
                if value.session.background_tasks.is_empty() && value.session.context.is_some() {
                    break;
                }
            }
            engine.core().rotation_pending().await.unwrap();
            parking_tick(&engine, start, 4 * HOUR).await;
            assert_eq!(
                stopped(&engine.harness.calls()),
                0,
                "completion lost its grace"
            );
            parking_tick(&engine, start, 4 * HOUR + 28 * MINUTE).await;
            assert_eq!(
                stopped(&engine.harness.calls()),
                0,
                "completion parked early"
            );
            parking_tick(&engine, start, 4 * HOUR + 29 * MINUTE).await;
            parking_finished(&engine).await;
            let value = engine.fixture.find(&id).await.unwrap();
            assert!(
                !notices(&value)
                    .iter()
                    .any(|(text, _)| text.contains("background_park_cap="))
            );
            engine.stop().await;
        }
    })
    .await;
}

#[tokio::test]
async fn native_jobs_survive_failure_and_refuse_replacement_until_completed() {
    let done = Gate::default();
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        native_jobs(&["build-1"]),
        settle(TurnOutcome::Failed {
            message: "overloaded".into(),
            auth_required: false,
            unavailable: None,
        }),
        ScriptStep::Wait(done.clone()),
        native_jobs(&[]),
        emit(HarnessEvent::Context {
            used: Some(42),
            window: Some(100),
        }),
        submit(),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Build").await.unwrap();
    engine.until(&id, "failed turn", idle).await;
    engine.core().rotation_pending().await.unwrap();
    assert_eq!(
        stopped(&engine.harness.calls()),
        0,
        "native build ended with failed reply"
    );
    engine
        .command(
            "sessions.configure",
            "configure",
            json!({
                "sessionId": id, "model": "claude:opus-5", "runtimeMode":"supervised",
            }),
        )
        .await
        .unwrap();
    let error = engine.send(&id, "refused", "Continue").await.unwrap_err();
    assert_eq!(error.reason.as_deref(), Some("background_work_running"));
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    done.release();
    engine
        .until(&id, "native job completed", |v| v.session.context.is_some())
        .await;
    engine.send(&id, "allowed", "Continue").await.unwrap();
    engine
        .until(&id, "next turn settled", |v| {
            idle(v) && user_ids(v).len() == 2
        })
        .await;
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}

#[tokio::test]
async fn native_jobs_between_turns_can_be_stopped() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        native_jobs(&["build-1"]),
        completed(),
        ScriptStep::Interrupt,
        native_jobs(&[]),
        emit(HarnessEvent::Context {
            used: Some(42),
            window: Some(100),
        }),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Build").await.unwrap();
    engine.until(&id, "settled", idle).await;
    engine
        .command(SessionsCancel::NAME, "stop", json!({"sessionId":id}))
        .await
        .unwrap();
    engine
        .until(&id, "job stopped", |v| v.session.context.is_some())
        .await;
    assert!(
        engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn active_build_and_completion_wake_outlive_idle_deadlines() {
    parking_clock(async {
        let build = Gate::default();
        let wake = Gate::default();
        let wake_done = Gate::default();
        let engine = Engine::start(ScriptedHarness::new(vec![
            submit(),
            completed(),
            submit(),
            delta("Building"),
            emit(HarnessEvent::Context {
                used: Some(42),
                window: Some(100),
            }),
            ScriptStep::Wait(build.clone()),
            running_in_background(&["build-1"]),
            completed(),
            ScriptStep::Wait(wake.clone()),
            running_in_background(&[]),
            ScriptStep::Emit(HarnessSignal::TurnStarted {
                wake: minicode_protocol::sessions::Wake {
                    reason: minicode_protocol::sessions::WakeReason::Background,
                    summary: Some("Build finished".into()),
                },
            }),
            delta("Build passed"),
            emit(HarnessEvent::Context {
                used: Some(43),
                window: Some(100),
            }),
            ScriptStep::Wait(wake_done.clone()),
            completed(),
        ]))
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "Prepare").await.unwrap();
        engine.until(&id, "first done", idle).await;
        engine.core().rotation_pending().await.unwrap();
        engine.send(&id, "build", "Build").await.unwrap();
        engine
            .until(&id, "build active", |v| said(v) == "Building")
            .await;
        let start = tokio::time::Instant::now();
        parking_tick(&engine, start, 6 * HOUR).await;
        assert_eq!(stopped(&engine.harness.calls()), 0, "active build killed");
        build.release();
        engine
            .until(&id, "background build", |v| {
                idle(v) && !v.session.background_tasks.is_empty()
            })
            .await;
        engine.core().rotation_pending().await.unwrap();
        parking_tick(&engine, start, 9 * HOUR + 59 * MINUTE).await;
        wake.release();
        engine
            .until(&id, "wake output", |v| said(v).contains("Build passed"))
            .await;
        engine.core().rotation_pending().await.unwrap();
        parking_tick(&engine, start, 15 * HOUR).await;
        assert_eq!(stopped(&engine.harness.calls()), 0, "wake killed");
        wake_done.release();
        let value = engine.until(&id, "wake settled", idle).await;
        assert_eq!(user_ids(&value).len(), 3);
        assert_eq!(
            submits(&engine.harness.calls()).len(),
            2,
            "wake resubmitted"
        );
        engine.stop().await;
    })
    .await;
}
