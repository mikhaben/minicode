use super::*;

#[tokio::test]
async fn a_steer_reaches_the_running_turn_once() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        steer_taken(),
        steer_taken(),
        ScriptStep::Respond,
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Initial").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    assert_eq!(
        refused(engine.send(&id, "busy", "Not now").await),
        (ErrorCode::Busy, Some("session_running".to_owned()))
    );
    let mention = json!({ "text": "Read @src/file.ts and @note/decision" });
    let receipt = run::<SessionsSteer>(&engine, "mention", &id, mention.clone())
        .await
        .unwrap();
    assert_eq!(
        run::<SessionsSteer>(&engine, "mention", &id, mention)
            .await
            .unwrap(),
        receipt
    );
    let calls = engine
        .calls_until("the steer", |calls| steers(calls).len() == 1)
        .await;
    assert_eq!(
        steers(&calls)[0].text,
        "Read @src/file.ts and @note/decision"
    );
    let steered = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        users(&steered),
        ["Initial", "Read @src/file.ts and @note/decision"]
    );

    let follow_up = json!({ "text": "Steered follow-up" });
    run::<SessionsQueue>(&engine, "followup", &id, follow_up)
        .await
        .unwrap();
    let calls = engine
        .calls_until("the queued follow-up's steer", |calls| {
            steers(calls).len() == 2
        })
        .await;
    assert_eq!(steers(&calls)[1].text, "Steered follow-up");
    let value = engine.fixture.find(&id).await.unwrap();
    assert!(queued(&value).is_empty());
    assert_eq!(user_ids(&value)[2], drain_id(&id, "followup"));
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the turn", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    assert_eq!(submitted_texts(&engine), ["Initial"]);
    engine.stop().await;
}

async fn sent_as_the_next_turn(engine: &Engine, id: &str, steer_id: &str, text: &str) {
    let resent = drain_id(id, steer_id);
    let done = engine
        .until(id, "the steer's turn", |value| {
            idle(value) && user_ids(value).last() == Some(&resent)
        })
        .await;
    assert_eq!(users(&done), ["First", text]);
    assert!(queued(&done).is_empty());
    assert!(
        texts(&done, "system").is_empty(),
        "{:?}",
        texts(&done, "system")
    );
    assert_eq!(submitted_texts(engine), ["First", text]);
}

#[tokio::test]
async fn a_steer_the_harness_never_received_goes_as_the_next_turn() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let gate = harness.gate_submits();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsSteer>(&engine, "late", &id, json!({ "text": "Also this" }))
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .calls_until("the steer's turn", |calls| submits(calls).len() == 2)
        .await;
    gate.release();
    sent_as_the_next_turn(&engine, &id, "late", "Also this").await;
    assert!(steers(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_steer_refused_after_its_turn_ended_goes_as_the_next_turn() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        ScriptStep::Steer(Admission::rejected("no running turn to steer")),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsSteer>(&engine, "late", &id, json!({ "text": "Also this" }))
        .await
        .unwrap();
    engine
        .calls_until("the steer with the harness", |calls| {
            steers(calls).len() == 1
        })
        .await;
    approve(&engine, &id, "hold").await;
    sent_as_the_next_turn(&engine, &id, "late", "Also this").await;
    engine.stop().await;
}

#[tokio::test]
async fn a_steer_whose_late_reply_is_uncertain_is_not_sent_as_a_new_turn() {
    for connection_lost in [false, true] {
        let reply = Gate::default();
        let mut script = vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            completed(),
            ScriptStep::Wait(reply.clone()),
        ];
        script.push(if connection_lost {
            ScriptStep::Exit {
                code: Some(1),
                signal: None,
            }
        } else {
            ScriptStep::Steer(Admission::Unknown {
                reason: "steer reply timed out".to_owned(),
            })
        });
        let engine = Engine::start(ScriptedHarness::new(script)).await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        engine.until(&id, "approval", awaits_approval).await;
        run::<SessionsSteer>(&engine, "late", &id, json!({"text":"Also this"}))
            .await
            .unwrap();
        engine
            .calls_until("steer handed over", |calls| steers(calls).len() == 1)
            .await;
        approve(&engine, &id, "hold").await;
        engine
            .until(&id, "turn settled before the steer reply", idle)
            .await;
        reply.release();
        let done = engine
            .until(&id, "uncertain delivery notice", |v| {
                texts(v, "system").iter().any(|s| s.contains("uncertain"))
            })
            .await;
        assert!(idle(&done));
        assert_eq!(users(&done), ["First", "Also this"]);
        assert!(queued(&done).is_empty());
        assert_eq!(submitted_texts(&engine), ["First"]);
        assert_eq!(steers(&engine.harness.calls()).len(), 1);
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_steer_refused_mid_turn_goes_as_the_next_turn() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Steer(Admission::rejected("the steer can't be read")),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    run::<SessionsSteer>(&engine, "late", &id, json!({ "text": "Also this" }))
        .await
        .unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    approve(&engine, &id, "hold").await;
    sent_as_the_next_turn(&engine, &id, "late", "Also this").await;
    assert_eq!(steers(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_harness_without_steers_refuses_them_and_sends_the_queue_after_the_turn() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.steer = false;
    let engine = Engine::start(harness.with_descriptor(descriptor)).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    assert_eq!(
        refused(run::<SessionsSteer>(&engine, "no", &id, json!({ "text": "No" })).await),
        (ErrorCode::Unsupported, Some("steer_unsupported".to_owned()))
    );
    run::<SessionsQueue>(&engine, "later", &id, json!({ "text": "Later" }))
        .await
        .unwrap();
    assert_eq!(queued(&engine.fixture.find(&id).await.unwrap()), ["Later"]);
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert!(steers(&engine.harness.calls()).is_empty());
    assert_eq!(submitted_texts(&engine), ["First", "Later"]);
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_is_steered_once() {
    let flow = Flow::start(&["sessions/queue_promote.jsonl"]);
    let client = flow.daemon.connect().await;
    queue_follow_ups_over(&client).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    follower
        .until("the reply to stream", |value| {
            texts(value, "assistant") == ["Working on it"]
        })
        .await;
    let correct = json!({ "sessionId": session, "text": "Correct this" });
    command::<SessionsQueue>(&client, "queued", correct)
        .await
        .unwrap();
    let hold = json!({ "sessionId": session, "queueId": "queued" });
    command::<SessionsQueueHold>(&client, "hold", hold)
        .await
        .unwrap();
    let promote = json!({ "sessionId": session, "queueId": "queued" });
    let receipt = command::<SessionsQueueSteer>(&client, "promote", promote.clone())
        .await
        .unwrap();
    assert_eq!(
        command::<SessionsQueueSteer>(&client, "promote", promote.clone())
            .await
            .unwrap(),
        receipt
    );
    let done = follower
        .until("the steered turn", |value| {
            idle(value) && texts(value, "assistant").contains(&"Corrected.".to_owned())
        })
        .await;
    assert!(queued(done).is_empty());
    assert_eq!(done.session.editing_queued_message_id, None);
    assert_eq!(
        users(done)
            .iter()
            .filter(|text| *text == "Correct this")
            .count(),
        1
    );
    let steered: Vec<Value> = stdin(&flow.fake.log())
        .into_iter()
        .filter(|line| line["priority"] == "now")
        .collect();
    assert_eq!(steered.len(), 1, "{steered:#?}");
    let missing = command::<SessionsQueueSteer>(&client, "missing", promote).await;
    assert_eq!(code_of(missing), ErrorCode::NotFound);
}
