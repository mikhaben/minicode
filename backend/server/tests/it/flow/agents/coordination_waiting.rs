use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn pause_stop_claims_references_bound_during_shutdown_in_the_drop_reply() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
            "agents/steer-child-claude.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.stop_before_shutdown",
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
    let mut ids = Vec::new();
    for request in ["a", "b"] {
        let started = cli_ok(
            &flow,
            &captain,
            "sessions.start",
            json!({"prompt":"Work"}),
            Some(request),
        )
        .await;
        let id = started["sessionId"].as_str().unwrap();
        Follower::new(&client, id)
            .await
            .until("older task running", |v| {
                super::super::texts(v, "assistant") == ["Working"]
            })
            .await;
        ids.push(id.to_owned());
    }
    let (a, b) = (&ids[0], &ids[1]);
    let held = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":b,"mode":"queue","after":[a],"prompt":"Follow up"}),
        Some("waiting"),
    )
    .await;
    let stop = json!({"sessionId":b});
    let add = async {
        let path = flow
            .daemon
            .sandbox()
            .root()
            .join("pause/agents.stop_before_shutdown.reached");
        tokio::task::spawn_blocking(move || wait_for_file(&path))
            .await
            .unwrap();
        let dependent = cli_ok(
            &flow,
            &captain,
            "sessions.start",
            json!({"after":[b],"prompt":"Deliver"}),
            Some("late"),
        )
        .await;
        release(&flow, "agents.stop_before_shutdown");
        dependent
    };
    let (result, dependent) = tokio::join!(
        cli_ok(&flow, &captain, "sessions.stop", stop.clone(), Some("stop")),
        add
    );
    assert_eq!(result["dropped"], json!([held["deliveryId"]]));
    assert_eq!(
        result["blocked"],
        json!([{"sessionId":dependent["sessionId"],"deliveryId":dependent["deliveryId"],"prerequisite":b}])
    );
    assert_eq!(
        cli_ok(&flow, &captain, "sessions.stop", stop.clone(), Some("stop")).await,
        result
    );
    let later = cli_ok(&flow, &captain, "sessions.stop", stop, Some("later")).await;
    assert!(later.get("blocked").is_none());
    release(&flow, "agents.parent_turn");
}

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
    let path = flow.daemon.sandbox().root().join("task.txt");
    std::fs::write(&path, "x".repeat(200_000)).unwrap();
    let (reply, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "start",
            "--prompt-file",
            path.to_str().unwrap(),
            "--after",
            &json!([a]).to_string(),
            "--request-id",
            "pending",
        ],
    )
    .await;
    assert!(ok, "{reply}");
    let waiting = &reply["result"];
    let b = waiting["sessionId"].as_str().unwrap();
    std::fs::write(&path, "y".repeat(230_000)).unwrap();
    let (limited, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "start",
            "--prompt-file",
            path.to_str().unwrap(),
            "--workspace-mode",
            "worktree",
            "--after",
            &json!([a, b]).to_string(),
            "--request-id",
            "too-big",
        ],
    )
    .await;
    assert!(!ok && limited["code"] == "limit", "{limited}");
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
        agent_blocks(running)[0]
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
    let tasks = agent_blocks(done);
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

#[tokio::test(flavor = "multi_thread")]
async fn opposite_requests_bind_to_existing_work_and_run_once_each() {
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
    let mut ids = Vec::new();
    for request in ["a", "b"] {
        let start = cli_ok(
            &flow,
            &captain,
            "sessions.start",
            json!({"prompt":"Review"}),
            Some(request),
        )
        .await;
        ids.push(start["sessionId"].as_str().unwrap().to_owned());
    }
    let (a, b) = (&ids[0], &ids[1]);
    let (next_a, next_b) = tokio::join!(
        cli_ok(
            &flow,
            &captain,
            "sessions.send",
            json!({"to":a,"mode":"queue","after":[b],"prompt":"Follow up A"}),
            Some("next-a")
        ),
        cli_ok(
            &flow,
            &captain,
            "sessions.send",
            json!({"to":b,"mode":"queue","after":[a],"prompt":"Follow up B"}),
            Some("next-b")
        )
    );
    assert_eq!(next_a["after"], json!([b]));
    assert_eq!(next_b["after"], json!([a]));
    release(&flow, "agents.leaf_work");
    for (id, next) in [(a, next_a), (b, next_b)] {
        let mut feed = Follower::new(&client, id).await;
        let done = feed
            .until("opposite assignment completed", |v| {
                idle(v)
                    && super::super::texts(v, "assistant")
                        == ["Review complete", "Follow-up complete"]
            })
            .await;
        let inputs = agent_blocks(done);
        assert_eq!(inputs.len(), 2);
        assert_eq!(
            inputs[1]
                .agent_messages
                .last()
                .unwrap()
                .delivery_id
                .as_deref(),
            next["deliveryId"].as_str()
        );
    }
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_prerequisite_then_dropping_the_middle_reports_each_blocker_once() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn")],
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
        json!({"prompt":"Work"}),
        Some("first"),
    )
    .await;
    let a = first["sessionId"].as_str().unwrap();
    Follower::new(&client, a)
        .await
        .until("first working", |v| {
            super::super::texts(v, "assistant") == ["Working"]
        })
        .await;
    let middle = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Verify","after":[a]}),
        Some("middle"),
    )
    .await;
    let b = middle["sessionId"].as_str().unwrap();
    let last = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Deliver","after":[b]}),
        Some("last"),
    )
    .await;
    for (source, next, request) in [(a, &middle, "stop"), (b, &last, "drop")] {
        let input = json!({"sessionId":source});
        let result = cli_ok(
            &flow,
            &captain,
            "sessions.stop",
            input.clone(),
            Some(request),
        )
        .await;
        assert_eq!(
            result["blocked"],
            json!([{"sessionId":next["sessionId"],"deliveryId":next["deliveryId"],"prerequisite":source}])
        );
        if source == b {
            assert_eq!(result["dropped"], json!([middle["deliveryId"]]));
        }
        assert_eq!(
            result,
            cli_ok(&flow, &captain, "sessions.stop", input, Some(request)).await
        );
    }
    let refusal = cli_refused(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Try again","after":[a]}),
        Some("new"),
        "blocked",
    )
    .await;
    assert_eq!(refusal["data"]["reason"], "prerequisite_failed");
    release(&flow, "agents.parent_turn");
    let mut caller = Follower::new(&client, &parent).await;
    let done = caller.until("caller done", idle).await;
    assert!(agent_blocks(done).is_empty());
    assert_eq!(flow.fake.starts().len(), 2);
}
