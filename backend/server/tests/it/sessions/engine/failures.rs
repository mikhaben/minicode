use super::*;

const STORAGE_FAILED: &str =
    "Session storage failed during this turn. Inspect its work before continuing.";

async fn fail_saves_at(fixture: &Fixture, revision: u64) {
    fixture
        .sql(&format!(
            "CREATE TABLE fail_saves (revision INTEGER NOT NULL);
             INSERT INTO fail_saves VALUES ({revision});
             CREATE TRIGGER fail_saves BEFORE UPDATE ON sessions
             WHEN NEW.revision IN (SELECT revision FROM fail_saves)
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ))
        .await;
}

async fn heal(fixture: &Fixture) {
    fixture.sql("DELETE FROM fail_saves").await;
}

#[tokio::test]
async fn a_harness_start_that_timed_out_marks_its_notice() {
    let captured = crate::support::logs::Captured::install();
    let harness = ScriptedHarness::new(Vec::new()).with_open_error(HarnessError::StartTimedOut {
        message: "The harness did not answer initialize".into(),
    });
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let failed = engine.until(&id, "the turn fails", idle).await;
    let notices: Vec<_> = failed
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) => Some((
                system.text.clone(),
                system.start_timed_out,
                system.auth_required,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        [(
            "could not start the harness: The harness did not answer initialize".to_owned(),
            true,
            false
        )]
    );
    let opened = captured
        .wait_for("harness.opened", |record| record["outcome"] == "failed")
        .await;
    assert_eq!(opened["error_kind"], "harness.StartTimedOut", "{opened}");
    engine.stop().await;
}

#[tokio::test]
async fn a_continuing_error_settles_and_stays_warm() {
    let declined = "OpenCode asked for an unsupported form. The question was declined.";
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::Error {
            message: declined.to_owned(),
            continues: true,
            auth_required: false,
            unavailable: None,
        }),
        delta("Continuing without it."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let done = engine.until(&id, "the turn settles", idle).await;
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("settled")
    );
    assert_eq!(said(&done), "Continuing without it.");
    assert_eq!(notices(&done)[0].0, declined);
    assert_eq!(stopped(&engine.harness.calls()), 0);
    engine.stop().await;
}

#[tokio::test]
async fn contains_a_storage_failure_and_settles_interrupted() {
    let harness = ScriptedHarness::new(vec![submit(), delta("Retained output"), ask_approval("1")]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    fail_saves_at(&engine.fixture, 6).await;
    engine.send(&id, "send", "Work").await.unwrap();
    engine.calls_until("the harness is stopped", parked).await;
    assert_eq!(revision(&engine.fixture, &id).await, 5);
    heal(&engine.fixture).await;
    let value = engine
        .until(&id, "the turn settles interrupted", |value| {
            value.status == SessionStatus::Interrupted
        })
        .await;
    assert_eq!(said(&value), "Retained output");
    assert!(!value.session.busy && !awaits_approval(&value));
    assert_eq!(
        notices(&value).last(),
        Some(&(STORAGE_FAILED.to_owned(), Some(NoticeKind::Error)))
    );
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("interrupted")
    );
    engine.stop().await;
}

