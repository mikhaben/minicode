use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn claude_never_written_steer_intent_is_released_when_opening_fails() {
    let flow = Flow::with_env(
        &[
            "sessions/queue_safe_open_fail.jsonl",
            "sessions/queue_after_open_fail.jsonl",
        ],
        &[("MINICODE_TEST_PAUSE", "claude.safe.open")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "First").await.unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.open.reached"));
    command::<SessionsQueue>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"steer"}),
    )
    .await
    .unwrap();
    let conn = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT json_extract(body, '$.queuedDeliveries[0].phase') FROM sessions WHERE id = ?1",
            [&session],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "waiting"
    );
    drop(conn);
    std::fs::write(pause.join("claude.safe.open.release"), b"").unwrap();
    let done = follower
        .until("unwritten queued input after opening failure", |v| {
            idle(v) && texts(v, "assistant") == ["Done"]
        })
        .await;
    assert!(queued(done).is_empty());
    assert_eq!(user_texts(&flow.fake.log()), ["Next"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_queue_waits_through_explicit_compaction_without_pausing_or_taking_custody() {
    let flow = Flow::with_env(
        &["sessions/queue_safe_compact.jsonl"],
        &[("MINICODE_TEST_PAUSE", "claude.safe.compact")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    command::<SessionsCompact>(&client, "compact", json!({"sessionId":session}))
        .await
        .unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.compact.reached"));
    command::<SessionsSend>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"steer"}),
    )
    .await
    .unwrap();
    let entry = json!({"sessionId":session,"queueId":"queued"});
    command::<SessionsQueueSteer>(&client, "promote", entry.clone())
        .await
        .unwrap();
    command::<SessionsQueueHold>(&client, "hold", entry.clone())
        .await
        .unwrap();
    let held = Follower::new(&client, &session).await.value;
    assert_eq!(held.session.queue_status, Some(QueueStatus::Active));
    assert_eq!(texts(&held, "user"), ["/compact"]);
    assert_eq!(user_texts(&flow.fake.log()), ["/compact"]);
    command::<SessionsQueueRelease>(&client, "release", entry)
        .await
        .unwrap();
    std::fs::write(pause.join("claude.safe.compact.release"), b"").unwrap();
    let done = follower
        .until("queued message after compaction", |v| {
            idle(v) && texts(v, "assistant") == ["Done"]
        })
        .await;
    assert!(queued(done).is_empty());
    assert_eq!(texts(done, "user"), ["/compact", "Next"]);
    assert_eq!(user_texts(&flow.fake.log()), ["/compact", "Next"]);
    assert!(
        stdin(&flow.fake.log())
            .iter()
            .all(|line| line["priority"].is_null())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_terminal_without_consumption_proof_is_visible_and_never_replayed() {
    let flow = Flow::start(&["sessions/queue_safe_uncertain.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "First").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    command::<SessionsQueue>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"steer"}),
    )
    .await
    .unwrap();
    let value = follower.until("visible delivery uncertainty", |v| v.session.queue_status == Some(QueueStatus::Paused) && v.session.blocks.iter().any(|b| matches!(&**b, Block::System(s) if s.text.contains("Delivery of a queued message is uncertain")))).await;
    assert!(value.session.busy);
    assert_eq!(queued(value), ["Next"]);
    assert_eq!(texts(value, "user"), ["First"]);
    assert!(
        command::<SessionsQueueSteer>(
            &client,
            "retry",
            json!({"sessionId":session,"queueId":"queued"})
        )
        .await
        .is_err()
    );
    assert_eq!(user_texts(&flow.fake.log()), ["First", "Next"]);
    assert!(
        stdin(&flow.fake.log())
            .iter()
            .all(|line| line["priority"] != "now"
                && line.pointer("/request/subtype") != Some(&json!("interrupt")))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_stop_keeps_unconsumed_input_queued_after_a_late_native_cancellation() {
    let flow = Flow::start(&["sessions/queue_safe_stop.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "First").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    command::<SessionsQueue>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"steer"}),
    )
    .await
    .unwrap();
    follower
        .until("native receipt", |v| {
            texts(v, "assistant").iter().any(|t| t.contains("Received"))
        })
        .await;
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":session}))
        .await
        .unwrap();
    let stopped = follower
        .until("paused stopped queue", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(stopped), ["Next"]);
    assert_eq!(texts(stopped, "user"), ["First"]);
    flow.fake.wait("native cancellation clears delivery custody after settlement", |_| {
        let conn = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        conn.query_row("SELECT coalesce(json_array_length(body, '$.queuedDeliveries'), 0) FROM sessions WHERE id = ?1", [&session], |row| row.get::<_, i64>(0)).unwrap() == 0
    }).await;
    command::<SessionsQueueHold>(
        &client,
        "hold",
        json!({"sessionId":session,"queueId":"queued"}),
    )
    .await
    .unwrap();
    assert!(
        stdin(&flow.fake.log())
            .iter()
            .all(|line| line["priority"] != "now")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_force_steer_stops_the_turn_and_sends_the_row_next() {
    let flow = Flow::start(&["sessions/queue_safe_stop.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "First").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    command::<SessionsQueue>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"steer"}),
    )
    .await
    .unwrap();
    follower
        .until("native receipt", |v| {
            texts(v, "assistant").iter().any(|t| t.contains("Received"))
        })
        .await;
    let force = json!({"sessionId":session,"queueId":"queued"});
    command::<SessionsQueueForceSteer>(&client, "force", force.clone())
        .await
        .unwrap();
    let again = command::<SessionsQueueForceSteer>(&client, "force-again", force).await;
    if again.is_err() {
        assert_eq!(code_of(again), ErrorCode::NotFound);
    }
    let next = follower
        .until("the forced row runs as the next turn", |v| {
            texts(v, "user") == ["First", "Next"]
        })
        .await;
    assert!(queued(next).is_empty());
    assert_ne!(next.session.queue_status, Some(QueueStatus::Paused));
    flow.fake
        .wait("the forced row reaches Claude as a turn", |log| {
            user_texts(log) == ["First", "Next"]
        })
        .await;
    let lines = stdin(&flow.fake.log());
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.pointer("/request/subtype") == Some(&json!("interrupt")))
            .count(),
        1
    );
    assert_eq!(lines.iter().filter(|l| l["priority"] == "next").count(), 1);
}

#[tokio::test]
async fn a_stop_after_a_force_steer_pauses_the_queue() {
    let settle_gate = Gate::default();
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Interrupt,
        ScriptStep::Wait(settle_gate.clone()),
        settle(TurnOutcome::Cancelled),
    ]))
    .await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    for key in ["second", "third"] {
        run::<SessionsQueue>(&engine, key, &id, json!({ "text": key }))
            .await
            .unwrap();
    }
    run::<SessionsQueueForceSteer>(&engine, "force", &id, json!({ "queueId": "third" }))
        .await
        .unwrap();
    let cancel = json!({ "runId": running.run_id.unwrap() });
    run::<SessionsCancel>(&engine, "stop", &id, cancel)
        .await
        .unwrap();
    settle_gate.release();
    let stopped = engine
        .until(&id, "the stop", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(&stopped), ["third", "second"]);
    assert_eq!(submitted_texts(&engine), ["First"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_force_steer_that_fails_to_save_stops_like_a_stop() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Interrupt,
        settle(TurnOutcome::Cancelled),
    ]))
    .await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    for key in ["second", "third"] {
        run::<SessionsQueue>(&engine, key, &id, json!({ "text": key }))
            .await
            .unwrap();
    }
    engine
        .fixture
        .sql(
            "CREATE TRIGGER fail_force BEFORE INSERT ON receipts WHEN NEW.command_id = 'force' \
             BEGIN SELECT RAISE(ABORT, 'storage unavailable'); END",
        )
        .await;
    let forced =
        run::<SessionsQueueForceSteer>(&engine, "force", &id, json!({ "queueId": "third" })).await;
    assert!(forced.is_err(), "{forced:?}");
    let stopped = engine
        .until(&id, "the stop", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(&stopped), ["second", "third"]);
    assert_eq!(submitted_texts(&engine), ["First"]);
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_queue_waits_for_the_request_to_settle() {
    queue_waits_for_settlement("claude", false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_explicit_steer_uses_the_same_noninterrupting_boundary() {
    safe_native_input(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_queue_does_not_abort_the_active_tool() {
    queue_waits_for_settlement("claude", true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_native_admission_does_not_pump_a_queue_entry() {
    queue_waits_for_settlement("claude", false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_safe_steer_does_not_abort_the_active_tool() {
    safe_native_input(true, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_queued_steer_uses_native_input() {
    safe_native_input(false, true).await;
}

async fn safe_native_input(steer: bool, tool: bool) {
    let flow = Flow::with_env(
        &[if tool {
            "sessions/queue_safe_tool.jsonl"
        } else {
            "sessions/queue_safe.jsonl"
        }],
        &[(
            "MINICODE_TEST_PAUSE",
            "claude.safe.consume,claude.safe.finish",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    follower
        .until("active output", |v| {
            texts(v, "assistant") == ["Working"]
                && (!tool
                    || v.session
                        .blocks
                        .iter()
                        .any(|b| matches!(&**b, Block::Tool(t) if t.call_id.as_deref() == Some("safe-tool"))))
        })
        .await;
    if steer {
        let params = json!({"sessionId":session,"text":"Next"});
        let receipt = command::<SessionsSteer>(&client, "queued", params.clone())
            .await
            .unwrap();
        assert_eq!(
            command::<SessionsSteer>(&client, "queued", params)
                .await
                .unwrap(),
            receipt
        );
    } else {
        command::<SessionsQueue>(
            &client,
            "queued",
            json!({"sessionId":session,"text":"Next","followUp":"steer"}),
        )
        .await
        .unwrap();
    }
    let received = follower
        .until("safe input before settlement", |v| {
            texts(v, "assistant")
                .iter()
                .any(|s| s.contains("Received safely"))
        })
        .await;
    assert!(received.session.busy);
    let original_run = received.run_id.clone();
    assert_eq!(queued(received), ["Next"], "writing is not consumption");
    assert_eq!(texts(received, "user"), ["First"]);
    let lines = stdin(&flow.fake.log());
    assert_eq!(lines.iter().filter(|l| l["priority"] == "next").count(), 1);
    assert!(lines.iter().all(|l| l["priority"] != "now"));
    assert!(
        lines
            .iter()
            .all(|l| l.pointer("/request/subtype") != Some(&json!("interrupt")))
    );
    assert_eq!(
        code_of(
            command::<SessionsQueueUpdate>(
                &client,
                "edit-pending",
                json!({"sessionId":session,"queueId":"queued","text":"Changed","attachments":[]})
            )
            .await
        ),
        ErrorCode::Busy
    );
    assert_eq!(
        code_of(
            command::<SessionsQueueHold>(
                &client,
                "hold-pending",
                json!({"sessionId":session,"queueId":"queued"})
            )
            .await
        ),
        ErrorCode::Busy
    );
    command::<SessionsQueue>(
        &client,
        "queued-after",
        json!({"sessionId":session,"text":"After","followUp":"steer"}),
    )
    .await
    .unwrap();
    flow.fake
        .wait("both inputs written without awaiting consumption", |log| {
            stdin(log)
                .iter()
                .filter(|line| line["priority"] == "next")
                .count()
                == 2
        })
        .await;
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.consume.reached"));
    std::fs::write(pause.join("claude.safe.consume.release"), b"").unwrap();
    let consumed = follower
        .until("consumption before overall settlement", |v| {
            texts(v, "assistant")
                .iter()
                .any(|s| s.contains("Both consumed"))
        })
        .await;
    assert!(consumed.session.busy);
    assert!(queued(consumed).is_empty());
    assert_eq!(texts(consumed, "user"), ["First", "Next", "After"]);
    let blocks = &consumed.session.blocks;
    let user = blocks
        .iter()
        .position(|b| matches!(&**b, Block::User(u) if u.text == "Next"))
        .unwrap();
    let before = blocks
        .iter()
        .position(|b| matches!(&**b, Block::Assistant(a) if a.text.contains("Received safely")))
        .unwrap();
    let after = blocks
        .iter()
        .position(|b| matches!(&**b, Block::Assistant(a) if a.text.contains("Consumed safely")))
        .unwrap();
    assert!(before < user && user < after);
    if steer {
        assert_eq!(blocks[user].id(), "queued");
    }
    if tool {
        assert!(blocks.iter().any(|b| matches!(&**b, Block::Tool(t) if t.call_id.as_deref() == Some("safe-tool") && t.status.as_deref() == Some("completed"))));
    }
    assert_eq!(consumed.run_id, original_run);
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.finish.reached"));
    std::fs::write(pause.join("claude.safe.finish.release"), b"").unwrap();
    let settled = follower
        .until("normal settlement after both consumed inputs", |v| {
            idle(v) && queued(v).is_empty()
        })
        .await;
    assert_eq!(settled.run_id, original_run);
    assert_eq!(user_texts(&flow.fake.log()), ["First", "Next", "After"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_steering_a_row_already_on_its_way_again_succeeds_without_a_second_write() {
    let flow = Flow::with_env(
        &["sessions/queue_safe_steer_again.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            "claude.safe.consume,claude.safe.finish",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "First").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    command::<SessionsQueue>(
        &client,
        "queued",
        json!({"sessionId":session,"text":"Next","followUp":"queue"}),
    )
    .await
    .unwrap();
    let steer = json!({"sessionId":session,"queueId":"queued"});
    command::<SessionsQueueSteer>(&client, "steer", steer.clone())
        .await
        .unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.consume.reached"));
    let waiting = Follower::new(&client, &session).await.value;
    assert_eq!(queued(&waiting), ["Next"], "writing is not consumption");
    command::<SessionsQueueSteer>(&client, "steer-again", steer)
        .await
        .unwrap();
    assert_eq!(
        code_of(
            command::<SessionsQueueUpdate>(
                &client,
                "edit-pending",
                json!({"sessionId":session,"queueId":"queued","text":"Changed","attachments":[]})
            )
            .await
        ),
        ErrorCode::Busy
    );
    std::fs::write(pause.join("claude.safe.consume.release"), b"").unwrap();
    let consumed = follower
        .until("consumed into the running turn", |v| {
            texts(v, "assistant")
                .iter()
                .any(|s| s.contains("Consumed safely"))
        })
        .await;
    assert!(consumed.session.busy);
    assert!(queued(consumed).is_empty());
    assert_eq!(texts(consumed, "user"), ["First", "Next"]);
    crate::support::daemon::wait_for_file(&pause.join("claude.safe.finish.reached"));
    std::fs::write(pause.join("claude.safe.finish.release"), b"").unwrap();
    follower.until("settled", idle).await;
    let lines = stdin(&flow.fake.log());
    assert_eq!(lines.iter().filter(|l| l["priority"] == "next").count(), 1);
    assert_eq!(user_texts(&flow.fake.log()), ["First", "Next"]);
}
