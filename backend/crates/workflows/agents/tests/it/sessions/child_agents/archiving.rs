use super::*;
use minicode_kernel::error::ErrorCode;

fn interrupted(calls: &[Call], session: usize) -> bool {
    calls
        .iter()
        .any(|call| matches!(call, Call::Interrupt { session: s } if *s == session))
}

#[tokio::test]
async fn a_stop_reaches_the_harness_even_when_its_save_fails() {
    let harness = ScriptedHarness::new(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let running = engine
        .until(&id, "running turn", |value| {
            value.status == SessionStatus::Running && value.session.provider_session_id.is_some()
        })
        .await;
    engine
        .fixture
        .sql(
            "CREATE TRIGGER refuse_stop BEFORE UPDATE OF body ON sessions \
             WHEN json_extract(NEW.body, '$.userStopRunId') IS NOT NULL \
             BEGIN SELECT RAISE(ABORT, 'the test refuses the stop''s save'); END",
        )
        .await;
    let stop = engine
        .command(
            SessionsCancel::NAME,
            "stop",
            json!({ "sessionId": id, "runId": running.run_id }),
        )
        .await;
    assert!(stop.is_err(), "the stop's save was refused: {stop:?}");
    engine
        .calls_until("the stop's interrupt", |calls| interrupted(calls, 0))
        .await;
    engine
        .until(&id, "the stopped turn settled", |value| !value.session.busy)
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn archiving_a_running_child_waits_until_it_stopped() {
    let held = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Wait(held.clone()), cancelled()])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    for working in [&child, &parent] {
        let refused = engine
            .core()
            .update_session(
                AppId::MINICODE,
                &SessionId(working.clone()),
                SessionPatch {
                    archived: Some(true),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("session_working"));
        assert!(refused.message.contains(&child), "{}", refused.message);
    }
    let value = engine.fixture.find(&child).await.unwrap();
    assert!(value.session.busy && !value.archived);
    engine
        .core()
        .stop_session(&SessionId(child.clone()))
        .await
        .unwrap();
    set_archived(&engine, &child, true).await;
    assert!(engine.fixture.find(&child).await.unwrap().archived);
    task(&engine, &parent, &child, "again", "Build it again").await;
    assert!(!engine.fixture.find(&child).await.unwrap().archived);
    engine.stop().await;
}

#[tokio::test]
async fn a_task_sent_after_stopping_an_idle_child_runs_and_the_child_archives() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    let settled = |value: &HostSession| value.status == SessionStatus::Idle && !value.session.busy;
    engine
        .until(&child, "the first task settles", settled)
        .await;
    let stopped = engine
        .core()
        .stop_session(&SessionId(child.clone()))
        .await
        .unwrap();
    assert!(!stopped, "an idle child had no turn to stop");
    task(&engine, &parent, &child, "stand-down", "Stand down").await;
    engine
        .until(&child, "the task sent after the stop settles", |value| {
            settled(value) && received(value).len() == 2
        })
        .await;
    set_archived(&engine, &child, true).await;
    assert!(engine.fixture.find(&child).await.unwrap().archived);
    engine.stop().await;
}

async fn stopped_child_left_running(engine: &Engine, reports: bool) -> (String, String) {
    let parent = engine.create("create-parent").await;
    let child = attached_with_reports(engine, &parent, 1, "create-child", reports).await;
    task(engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "the task settles", |value| {
            value.status == SessionStatus::Idle && !value.session.busy
        })
        .await;
    let stopped = engine
        .core()
        .stop_session(&SessionId(child.clone()))
        .await
        .unwrap();
    assert!(!stopped, "an idle child had no turn to stop");
    engine
        .fixture
        .sql(&format!(
            "UPDATE sessions SET status = 'running', turn_state = 'running', \
             body = json_set(body, '$.status', 'running', '$.turnRecord.state', 'running') \
             WHERE id = '{child}'"
        ))
        .await;
    assert_eq!(
        engine.fixture.find(&child).await.unwrap().status,
        SessionStatus::Running
    );
    (parent, child)
}

fn archive_refusal(result: Result<(), BackendError>) -> Option<String> {
    result.err().and_then(|error| error.reason)
}

async fn try_archive(engine: &Engine, id: &str) -> Result<(), BackendError> {
    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(id.to_owned()),
            SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            },
        )
        .await
        .map(|_| ())
}

