use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn release_keeps_the_waiting_delivery_and_rejects_an_oversized_combination() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    let a = first["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let waiting = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"x".repeat(200_000),"after":[a]}),
        Some("pending"),
    )
    .await;
    let b = waiting["sessionId"].as_str().unwrap();
    let limited = cli_refused(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"y".repeat(230_000),"workspaceMode":"worktree","after":[a,b]}),
        Some("too-big"),
        "limit",
    )
    .await;
    assert!(limited.to_string().contains("report_chars=256000"));
    let refusal = cli_refused(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":b,"prompt":"z".repeat(100_000),"after":[]}),
        Some("overflow"),
        "limit",
    )
    .await;
    assert!(refusal.to_string().contains("report_chars=256000"));
    let held = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id":waiting["deliveryId"]}),
        None,
    )
    .await;
    assert_eq!(held["deliveryState"], "held");
    let released = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"sessionId":b,"prompt":"Proceed without review","after":[]}),
        Some("release"),
    )
    .await;
    assert_eq!(released["deliveryId"], waiting["deliveryId"]);
    let mut follower = Follower::new(&client, b).await;
    let running = follower
        .until("released", |v| {
            v.session.busy && !agent_blocks(v).is_empty()
        })
        .await;
    assert!(
        agent_blocks(&running)[0]
            .text
            .contains("Proceed without review\n\nxxxx")
    );
    release(&flow, "agents.leaf_work");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_worker_starts_itself_once_with_the_bound_result_before_its_task() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    let a = first["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let input = json!({"prompt":"Check that review","after":[a]});
    let next = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        input.clone(),
        Some("verify"),
    )
    .await;
    assert_eq!(next["workState"], "queued");
    assert_eq!(next["workReason"], "waiting_for_prerequisites");
    assert_eq!(
        next,
        cli_ok(&flow, &captain, "sessions.start", input, Some("verify")).await
    );
    let b = next["sessionId"].as_str().unwrap();
    let detail = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId":b}),
        None,
    )
    .await;
    assert_eq!(detail["workReason"], "waiting_for_prerequisites");
    assert_eq!(detail["after"], json!([a]));
    assert_eq!(flow.fake.starts().len(), 2);
    let duplicate = cli_refused(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":b,"mode":"queue","after":[a],"prompt":"Duplicate"}),
        None,
        "busy",
    )
    .await;
    assert_eq!(duplicate["data"]["reason"], "assignment_waiting");
    let mut follower = Follower::new(&client, b).await;
    release(&flow, "agents.leaf_work");
    let done = follower
        .until("dependent finished", |v| {
            idle(v) && super::super::texts(v, "assistant") == ["Review complete"]
        })
        .await;
    let tasks = agent_blocks(&done);
    assert_eq!(tasks.len(), 1);
    let text = &tasks[0].text;
    assert!(text.find("Review complete").unwrap() < text.find("Check that review").unwrap());
    assert_eq!(
        tasks[0]
            .agent_messages
            .last()
            .unwrap()
            .delivery_id
            .as_deref(),
        next["deliveryId"].as_str()
    );
    assert_eq!(flow.fake.starts().len(), 3);
    release(&flow, "agents.parent_turn");
}
