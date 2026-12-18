use super::*;

#[tokio::test]
async fn a_queued_message_keeps_its_devices_follow_up() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Initial").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let queued_by_device = json!({ "text": "After the turn", "followUp": "queue" });
    run::<SessionsQueue>(&engine, "device", &id, queued_by_device)
        .await
        .unwrap();
    let waiting = engine.fixture.find(&id).await.unwrap();
    assert_eq!(queued(&waiting), ["After the turn"]);
    assert_eq!(
        waiting.session.queued_messages[0].follow_up,
        Some(FollowUpBehavior::Queue)
    );
    assert!(steers(&engine.harness.calls()).is_empty());

    approve(&engine, &id, "hold").await;
    let done = engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(submitted_texts(&engine), ["Initial", "After the turn"]);
    assert_eq!(user_ids(&done)[1], drain_id(&id, "device"));
    assert!(steers(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_sent_follow_up_overrides_the_machine_setting() {
    let harness = ScriptedHarness::new(vec![submit(), ask_approval("hold")]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let sent = json!({ "text": "Initial", "followUp": "queue" });
    run::<SessionsSend>(&engine, "initial", &id, sent)
        .await
        .unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let key = id.clone();
    let stored: Option<String> = engine
        .fixture
        .store
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT turn_requeue FROM sessions WHERE id = ?1",
                [key],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    let form: QueuedMessage =
        serde_json::from_str(&stored.expect("the turn's queued form")).expect("a queued message");
    assert_eq!(form.text, "Initial");
    assert_eq!(form.follow_up, Some(FollowUpBehavior::Queue));
    engine.stop().await;
}

#[tokio::test]
async fn a_drained_message_keeps_its_follow_up_for_a_requeue() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        ask_approval("hold-drained"),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Initial").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let queued_by_device = json!({ "text": "After the turn", "followUp": "queue" });
    run::<SessionsQueue>(&engine, "device", &id, queued_by_device)
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the drained turn's approval", |value| {
            users(value).len() == 2 && awaits_approval(value)
        })
        .await;
    let key = id.clone();
    let stored: Option<String> = engine
        .fixture
        .store
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT turn_requeue FROM sessions WHERE id = ?1",
                [key],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    let form: QueuedMessage =
        serde_json::from_str(&stored.expect("the turn's queued form")).expect("a queued message");
    assert_eq!(form.text, "After the turn");
    assert_eq!(form.follow_up, Some(FollowUpBehavior::Queue));
    engine.stop().await;
}

#[tokio::test]
async fn background_work_leaves_a_queued_follow_up_for_the_next_turn() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::BackgroundUpdated {
            tasks: vec!["npm run dev".to_owned()],
            agents: 0,
        }),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine
        .send(&id, "first", "Start the dev server")
        .await
        .unwrap();
    engine
        .until(&id, "the background work", |value| {
            !value.session.background_tasks.is_empty()
        })
        .await;
    let follow_up = json!({ "text": "Now check the page" });
    run::<SessionsQueue>(&engine, "followup", &id, follow_up)
        .await
        .unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    assert!(steers(&engine.harness.calls()).is_empty());
    assert_eq!(queued(&engine.fixture.find(&id).await.unwrap()).len(), 1);
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the follow-up as its own turn", |value| {
            idle(value) && queued(value).is_empty() && users(value).len() == 2
        })
        .await;
    assert!(steers(&engine.harness.calls()).is_empty());
    assert_eq!(
        submitted_texts(&engine),
        ["Start the dev server", "Now check the page"]
    );
    engine.stop().await;
}
