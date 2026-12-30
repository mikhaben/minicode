use super::*;

#[tokio::test]
async fn a_childs_turn_the_user_stopped_waits_for_its_parents_next_turn() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Interrupt,
            cancelled(),
            submit(),
            delta("Built"),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(SessionsCancel::NAME, "stop", json!({ "sessionId": child }))
        .await
        .unwrap();
    engine
        .until(&child, "child stopped", |value| !value.session.busy)
        .await;
    assert_eq!(
        engine
            .fixture
            .rows("SELECT policy, state FROM agent_batches WHERE kind = 'outcome'")
            .await,
        [[Some("passive".to_owned()), Some("pending".to_owned())]]
    );
    let idle = engine.fixture.find(&parent).await.unwrap();
    assert!(!idle.session.busy && received(&idle).is_empty());
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        1,
        "the stop woke the parent"
    );

    task(&engine, &parent, &child, "again", "Build it again").await;
    let woke = engine
        .until(&parent, "the parent's turn over both reports", |value| {
            !value.session.busy && received(value).len() == 2
        })
        .await;
    let [stopped, done] = &received(&woke)[..] else {
        panic!("{woke:?}")
    };
    assert_eq!(
        (stopped.request_id.as_deref(), stopped.status),
        (
            Some("build"),
            Some(minicode_protocol::sessions::AgentMessageStatus::Stopped)
        )
    );
    assert_eq!(
        stopped.stopped_by,
        Some(minicode_protocol::sessions::Actor::user())
    );
    assert!(
        stopped
            .body
            .starts_with(&format!("The user stopped session {child}'s turn.")),
        "{}",
        stopped.body
    );
    assert_eq!(done.request_id.as_deref(), Some("again"));
    assert!(done.body.contains("Built"));
    assert_eq!(submits(&engine.harness.calls()).len(), 3);
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_without_a_grant_is_the_users() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    assert!(
        engine
            .core()
            .stop_session(&SessionId(child.clone()))
            .await
            .unwrap()
    );
    assert_eq!(
        engine
            .fixture
            .rows(
                "SELECT policy, state, json_extract(messages, '$[0].stoppedBy.kind'),
                    json_extract(messages, '$[0].body') FROM agent_batches WHERE kind = 'outcome'"
            )
            .await,
        [[
            Some("passive".to_owned()),
            Some("pending".to_owned()),
            Some("user".to_owned()),
            Some(format!("The user stopped session {child}'s turn.")),
        ]]
    );
    let idle = engine.fixture.find(&parent).await.unwrap();
    assert!(!idle.session.busy && received(&idle).is_empty());
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_passive_report_waiting_at_a_restart_reaches_the_parent_once() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let first = engine(harness).await;
    let parent = first.create("create-parent").await;
    let child = child(&first, &parent, "create-child").await;
    task(&first, &parent, &child, "build", "Build it").await;
    first
        .until(&child, "child running", |value| value.session.busy)
        .await;
    first
        .command(SessionsCancel::NAME, "stop", json!({ "sessionId": child }))
        .await
        .unwrap();
    first
        .until(&child, "child stopped", |value| !value.session.busy)
        .await;
    let fixture = first.stop().await;
    let outcome = "SELECT policy, state FROM agent_batches WHERE kind = 'outcome'";
    assert_eq!(
        fixture.rows(outcome).await,
        [[Some("passive".to_owned()), Some("pending".to_owned())]]
    );

    let again = engine_on(
        fixture,
        ScriptedHarness::new(Vec::new()).then(vec![submit(), completed(), submit(), completed()]),
    )
    .await;
    let booted = again.fixture.find(&parent).await.unwrap();
    assert!(!booted.session.busy && received(&booted).is_empty());
    assert!(
        submits(&again.harness.calls()).is_empty(),
        "the boot woke the parent"
    );
    again.send(&parent, "parent-turn", "Go").await.unwrap();
    again
        .until(&parent, "the report rode the parent's turn", |value| {
            !value.session.busy && received(value).len() == 1
        })
        .await;
    again.send(&parent, "parent-again", "Again").await.unwrap();
    let after = again
        .until(&parent, "the parent's second turn", |value| {
            !value.session.busy && submits(&again.harness.calls()).len() == 2
        })
        .await;
    let delivered: Vec<_> = received(&after)
        .iter()
        .map(|message| (message.kind, message.request_id.clone()))
        .collect();
    assert_eq!(
        delivered,
        [(AgentMessageKind::Outcome, Some("build".to_owned()))]
    );
    assert_eq!(
        again.fixture.rows(outcome).await,
        [[Some("passive".to_owned()), Some("accepted".to_owned())]]
    );
    again.stop().await;
}
