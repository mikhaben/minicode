use super::*;

fn settle(outcome: TurnOutcome) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled { outcome })
}

fn resumes(calls: &[Call]) -> Vec<Option<String>> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request.resume.as_ref().map(|resume| resume.0.clone())),
            _ => None,
        })
        .collect()
}

async fn turn_ending(engine: &Engine, name: &str, prompt: &str) -> String {
    let id = engine.create(&format!("create-{name}")).await;
    engine
        .send(&id, &format!("send-{name}"), prompt)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn the_latest_turn_records_how_each_turn_ended() {
    let reported = emit(HarnessEvent::Error {
        message: "stream died".to_owned(),
        continues: false,
        auth_required: false,
        unavailable: None,
    });
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), ScriptStep::Interrupt, completed()])
        .then(vec![
            submit(),
            settle(TurnOutcome::Failed {
                message: "provider exited".to_owned(),
                auth_required: false,
                unavailable: None,
            }),
        ])
        .then(vec![submit(), reported, completed()])
        .then(vec![submit()]);
    let engine = Engine::start(harness).await;
    let finished = turn_ending(&engine, "finished", "One").await;
    engine.until(&finished, "settled", idle).await;
    let stopped = turn_ending(&engine, "stopped", "Two").await;
    let running = engine
        .until(&stopped, "running", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let params = json!({ "sessionId": stopped, "runId": running.run_id.unwrap() });
    engine
        .command(
            minicode_protocol::sessions::SessionsCancel::NAME,
            "stop",
            params,
        )
        .await
        .unwrap();
    engine.until(&stopped, "stopped", idle).await;
    let thrown = turn_ending(&engine, "thrown", "Three").await;
    engine.until(&thrown, "failed", idle).await;
    let own = turn_ending(&engine, "reported", "Four").await;
    engine.until(&own, "failed by its report", idle).await;
    let closed = turn_ending(&engine, "closed", "Five").await;
    engine
        .calls_until("the last turn is submitted", |calls| {
            calls
                .iter()
                .filter(|call| matches!(call, Call::Submit { .. }))
                .count()
                == 5
        })
        .await;
    let fixture = engine.stop().await;

    let expected = [
        (&finished, TurnState::Settled, None),
        (&stopped, TurnState::Stopped, None),
        (&thrown, TurnState::Failed, Some("provider exited")),
        (&own, TurnState::Failed, Some("stream died")),
        (&closed, TurnState::Interrupted, None),
    ];
    for (id, state, error) in expected {
        let summary = read_summary(&fixture.store, AppId::MINICODE, &SessionId(id.clone()))
            .await
            .unwrap()
            .unwrap();
        let value = read_session(&fixture.store, AppId::MINICODE, &SessionId(id.clone()))
            .await
            .unwrap()
            .unwrap();
        let latest = summary.latest_turn.unwrap();
        assert_eq!(
            (&latest.run_id, latest.state, latest.error.as_deref()),
            (value.run_id.as_ref().unwrap(), state, error),
            "{id}"
        );
        assert_eq!(
            latest
                .provenance
                .map(|provenance| provenance.initiated_by.kind),
            Some(ActorKind::User),
            "{id}"
        );
        assert_eq!(
            latest.stopped_by.is_some(),
            state == TurnState::Stopped,
            "{id}"
        );
        assert!(latest.started_at.is_some(), "{id}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_native_pi_abort_is_listed_as_stopped_without_a_stop() {
    let flow = Flow::with_fake(Fake::new("pi", &["pi/native-abort.jsonl"]), &[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client,"create",json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    flow_send(&client, "send", &session, "A").await.unwrap();
    let ended = follower
        .until("the aborted turn ends", |value| {
            flow_idle(value) && texts(value, "assistant") == ["Partial"]
        })
        .await;
    assert_eq!(notices(ended), []);
    let latest = summary(&client, &project, &session)
        .await
        .latest_turn
        .expect("the list shows the latest turn");
    assert_eq!((latest.state, latest.error), (TurnState::Stopped, None));
    let sent = stdin(&flow.fake.log());
    assert!(sent.iter().all(|line| line["type"] != "abort"), "{sent:?}");
    assert_eq!(
        sent.iter().filter(|line| line["type"] == "prompt").count(),
        1
    );
}

#[tokio::test]
async fn a_removed_worktree_is_never_resumed() {
    let fixture = Fixture::new().await;
    let mut gone = fixture.session("gone", vec![user("u", "Work")]);
    gone.session.provider_session_id = Some("stale".to_owned());
    gone.session.worktree_removed = true;
    fixture
        .save(
            &gone,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let mut crashed = fixture.session("crashed", vec![user("c", "Work")]);
    crashed.status = SessionStatus::Running;
    crashed.run_id = Some("crashed".to_owned());
    crashed.session.busy = true;
    crashed.session.provider_session_id = Some("stale-too".to_owned());
    crashed.session.worktree_removed = true;
    fixture
        .save(
            &crashed,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;

    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    let probe = json!({ "sessionId": "crashed", "runId": "none" });
    let refused = engine
        .command(
            minicode_protocol::sessions::SessionsCancel::NAME,
            "probe",
            probe,
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        ErrorCode::Conflict,
        "boot's continues ran first"
    );
    assert!(
        engine.harness.calls().is_empty(),
        "a removed worktree continued"
    );
    let crashed = engine.fixture.find("crashed").await.unwrap();
    assert_eq!(crashed.status, SessionStatus::Interrupted);

    engine.send("gone", "send", "Again").await.unwrap();
    engine.until("gone", "the turn settles", idle).await;
    assert_eq!(resumes(&engine.harness.calls()), [None]);
    engine.stop().await;
}

#[tokio::test]
async fn stopping_a_session_settles_its_turn_and_parks_its_process() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit()])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let running = engine.create("running").await;
    engine.send(&running, "send-1", "Work").await.unwrap();
    engine
        .until(&running, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let id = SessionId(running.clone());
    assert!(engine.core().stop_session(&id).await.unwrap());
    let value = engine.fixture.find(&running).await.unwrap();
    assert_eq!(value.status, SessionStatus::Idle);
    assert!(notices(&value).is_empty(), "{:?}", notices(&value));
    assert_eq!(
        turn_state(&engine.fixture, &running).await.as_deref(),
        Some("stopped")
    );
    assert!(parked(&engine.harness.calls()));
    assert!(!engine.core().stop_session(&id).await.unwrap());

    let warm = engine.create("warm").await;
    engine.send(&warm, "send-2", "Work").await.unwrap();
    engine.until(&warm, "the turn settles", idle).await;
    let parks = |calls: &[Call]| {
        calls
            .iter()
            .filter(|call| matches!(call, Call::Park { .. }))
            .count()
    };
    assert_eq!(parks(&engine.harness.calls()), 1);
    let warm_id = SessionId(warm.clone());
    assert!(!engine.core().stop_session(&warm_id).await.unwrap());
    assert_eq!(
        parks(&engine.harness.calls()),
        2,
        "the warm process runs on"
    );
    let unknown = SessionId("no-such-session".to_owned());
    assert!(!engine.core().stop_session(&unknown).await.unwrap());
    engine.stop().await;
}

#[tokio::test]
async fn configuring_one_session_leaves_a_running_sessions_model_alone() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit()]);
    let engine = Engine::start(harness).await;
    let running = engine.create("running").await;
    engine.send(&running, "send-1", "Work").await.unwrap();
    engine
        .until(&running, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let opens = |calls: &[Call]| {
        calls
            .iter()
            .filter(|call| matches!(call, Call::Open(_)))
            .count()
    };
    let opened = opens(&engine.harness.calls());
    let fresh = engine.create("fresh").await;
    engine
        .command(
            "sessions.configure",
            "configure-fresh",
            json!({ "sessionId": fresh, "harness": "claude", "model": "claude:opus",
                "runtimeMode": "supervised" }),
        )
        .await
        .unwrap();
    let value = engine.fixture.find(&running).await.unwrap();
    assert_eq!(value.session.model, "claude:sonnet-5");
    assert_eq!(value.status, SessionStatus::Running);
    assert_eq!(
        engine.fixture.find(&fresh).await.unwrap().session.model,
        "claude:opus"
    );
    assert_eq!(
        opens(&engine.harness.calls()),
        opened,
        "the running process stays"
    );
    engine.stop().await;
}
