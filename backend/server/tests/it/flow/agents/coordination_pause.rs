use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn pause_stop_tree_returns_blockers_before_the_worker_finishes_stopping() {
    let (flow, _, captain, id) = running_child().await;
    let waiting = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Check","after":[id]}),
        Some("waiting"),
    )
    .await;
    let stop = json!({"sessionId":id,"agents":true});
    let result = cli_ok(&flow, &captain, "sessions.stop", stop.clone(), Some("stop")).await;
    reached(&flow, "sessions.before_interrupt");
    assert_eq!(
        result["blocked"],
        json!([{"sessionId":waiting["sessionId"],"deliveryId":waiting["deliveryId"],"prerequisite":id}])
    );
    assert_eq!(
        cli_ok(&flow, &captain, "sessions.stop", stop, Some("stop")).await,
        result
    );
    release(&flow, "sessions.before_interrupt");
    release(&flow, "agents.parent_turn");
}

async fn running_child() -> (Flow, String, BTreeMap<String, String>, String) {
    let flow = Flow::with_fake(
        Fake::claude(&["agents/parent-reports.jsonl", "agents/delayed-cancel.jsonl"])
            .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,sessions.before_interrupt",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "coordinate", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("first"),
    )
    .await;
    let id = first["sessionId"].as_str().unwrap().to_owned();
    Follower::new(&client, &id)
        .await
        .until("first running", |v| {
            super::super::texts(v, "assistant") == ["Working"]
        })
        .await;
    (flow, parent, captain, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_release_before_cancellation_drains_the_next_assignment_once() {
    let (flow, parent, captain, id) = running_child().await;
    let client = flow.daemon.connect().await;
    let second = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"mode":"queue","prompt":"Second assignment"}),
        Some("second"),
    )
    .await;
    let mut child = Follower::new(&client, &id).await;
    child
        .until("queued", |v| {
            v.session
                .queued_messages
                .iter()
                .any(|q| Some(q.id.as_str()) == second["queueId"].as_str())
        })
        .await;
    let held = cli_ok(&flow, &captain, "sessions.pause", json!({}), Some("hold")).await;
    assert_eq!(held["stopping"], json!([id]));
    reached(&flow, "sessions.before_interrupt");
    release(&flow, "agents.parent_turn");
    Follower::new(&client, &parent)
        .await
        .until("caller done", idle)
        .await;
    send(&client, "resume", &parent, "Resume").await.unwrap();
    assert!(
        snapshot(&client, &id).await.session.busy,
        "worker settled before release"
    );
    release(&flow, "sessions.before_interrupt");
    let ended = child
        .until("worker settled", |v| {
            idle(v) && v.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(
        agent_blocks(ended)
            .iter()
            .filter(|block| block
                .agent_messages
                .iter()
                .any(|m| m.request_id.as_deref() == Some("second")))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_after_child_creation_fences_the_first_assignment() {
    let flow = Flow::with_fake(
        Fake::claude(&["agents/parent-reports.jsonl"]).with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.start_after_create",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let pause = async {
        let created = flow
            .daemon
            .sandbox()
            .root()
            .join("pause/agents.start_after_create.reached");
        tokio::task::spawn_blocking(move || wait_for_file(&created))
            .await
            .unwrap();
        let held = cli_ok(&flow, &captain, "sessions.pause", json!({}), Some("hold")).await;
        release(&flow, "agents.start_after_create");
        held
    };
    let (refusal, held) = tokio::join!(
        cli_refused(
            &flow,
            &captain,
            "sessions.start",
            json!({"prompt":"Racing assignment"}),
            Some("race"),
            "busy"
        ),
        pause
    );
    assert_eq!(refusal["data"]["reason"], "tree_paused");
    let child = held["settled"][0].as_str().unwrap();
    assert!(refusal["error"].as_str().unwrap().contains(child));
    assert!(agent_blocks(&snapshot(&client, child).await).is_empty());
    assert_eq!(flow.fake.starts().len(), 1);
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_tree_keeps_its_assignment_and_stays_quiet_over_restart() {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
            "agents/coordination-restarted-parent.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "coordinate", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("first"),
    )
    .await;
    let id = first["sessionId"].as_str().unwrap();
    let mut child = Follower::new(&client, id).await;
    child
        .until("worker started", |v| {
            super::super::texts(v, "assistant") == ["Working"]
        })
        .await;
    let second = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"mode":"queue","prompt":"Second assignment"}),
        Some("second"),
    )
    .await;
    let queued = |v: &HostSession| {
        v.session
            .queued_messages
            .iter()
            .any(|q| Some(&*q.id) == second["queueId"].as_str())
    };
    child.until("second assignment queued", queued).await;
    let pause = cli_ok(&flow, &captain, "sessions.pause", json!({}), Some("hold")).await;
    assert_eq!(
        pause,
        json!({"sessionId":parent,"held":true,"settled":[],"stopping":[id]})
    );
    child
        .until("worker cancelled", |v| idle(v) && queued(v))
        .await;
    let again = cli_ok(
        &flow,
        &captain,
        "sessions.pause",
        json!({}),
        Some("hold-again"),
    )
    .await;
    assert_eq!(again["settled"], json!([id]));
    assert_eq!(again["stopping"], json!([]));
    for (action, input) in [
        ("sessions.start", json!({"prompt":"New"})),
        (
            "sessions.send",
            json!({"to":id,"mode":"queue","prompt":"New"}),
        ),
    ] {
        let refusal = cli_refused(&flow, &captain, action, input, None, "busy").await;
        assert_eq!(refusal["data"]["reason"], "tree_paused");
    }
    release(&flow, "agents.parent_turn");
    Follower::new(&client, &parent)
        .await
        .until("caller finishes", idle)
        .await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let held = snapshot(&client, id).await;
    assert!(idle(&held) && queued(&held));
    let caller = snapshot(&client, &parent).await;
    assert!(idle(&caller) && caller.session.queued_messages.is_empty());
    assert!(agent_blocks(&caller).is_empty());
    assert_eq!(flow.fake.starts().len(), 2);
    send(&client, "resume", &parent, "Resume").await.unwrap();
    let mut child = Follower::new(&client, id).await;
    let done = child
        .until("worker completed its queue", |v| idle(v) && !queued(v))
        .await;
    assert_eq!(
        agent_blocks(done)
            .iter()
            .filter(|b| b
                .agent_messages
                .iter()
                .any(|m| m.request_id.as_deref() == Some("second")))
            .count(),
        1
    );
}