#[tokio::test]
async fn stopping_a_child_left_running_without_a_turn_settles_it_and_archive_follows() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let (_, child) = stopped_child_left_running(&engine, true).await;
    assert_eq!(
        archive_refusal(try_archive(&engine, &child).await).as_deref(),
        Some("session_working"),
        "a working record refuses archive before the stop"
    );
    let stopped = engine
        .core()
        .stop_session(&SessionId(child.clone()))
        .await
        .unwrap();
    assert!(stopped, "the stop settled the turn the record still showed");
    let value = engine.fixture.find(&child).await.unwrap();
    assert_eq!(value.status, SessionStatus::Idle);
    assert!(!value.session.busy);
    try_archive(&engine, &child).await.unwrap();
    assert!(engine.fixture.find(&child).await.unwrap().archived);
    engine.stop().await;
}

#[tokio::test]
async fn stopping_a_parents_agents_settles_a_child_left_running_without_a_turn() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit()])
        .then(vec![submit()]);
    let engine = engine(harness).await;
    let (parent, recovered) = stopped_child_left_running(&engine, false).await;
    assert_eq!(
        engine.fixture.find(&parent).await.unwrap().status,
        SessionStatus::Idle
    );
    let receipt = engine
        .command(
            SessionsCancel::NAME,
            "stop-agents",
            json!({ "sessionId": parent, "agents": true }),
        )
        .await
        .unwrap();
    let value = engine.fixture.find(&recovered).await.unwrap();
    assert_eq!(value.status, SessionStatus::Idle);
    assert!(!value.session.busy);
    let cancelled = engine
        .command(
            SessionsCancel::NAME,
            "stop-child",
            json!({ "sessionId": recovered }),
        )
        .await;
    assert!(
        cancelled.is_err(),
        "a settled child has nothing left to stop: {cancelled:?}"
    );
    engine
        .send(&parent, "new-parent-turn", "Keep working")
        .await
        .unwrap();
    let running = engine
        .until(&parent, "the new root turn is running", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let attached = attached_with_reports(&engine, &parent, 1, "new-child", false).await;
    task(
        &engine,
        &parent,
        &attached,
        "new-child-turn",
        "Also keep working",
    )
    .await;
    let attached_run = engine
        .until(&attached, "the newly attached child is running", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let mismatch = engine
        .command(
            SessionsCancel::NAME,
            "stop-agents",
            json!({ "sessionId": parent, "agents": true, "runId": running.run_id }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        mismatch.reason.as_deref(),
        Some("command_signature_mismatch")
    );
    let replay = engine
        .command(
            SessionsCancel::NAME,
            "stop-agents",
            json!({ "sessionId": parent, "agents": true }),
        )
        .await
        .unwrap();
    assert_eq!(
        (replay.command_id, replay.session_id, replay.revision),
        (receipt.command_id, receipt.session_id, receipt.revision)
    );
    let value = engine.fixture.find(&parent).await.unwrap();
    assert_eq!(
        (value.status, value.run_id),
        (SessionStatus::Running, running.run_id)
    );
    let value = engine.fixture.find(&attached).await.unwrap();
    assert_eq!(
        (value.status, value.run_id),
        (SessionStatus::Running, attached_run.run_id)
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_stale_cancel_does_not_settle_a_different_recovered_run() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let (_, child) = stopped_child_left_running(&engine, true).await;
    let refused = engine
        .command(
            SessionsCancel::NAME,
            "stale-cancel",
            json!({ "sessionId": child, "runId": "another-run" }),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(
        engine.fixture.find(&child).await.unwrap().status,
        SessionStatus::Running
    );
    let run = engine.fixture.find(&child).await.unwrap().run_id.unwrap();
    engine
        .command(
            SessionsCancel::NAME,
            "current-cancel",
            json!({ "sessionId": child, "runId": run }),
        )
        .await
        .unwrap();
    assert_eq!(
        engine.fixture.find(&child).await.unwrap().status,
        SessionStatus::Idle
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_recovered_cancel_replays_before_and_after_a_later_turn_starts() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit()]);
    let engine = engine(harness).await;
    let (parent, child) = stopped_child_left_running(&engine, true).await;
    let params = json!({ "sessionId": child });
    let receipt = engine
        .command(SessionsCancel::NAME, "recover-cancel", params.clone())
        .await
        .unwrap();
    let before = engine
        .command(SessionsCancel::NAME, "recover-cancel", params.clone())
        .await
        .unwrap();
    assert_eq!(before.revision, receipt.revision);
    task(&engine, &parent, &child, "later-turn", "Keep working").await;
    let running = engine
        .until(&child, "the later turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let after = engine
        .command(SessionsCancel::NAME, "recover-cancel", params)
        .await
        .unwrap();
    assert_eq!(
        (after.command_id, after.session_id, after.revision),
        (receipt.command_id, receipt.session_id, receipt.revision)
    );
    let value = engine.fixture.find(&child).await.unwrap();
    assert_eq!(
        (value.status, value.run_id),
        (SessionStatus::Running, running.run_id)
    );
    engine.stop().await;
}

async fn set_archived(engine: &Engine, id: &str, archived: bool) {
    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(id.to_owned()),
            SessionPatch {
                archived: Some(archived),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
}

async fn unarchived_at(engine: &Engine, id: &str) -> Option<String> {
    let sql = format!(
        "SELECT CAST(json_extract(body, '$.unarchivedAt') AS TEXT) FROM sessions WHERE id = '{id}'"
    );
    engine.fixture.rows(&sql).await[0][0].clone()
}

#[tokio::test]
async fn an_agents_message_brings_back_its_session_alone() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let grandchild = attached(&engine, &child, 2, "create-grandchild").await;
    set_archived(&engine, &parent, true).await;
    let mut events = engine.events();
    task(&engine, &parent, &child, "again", "Again").await;
    let back = summary(&engine, &child).await;
    assert!(!back.archived);
    assert_eq!(back.archived_at, None);
    assert_eq!(back.archived_by, None);
    assert!(unarchived_at(&engine, &child).await.is_some());
    assert!(summary(&engine, &grandchild).await.archived);
    assert!(summary(&engine, &parent).await.archived);
    let mut heard = false;
    while let Ok(event) = events.try_recv() {
        heard |= matches!(
            event,
            minicode_sessions::api::SessionEvent::ListChanged { session: Some(id), .. }
                if id.0 == child
        );
    }
    assert!(heard, "the list never heard the session came back");
    engine.stop().await;
}

#[tokio::test]
async fn the_users_message_brings_back_its_session_alone() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![
            ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
            submit(),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let below = child(&engine, &parent, "create-child").await;
    set_archived(&engine, &parent, true).await;
    engine.send(&parent, "user", "Hello").await.unwrap();
    assert!(!summary(&engine, &parent).await.archived);
    assert!(unarchived_at(&engine, &parent).await.is_some());
    assert!(summary(&engine, &below).await.archived);
    engine
        .until(&parent, "the turn ended", |value| !value.session.busy)
        .await;

    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(parent.clone()),
            SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    engine
        .command(
            "sessions.editLastTurn",
            "edit",
            json!({ "sessionId": parent, "text": "Hello again" }),
        )
        .await
        .unwrap();
    assert!(!summary(&engine, &parent).await.archived);
    assert!(summary(&engine, &below).await.archived);
    engine
        .until(&parent, "the edited turn ended", |value| {
            !value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| block.id() == "edit")
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn an_archived_child_settles_its_parent_and_leaves_no_tombstone() {
    let held = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Wait(held.clone()), cancelled()])
        .then(vec![submit(), completed()]);
    let ledger = Arc::new(Ledger::new());
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::clone(&ledger) as Arc<dyn AgentLedger>),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .core()
        .stop_session(&SessionId(child.clone()))
        .await
        .unwrap();
    set_archived(&engine, &child, true).await;
    let (key, settled) = (parent.clone(), Arc::clone(&ledger));
    let settled = engine
        .fixture
        .store
        .read(move |conn| Ok(settled.subtree_settled(conn, &key).unwrap()))
        .await
        .unwrap();
    assert!(settled, "the parent stays waiting for an archived child");
    engine
        .core()
        .delete_session(&SessionId(child.clone()))
        .await
        .unwrap();
    let tombstones =
        format!("SELECT watcher_id FROM agent_subject_history WHERE subject_id = '{child}'");
    assert!(engine.fixture.rows(&tombstones).await.is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn only_an_archive_change_makes_the_watching_lists_read_again() {
    let ledger = Arc::new(Ledger::new());
    let engine = Engine::wired(
        Fixture::with_agents().await,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
        Wiring {
            agents: Some(Arc::clone(&ledger) as Arc<dyn AgentLedger>),
            ..Wiring::default()
        },
    )
    .await;
    let id = engine.create("create").await;
    let mut links = ledger.links();
    links.borrow_and_update();
    let patch = SessionPatch {
        title: Some("Renamed".to_owned()),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(id.clone()), patch)
        .await
        .unwrap();
    assert!(!links.has_changed().unwrap(), "a rename");
    set_archived(&engine, &id, true).await;
    assert!(links.has_changed().unwrap(), "an archive");
    links.borrow_and_update();
    set_archived(&engine, &id, false).await;
    assert!(links.has_changed().unwrap(), "an unarchive");
    links.borrow_and_update();
    set_archived(&engine, &id, true).await;
    links.borrow_and_update();
    engine.send(&id, "back", "Back").await.unwrap();
    assert!(links.has_changed().unwrap(), "a message");
    engine
        .until(&id, "the turn ended", |value| !value.session.busy)
        .await;
    engine.stop().await;
}
