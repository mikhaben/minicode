use super::*;

struct DelayedHarness {
    inner: ScriptedHarness,
    entered: Arc<tokio::sync::Notify>,
    gate: minicode_testkit::Gate,
    fail_resume: bool,
}
#[async_trait::async_trait]
impl Harness for DelayedHarness {
    fn descriptor(&self) -> &minicode_harness::api::HarnessDescriptor {
        self.inner.descriptor()
    }
    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        minicode_harness::api::IdleCompactionOwner::Host
    }
    async fn open(
        &self,
        request: OpenRequest,
    ) -> Result<minicode_harness::api::OpenedSession, minicode_harness::api::HarnessError> {
        if request.resume_required {
            assert_eq!(
                request.resume.as_ref().map(|resume| resume.0.as_str()),
                Some("scripted-0")
            );
            assert!(!request.resume_empty);
            self.entered.notify_one();
            self.gate.released().await;
            if self.fail_resume {
                return Err(minicode_harness::api::HarnessError::Spawn {
                    message: "exact native session is gone".into(),
                });
            }
        }
        self.inner.open(request).await
    }
}

async fn delayed_engine(
    clock: &ManualClock,
    fail_resume: bool,
) -> (Engine, Arc<tokio::sync::Notify>, minicode_testkit::Gate) {
    let fixture = Fixture::new().await;
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let entered = Arc::new(tokio::sync::Notify::new());
    let gate = minicode_testkit::Gate::default();
    let native = Arc::new(DelayedHarness {
        inner: harness.clone(),
        entered: entered.clone(),
        gate: gate.clone(),
        fail_resume,
    });
    let launcher = Arc::new(DelayedLauncher {
        base: super::super::Launcher {
            harness: harness.clone(),
            also: Vec::new(),
            state_dir: fixture.sandbox.root().join("harness"),
        },
        harness: native,
    });
    let started = start_with(&fixture, launcher, clock.clock(), Wiring::default()).await;
    let engine = Engine {
        fixture,
        harness,
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    (engine, entered, gate)
}

#[tokio::test]
async fn a_parked_exact_resume_failure_consumes_the_attempt_before_open() {
    let clock = ManualClock::new(START);
    let (engine, entered, gate) = delayed_engine(&clock, true).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Work").await.unwrap();
    engine
        .until(&id, "first turn", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    entered.notified().await;
    assert_eq!(engine.fixture.rows(&format!("SELECT json_extract(body, '$.idleCompaction.attempted') FROM sessions WHERE id='{id}'")).await, vec![vec![Some("1".into())]]);
    gate.release();
    let mut events = engine.events();
    saved_at(&mut events, &id, 1, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    assert_eq!(
        opens(&engine.harness.calls()).len(),
        1,
        "a missing exact resume opened a replacement"
    );
    engine.stop().await;
}

#[tokio::test]
async fn queued_work_during_reopen_skips_compaction_and_drains_normally() {
    let clock = ManualClock::new(START);
    let (engine, entered, gate) = delayed_engine(&clock, false).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Work").await.unwrap();
    engine
        .until(&id, "first turn", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    entered.notified().await;
    run::<minicode_protocol::sessions::SessionsSteer>(
        &engine,
        "real-work",
        &id,
        json!({"text":"Owner wins"}),
    )
    .await
    .unwrap();
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages[0]
            .text,
        "Owner wins"
    );
    gate.release();
    let mut events = engine.events();
    saved_at(&mut events, &id, 1, async || {
        super::super::submits(&engine.harness.calls())
            .iter()
            .any(|input| input.text == "Owner wins")
            && engine
                .fixture
                .find(&id)
                .await
                .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(compact_count(&engine.harness), 0);
    assert!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn provenance_change_while_parked_invalidates_until_new_real_activity() {
    let clock = ManualClock::new(START);
    let compact = vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ];
    let mut fresh_turn = first_turn();
    fresh_turn.extend(compact.clone());
    let harness = ScriptedHarness::new(compact)
        .then(first_turn())
        .then(fresh_turn);
    let (engine, id, _) = started(harness, &clock).await;
    let original_stamp = engine.harness.maintenance_stamp();
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    barrier(&engine).await;
    engine.harness.change_maintenance_provenance();
    let fresh_stamp = engine.harness.maintenance_stamp();
    assert_ne!(fresh_stamp, original_stamp);
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert_eq!(opens(&engine.harness.calls()).len(), 1);
    assert_eq!(compact_count(&engine.harness), 0);
    assert_eq!(
        engine
            .fixture
            .rows(&format!(
                "SELECT json_extract(body, '$.idleCompaction.attempted'), \
             json_extract(body, '$.idleCompaction.identity.stamp') FROM sessions WHERE id='{id}'"
            ))
            .await,
        vec![vec![Some("1".into()), Some(original_stamp)]]
    );
    engine
        .send(&id, "fresh", "Work on the new account provenance")
        .await
        .unwrap();
    let mut events = engine.events();
    saved_at(&mut events, &id, 1, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    barrier(&engine).await;
    assert_eq!(
        engine
            .fixture
            .rows(&format!(
                "SELECT json_extract(body, '$.idleCompaction.anchor'), \
             json_extract(body, '$.idleCompaction.attempted'), \
             json_extract(body, '$.idleCompaction.quiescent'), \
             json_extract(body, '$.idleCompaction.identity.stamp'), \
             json_extract(body, '$.idleCompaction.identity.native') FROM sessions WHERE id='{id}'"
            ))
            .await,
        vec![vec![
            Some("fresh".into()),
            Some("0".into()),
            Some("1".into()),
            Some(fresh_stamp.clone()),
            Some("scripted-0".into()),
        ]]
    );
    let mut events = engine.events();
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    saved_at(&mut events, &id, 1, async || {
        compact_count(&engine.harness) == 1
            && engine
                .fixture
                .find(&id)
                .await
                .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    let calls = engine.harness.calls();
    let requests = opens(&calls);
    assert!(matches!(requests.len(), 2 | 3), "{requests:#?}");
    assert!(!requests[1].resume_required);
    for (index, request) in requests.iter().enumerate().skip(1) {
        assert_eq!(
            request.resume.as_ref().map(|resume| resume.0.as_str()),
            Some("scripted-0")
        );
        assert!(!request.resume_empty);
        if index > 1 {
            assert!(request.resume_required);
        }
    }
    assert_eq!(super::super::submits(&calls).len(), 2);
    assert_eq!(compact_count(&engine.harness), 1);
    assert_eq!(
        engine
            .fixture
            .rows(&format!(
                "SELECT json_extract(body, '$.idleCompaction.anchor'), \
             json_extract(body, '$.idleCompaction.attempted'), \
             json_extract(body, '$.idleCompaction.identity.stamp') FROM sessions WHERE id='{id}'"
            ))
            .await,
        vec![vec![
            Some("fresh".into()),
            Some("1".into()),
            Some(fresh_stamp)
        ]]
    );
    engine.stop().await;
}

#[tokio::test]
async fn provenance_change_during_guarded_open_prevents_native_dispatch() {
    let clock = ManualClock::new(START);
    let (engine, entered, gate) = delayed_engine(&clock, false).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Work").await.unwrap();
    engine
        .until(&id, "first turn", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    entered.notified().await;
    engine.harness.change_maintenance_provenance();
    gate.release();
    let mut events = engine.events();
    saved_at(&mut events, &id, 1, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    assert_eq!(super::super::submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn restart_invalidates_unattempted_provenance_without_starting_a_model() {
    let clock = ManualClock::new(START);
    let (engine, id, _) = started(ScriptedHarness::new(first_turn()), &clock).await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    barrier(&engine).await;
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert!(engine.harness.calls().is_empty());
    assert_eq!(engine.fixture.rows(&format!("SELECT json_extract(body, '$.idleCompaction.attempted') FROM sessions WHERE id='{id}'")).await, vec![vec![Some("1".into())]]);
    engine.stop().await;
}
