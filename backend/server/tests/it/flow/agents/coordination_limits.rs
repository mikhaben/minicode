use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn rendered_limit_refuses_one_escaped_question_before_it_is_stored() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "go", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Inspect"}),
        Some("task"),
    )
    .await;
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    let path = flow.daemon.sandbox().root().join("question.txt");
    std::fs::write(&path, "<minicode".repeat(25_000)).unwrap();
    let (reply, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "ask",
            "--to",
            "parent",
            "--prompt-file",
            path.to_str().unwrap(),
            "--request-id",
            "oversize",
        ],
    )
    .await;
    assert!(!ok && reply["code"] == "limit", "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("report_chars=256000, asked for")
    );
    let detail = cli_ok(&flow, &leaf, "whoami", json!({}), None).await;
    assert_eq!(detail["coordination"]["openQuestions"], json!([]));
    release(&flow, "agents.leaf_work");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_legacy_oversized_envelope_is_paged_from_the_recipients_turn() {
    let flow = Flow::with_fake(
        Fake::claude(&["agents/coordination-leaf.jsonl"]).with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let child = create(&client, "child", &project).await;
    let body = format!("{}END OF ORIGINAL", "<minicode".repeat(25_000));
    let legacy = json!([{"version":1,"kind":"notice","from":child,"to":parent,"body":body,"deliveryId":"legacy","policy":"passive"}]);
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute("INSERT INTO agent_creations(session_id,creator_id,creator_harness,parent_id,kind,depth,may_orchestrate,reports_at_creation) VALUES (?1,?2,'claude',?2,'attached',1,0,1)",[&child,&parent]).unwrap();
        db.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route) VALUES('legacy',?1,?2,'notice',?3,'pending','passive','watch')",rusqlite::params![parent,child,legacy.to_string()]).unwrap();
    }
    send(&client, "consume", &parent, "Inspect").await.unwrap();
    reached(&flow, "agents.leaf_work");
    let env = flow.fake.starts()[0].env.clone();
    let mut feed = Follower::new(&client, &parent).await;
    feed.until("recipient accepted the report", |value| {
        agent_blocks(value).iter().any(|u| {
            u.accepted_at.is_some()
                && u.text.contains("sessions read --sessionId")
                && u.agent_messages[0].body == body
        })
    })
    .await;
    let first = cli_ok(
        &flow,
        &env,
        "sessions.read",
        json!({"sessionId":parent,"deliveryId":"legacy","maxChars":200}),
        None,
    )
    .await;
    let len = first["totalChars"].as_u64().unwrap();
    assert!(len > 256000);
    assert_eq!(first["nextOffset"], 200);
    let last = cli_ok(
        &flow,
        &env,
        "sessions.read",
        json!({"sessionId":parent,"deliveryId":"legacy","offset":len-200,"maxChars":200}),
        None,
    )
    .await;
    assert!(
        last["text"].as_str().unwrap().contains("END OF ORIGINAL") && last["nextOffset"].is_null()
    );
    release(&flow, "agents.leaf_work");
}