#[tokio::test]
async fn retries_a_failed_settlement() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("1"),
        ScriptStep::Respond,
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the approval is asked", awaits_approval)
        .await;
    assert_eq!(asked.revision, 6);
    fail_saves_at(&engine.fixture, 8).await;
    let run = asked.run_id.unwrap();
    approve(&engine, "allow", &id, &run, "1", "allow")
        .await
        .unwrap();
    engine.calls_until("the harness is stopped", parked).await;
    assert_eq!(
        engine.fixture.find(&id).await.unwrap().status,
        SessionStatus::Running
    );
    heal(&engine.fixture).await;
    let value = engine
        .until(&id, "the settlement is saved", |value| {
            value.status == SessionStatus::Interrupted
        })
        .await;
    assert!(!value.session.busy);
    assert_eq!(
        notices(&value).last(),
        Some(&(STORAGE_FAILED.to_owned(), Some(NoticeKind::Error)))
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_failed_admission_changes_nothing() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    fail_saves_at(&engine.fixture, 2).await;
    let error = engine.send(&id, "send", "Work").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal);
    assert_eq!(revision(&engine.fixture, &id).await, 1);
    let receipts = engine
        .fixture
        .rows("SELECT command_id FROM receipts WHERE command_id = 'send'")
        .await;
    assert!(receipts.is_empty());
    assert!(engine.harness.calls().is_empty());

    heal(&engine.fixture).await;
    let receipt = engine.send(&id, "send", "Work").await.unwrap();
    assert_eq!(receipt.revision, 2);
    engine.until(&id, "the turn settles", idle).await;
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn second_session_on_one_resume_ref_is_refused() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit()])).await;
    let first = engine.create("create-a").await;
    let second = engine.create("create-b").await;
    for id in [&first, &second] {
        let before = engine.fixture.find(id).await.unwrap();
        let mut shared = before.clone();
        shared.revision += 1;
        shared.session.provider_session_id = Some("shared".to_owned());
        engine
            .fixture
            .save(
                &shared,
                Some(&before),
                fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
    }
    engine.send(&first, "send-a", "Work").await.unwrap();
    engine
        .calls_until("the first session's process opens", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    let before = engine.fixture.find(&second).await.unwrap();
    assert_eq!(
        conflict_reason(engine.send(&second, "send-b", "Work too").await),
        (ErrorCode::Conflict, Some("resume_in_use".to_owned()))
    );
    assert_eq!(engine.fixture.find(&second).await.unwrap(), before);
    let receipts = engine
        .fixture
        .rows("SELECT command_id FROM receipts WHERE command_id = 'send-b'")
        .await;
    assert!(receipts.is_empty());
    let first_value = engine.fixture.find(&first).await.unwrap();
    assert_eq!(
        (first_value.status, user_ids(&first_value)),
        (SessionStatus::Running, vec!["send-a".to_owned()])
    );
    assert_eq!(opens(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn reuses_the_warm_process_then_parks_it_when_idle() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let created = engine.fixture.find(&id).await.unwrap();
    let tasks = TasksBlock {
        id: "tasks".to_owned(),
        text: "Retained task".to_owned(),
        key: None,
        provider_session_id: Some("conversation".to_owned()),
        explanation: None,
        items: Vec::new(),
    };
    let mut seeded = created.clone();
    seeded.revision = 2;
    seeded.session.provider_session_id = Some("conversation".to_owned());
    seeded.session.blocks = vec![std::sync::Arc::new(Block::Tasks(tasks.clone()))];
    engine
        .fixture
        .save(
            &seeded,
            Some(&created),
            super::super::changed(&["tasks"]),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;

    let wait = crate::support::daemon::DAEMON_WAIT;
    let (release_clock, held_clock) = std::sync::mpsc::channel::<()>();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (expire, mut expired) = tokio::sync::oneshot::channel();
    let holding = tokio::task::spawn_blocking(move || {
        let _ = entered.send(());
        if held_clock.recv_timeout(wait) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = expire.send(());
        }
    });
    ready.await.unwrap();
    let mut progress = engine.module.api().rotation_changes();
    let mut events = engine.events();
    let parking = async {
        engine.send(&id, "one", "One").await.unwrap();
        saved_at(&mut events, &id, 6, async || {
            submits(&engine.harness.calls()).len() == 1
        })
        .await;
        engine.send(&id, "two", "Two").await.unwrap();
        saved_at(&mut events, &id, 10, async || {
            submits(&engine.harness.calls()).len() == 2
        })
        .await;
        assert!(engine.core().rotation_pending().await.unwrap().is_empty());
        let calls = engine.harness.calls();
        assert_eq!((opens(&calls).len(), submits(&calls).len()), (1, 2));
        assert_eq!(stopped(&calls), 0);

        tokio::time::advance(Duration::from_secs(30 * 60) - Duration::from_millis(1)).await;
        assert!(engine.core().rotation_pending().await.unwrap().is_empty());
        assert_eq!(stopped(&engine.harness.calls()), 0, "parked early");
        tokio::time::advance(Duration::from_millis(1)).await;
        loop {
            progress.borrow_and_update();
            if parked(&engine.harness.calls()) {
                break;
            }
            progress.changed().await.unwrap();
        }
    };
    tokio::select! {
        () = parking => {},
        _ = &mut expired => panic!(
            "warm reuse and idle park exceeded {wait:?} wall time; calls: {:#?}",
            engine.harness.calls()
        ),
    }
    drop(release_clock);
    holding.await.unwrap();

    engine.send(&id, "three", "Three").await.unwrap();
    saved_at(&mut events, &id, 14, async || {
        let calls = engine.harness.calls();
        opens(&calls).len() == 2 && submits(&calls).len() == 3
    })
    .await;
    let calls = engine.harness.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2);
    assert_eq!(
        opened[1].resume.as_ref().map(|resume| resume.0.as_str()),
        Some("conversation")
    );
    let restored = opened[1].restore.as_ref().unwrap();
    assert_eq!(restored.task_lists, vec![tasks]);
    assert!(!calls.iter().any(|call| matches!(call, Call::Close { .. })));
    assert!(opened.iter().all(|open| open.media.is_some()));
    engine.stop().await;
}
