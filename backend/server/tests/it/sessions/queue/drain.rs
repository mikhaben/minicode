use super::*;

const CONTINUE: &str = "Continue from where you left off.";

#[tokio::test]
async fn enqueue_on_either_side_of_settlement_keeps_two_rows_in_order() {
    for enqueue_before_settle in [false, true] {
        let settle_gate = Gate::default();
        let engine = Engine::start(ScriptedHarness::new(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            emit(HarnessEvent::UsageLimited {
                resets_at: None,
                window: None,
            }),
            ScriptStep::Wait(settle_gate.clone()),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]))
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        engine.until(&id, "approval", awaits_approval).await;
        run::<SessionsQueue>(
            &engine,
            "one",
            &id,
            json!({"text":"One","followUp":"queue"}),
        )
        .await
        .unwrap();
        if enqueue_before_settle {
            run::<SessionsQueue>(
                &engine,
                "two",
                &id,
                json!({"text":"Two","followUp":"queue"}),
            )
            .await
            .unwrap();
        }
        approve(&engine, &id, "hold").await;
        engine
            .until(&id, "limit before settlement", |v| {
                v.session.usage_limit.is_some()
            })
            .await;
        settle_gate.release();
        engine.until(&id, "settled", idle).await;
        if !enqueue_before_settle {
            run::<SessionsQueue>(
                &engine,
                "two",
                &id,
                json!({"text":"Two","followUp":"queue"}),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            queued(&engine.fixture.find(&id).await.unwrap()),
            ["One", "Two"]
        );
        run::<SessionsUsageLimitUpdate>(&engine, "dismiss", &id, json!({"dismiss":true}))
            .await
            .unwrap();
        let done = engine
            .until(&id, "both turns", |v| idle(v) && users(v).len() == 3)
            .await;
        assert_eq!(users(&done), ["First", "One", "Two"]);
        assert_eq!(
            user_ids(&done),
            [
                "first".to_owned(),
                drain_id(&id, "one"),
                drain_id(&id, "two")
            ]
        );
        assert_eq!(submitted_texts(&engine), ["First", "One", "Two"]);
        assert!(steers(&engine.harness.calls()).is_empty());
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_persisted_backlog_drains_once_in_order_after_restart() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        emit(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        }),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    for (key, text) in [("one", "One"), ("two", "Two")] {
        run::<SessionsQueue>(&engine, key, &id, json!({"text":text,"followUp":"queue"}))
            .await
            .unwrap();
    }
    approve(&engine, &id, "hold").await;
    let saved = engine
        .until(&id, "settled backlog", |v| {
            idle(v) && v.session.usage_limit.is_some()
        })
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed(), submit(), completed()]),
        Clock::system(),
    )
    .await;
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages,
        saved.session.queued_messages
    );
    run::<SessionsUsageLimitUpdate>(&engine, "dismiss", &id, json!({"dismiss":true}))
        .await
        .unwrap();
    let done = engine
        .until(&id, "restarted backlog", |v| idle(v) && users(v).len() == 3)
        .await;
    assert_eq!(users(&done), ["First", "One", "Two"]);
    assert_eq!(
        user_ids(&done),
        [
            "first".to_owned(),
            drain_id(&id, "one"),
            drain_id(&id, "two")
        ]
    );
    assert_eq!(submitted_texts(&engine), ["One", "Two"]);
    assert!(queued(&done).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_failed_queue_send_preserves_the_row_without_a_duplicate_user_input() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    let path = engine.fixture.sandbox.root().join("queued.txt");
    std::fs::write(&path, b"attachment").unwrap();
    run::<SessionsQueue>(&engine, "queued", &id, json!({"text":"Queued","followUp":"queue","attachments":[{"path":path,"name":"queued.txt","mimeType":"text/plain","kind":"file","size":10}]})).await.unwrap();
    let original = engine
        .fixture
        .find(&id)
        .await
        .unwrap()
        .session
        .queued_messages;
    std::fs::remove_file(&path).unwrap();
    approve(&engine, &id, "hold").await;
    let failed = engine
        .until(&id, "drain refused before admission", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(failed.session.queued_messages, original);
    assert_eq!(users(&failed), ["First"]);
    assert_eq!(submitted_texts(&engine), ["First"]);
    std::fs::write(&path, b"attachment").unwrap();
    run::<SessionsQueueResume>(&engine, "resume", &id, json!({}))
        .await
        .unwrap();
    let done = engine
        .until(&id, "retry completed", |v| idle(v) && users(v).len() == 3)
        .await;
    assert_eq!(users(&done), ["First", CONTINUE, "Queued"]);
    assert_eq!(user_ids(&done).last(), Some(&drain_id(&id, "queued")));
    assert_eq!(submitted_texts(&engine), ["First", CONTINUE, "Queued"]);
    assert!(queued(&done).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_paused_queue_resumes_with_a_continue_and_then_sends_its_head() {
    let fixture = Fixture::new().await;
    let mut paused = fixture.session("s1", vec![user("u0", "Earlier"), assistant("a0", "Done")]);
    paused.session.queued_messages = vec![QueuedMessage {
        id: "queued".to_owned(),
        text: "Queued request".to_owned(),
        ..QueuedMessage::default()
    }];
    paused.session.queue_status = Some(QueueStatus::Paused);
    fixture
        .save(
            &paused,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    run::<SessionsQueueResume>(&engine, "resume", "s1", json!({}))
        .await
        .unwrap();
    let resumed = engine.until("s1", "the Continue", awaits_approval).await;
    assert_eq!(queued(&resumed), ["Queued request"]);
    assert_eq!(resumed.session.queue_status, Some(QueueStatus::Resuming));
    assert_eq!(submitted_texts(&engine), [CONTINUE]);
    approve(&engine, "s1", "hold").await;
    let done = engine
        .until("s1", "the queued turn", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    assert!(queued(&done).is_empty());
    assert_eq!(submitted_texts(&engine), [CONTINUE, "Queued request"]);
    assert_eq!(
        refused(run::<SessionsQueueResume>(&engine, "again", "s1", json!({})).await),
        (ErrorCode::Busy, Some("queue_not_paused".to_owned()))
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_pauses_the_queue_until_it_is_resumed() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Interrupt,
        settle(TurnOutcome::Cancelled),
        submit(),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    run::<SessionsQueue>(&engine, "second", &id, json!({ "text": "Second" }))
        .await
        .unwrap();
    let cancel = json!({ "runId": running.run_id.unwrap() });
    run::<SessionsCancel>(&engine, "stop", &id, cancel)
        .await
        .unwrap();
    let stopped = engine
        .until(&id, "the stop", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(&stopped), ["Second"]);
    assert_eq!(submitted_texts(&engine), ["First"]);
    run::<SessionsQueueResume>(&engine, "resume", &id, json!({}))
        .await
        .unwrap();
    let done = engine
        .until(&id, "the resumed queue", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    assert!(queued(&done).is_empty());
    assert_eq!(submitted_texts(&engine), ["First", CONTINUE, "Second"]);
    engine.stop().await;
}

#[tokio::test]
async fn the_queue_drains_after_a_failed_turn() {
    let failed = TurnOutcome::Failed {
        message: "provider exited".to_owned(),
        auth_required: false,
        unavailable: None,
    };
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            settle(failed),
        ])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsQueue>(&engine, "second", &id, json!({ "text": "Second" }))
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    let done = engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert!(queued(&done).is_empty());
    assert!(texts(&done, "system").contains(&"provider exited".to_owned()));
    assert_eq!(submitted_texts(&engine), ["First", "Second"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_new_turn_clears_the_usage_limit_and_the_queue_drains_again() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        }),
        completed(),
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let limited = engine
        .until(&id, "the limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(limited.session.usage_limit, Some(UsageLimit::default()));
    engine.send(&id, "continue", "continue").await.unwrap();
    assert_eq!(
        engine.fixture.find(&id).await.unwrap().session.usage_limit,
        None
    );
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsQueue>(&engine, "queued", &id, json!({ "text": "Queued" }))
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    assert_eq!(submitted_texts(&engine), ["First", "continue", "Queued"]);
    engine.stop().await;
}

#[tokio::test]
async fn dismissing_a_usage_limit_sends_the_queue() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        emit(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        }),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsQueue>(&engine, "queued", &id, json!({ "text": "Queued" }))
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let update = |command: &'static str, params: Value| {
        run::<SessionsUsageLimitUpdate>(&engine, command, &id, params)
    };
    update("reset", json!({ "resetsAt": 1_900_000_000_000_i64 }))
        .await
        .unwrap();
    update("auto", json!({ "resumeAtReset": true }))
        .await
        .unwrap();
    let limited = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        limited.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(1_900_000_000_000),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    assert_eq!(queued(&limited), ["Queued"]);
    assert_eq!(submitted_texts(&engine), ["First"]);
    update("dismiss", json!({ "dismiss": true })).await.unwrap();
    let done = engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(done.session.usage_limit, None);
    assert_eq!(submitted_texts(&engine), ["First", "Queued"]);
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_after_a_drain_is_admitted_never_sends_it_again() {
    const AFTER_ADMIT: &str = "sessions.queue.after_admit";
    let mut flow = Flow::with_env(
        &[
            "sessions/queue_restart.jsonl",
            "sessions/queue_restart_requeued.jsonl",
        ],
        &[("MINICODE_TEST_PAUSE", AFTER_ADMIT)],
    );
    let pause = flow.daemon.sandbox().root().join("pause");
    let session = {
        let client = flow.daemon.connect().await;
        queue_follow_ups_over(&client).await;
        let project = flow.open_project(&client).await;
        let session = create(&client, "create-1", &project).await;
        let mut follower = Follower::new(&client, &session).await;
        send(&client, "send-1", &session, "Count").await.unwrap();
        let waiting = follower
            .until("the permission request", awaits_approval)
            .await
            .clone();
        let second = json!({ "sessionId": session, "text": "Then count back" });
        command::<SessionsQueue>(&client, "queued", second)
            .await
            .unwrap();
        let approval = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
            "requestId": pending_approval(&waiting).unwrap(), "decision": "allow" });
        command::<SessionsApprove>(&client, "approve-1", approval)
            .await
            .unwrap();
        session
    };
    crate::support::daemon::wait_for_file(&pause.join(format!("{AFTER_ADMIT}.reached")));
    flow.daemon.kill9();
    std::fs::write(pause.join(format!("{AFTER_ADMIT}.release")), b"").unwrap();
    flow.daemon.restart();

    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    let done = follower
        .until("the requeued turn", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("2, 1.")
        })
        .await;
    assert_eq!(users(done), ["Count", "Then count back"]);
    let first_drain = drain_id(&session, "queued");
    assert_eq!(user_ids(done)[1], drain_id(&session, &first_drain));
    assert!(queued(done).is_empty());
    assert_eq!(done.status, SessionStatus::Idle);
    assert_eq!(user_texts(&flow.fake.log()), ["Count", "Then count back"]);
}
