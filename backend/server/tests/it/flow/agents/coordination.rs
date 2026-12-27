use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn addressed_cli_findings_and_questions_stay_within_the_attachment() {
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
        Some("task"),
    )
    .await;
    let child = first["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    let (help, ok) = cli_args(&flow, &leaf, &["help", "sessions", "send"]).await;
    assert!(ok, "{help}");
    let fields = &help["result"]["fields"];
    println!("leaf help {}", help["result"]);
    let (parent_help, ok) = cli_args(&flow, &captain, &["help", "sessions", "send"]).await;
    assert!(
        ok && parent_help["result"]["fields"]["--mode"]
            .as_str()
            .unwrap()
            .contains("interrupt")
    );
    println!("parent help {}", parent_help["result"]);
    assert!(fields["--to"].as_str().unwrap().contains("parent"));
    assert!(fields.get("--sessionId").is_none());
    assert!(
        fields["--mode"]
            .as_str()
            .is_some_and(|text| text.contains("passive") && !text.contains("interrupt")),
        "{fields}"
    );
    assert!(fields.get("--no-start").is_none());
    assert!(parent_help["result"]["fields"].get("--no-start").is_none());
    cli_refused(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to":"parent","mode":"interrupt","prompt":"Stop"}),
        Some("no-stop"),
        "forbidden",
    )
    .await;
    let (refused, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            child,
            "--prompt",
            "Outside scope",
        ],
    )
    .await;
    assert!(!ok && refused["code"] == "forbidden", "{refused}");
    let (forged, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            child,
            "--mode",
            "queue",
            "--prompt",
            "Forged recipient",
        ],
    )
    .await;
    assert!(!ok && forged["code"] == "forbidden", "{forged}");
    let (removed_mode, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            "parent",
            "--mode",
            "info",
            "--prompt",
            "Removed mode",
        ],
    )
    .await;
    assert!(
        !ok && removed_mode["code"] == "invalid_input",
        "{removed_mode}"
    );
    let (ambiguous, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            "parent",
            "--sessionId",
            child,
            "--prompt",
            "Two targets",
        ],
    )
    .await;
    assert!(!ok && ambiguous["code"] == "invalid_input", "{ambiguous}");
    let (asked, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "ask",
            "--to",
            "parent",
            "--prompt",
            "Which branch?",
            "--request-id",
            "branch",
        ],
    )
    .await;
    assert!(ok && asked["result"]["sessionId"] == parent, "{asked}");
    let (urgent, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            "parent",
            "--prompt",
            "Review blocker",
            "--request-id",
            "blocker",
        ],
    )
    .await;
    assert!(ok && urgent["result"]["sessionId"] == parent, "{urgent}");
    let inspection = cli_ok(&flow, &leaf, "whoami", json!({}), None).await;
    assert_eq!(
        inspection["coordination"]["latestMaterialMessage"]["policy"],
        "wake"
    );
    release(&flow, "agents.leaf_work");
    let mut feed = Follower::new(&client, child).await;
    feed.until("reviewer settled", |v| {
        idle(v) && super::super::texts(v, "assistant") == ["Review complete"]
    })
    .await;
    let (removed, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "send",
            "--to",
            child,
            "--no-start",
            "--prompt",
            "The user chose main",
            "--request-id",
            "down",
        ],
    )
    .await;
    assert!(!ok && removed["code"] == "invalid_input", "{removed}");
    let down = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":child,"prompt":"The user chose main"}),
        Some("wake"),
    )
    .await;
    let resumed = feed
        .until("ordinary send starts the idle child", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.delivery_id.as_deref() == down["deliveryId"].as_str())
        })
        .await;
    assert!(resumed.session.pending_agent_messages.is_empty());
    assert_eq!(
        resumed
            .session
            .blocks
            .iter()
            .filter(|b| matches!(&***b,Block::User(u) if u.turn.is_some()))
            .count(),
        2
    );
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_followup_keeps_its_queue_identity_through_restart() {
    use minicode_protocol::sessions::{QueueStatus, SessionsCancel, SessionsQueueResume};
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-restarted-parent.jsonl",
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
        .until("first assignment executing", |v| {
            super::super::texts(v, "assistant") == ["Working"]
        })
        .await;
    let follow = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"mode":"queue","prompt":"Queued assignment"}),
        Some("next"),
    )
    .await;
    let queued = |v: &HostSession| {
        v.session
            .queued_messages
            .iter()
            .any(|q| Some(q.id.as_str()) == follow["queueId"].as_str())
    };
    child.until("queued follow-up", queued).await;
    let disposable = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"mode":"queue","prompt":"Discard this"}),
        Some(&"a".repeat(128)),
    )
    .await;
    child
        .until("second assignment queued", |v| {
            v.session
                .queued_messages
                .iter()
                .any(|q| Some(q.id.as_str()) == disposable["queueId"].as_str())
        })
        .await;
    command::<SessionsCancel>(&client, "stop-child", json!({"sessionId":id}))
        .await
        .unwrap();
    child
        .until("the owner's pause", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    release(&flow, "agents.parent_turn");
    let mut parent_feed = Follower::new(&client, &parent).await;
    parent_feed
        .until("captain settles before daemon restart", idle)
        .await;
    flow.daemon.stop();
    assert!(disposable["queueId"].as_str().unwrap().len() <= 128);
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut child = Follower::new(&client, id).await;
    let held = child
        .until("restored paused queue", |v| idle(v) && queued(v))
        .await;
    assert_eq!(held.session.queue_status, Some(QueueStatus::Paused));
    command::<minicode_protocol::sessions::SessionsQueueRemove>(
        &client,
        "discard-followup",
        json!({"sessionId":id,"queueId":disposable["queueId"]}),
    )
    .await
    .unwrap();
    command::<SessionsQueueResume>(&client, "resume-child", json!({"sessionId":id}))
        .await
        .unwrap();
    let completed = child
        .until("the released assignment finished", |v| {
            idle(v)
                && super::super::texts(v, "assistant")
                    .iter()
                    .any(|s| s == "Follow-up complete")
        })
        .await;
    let runs = completed.session.blocks.iter().filter(|b| matches!(&***b,Block::User(u) if u.turn.as_ref().and_then(|t|t.provenance.as_ref()).and_then(|p|p.task.as_ref()).is_some_and(|t|t.request_id=="next"))).count();
    assert_eq!(runs, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_captain_recovers_queued_reports_together_after_a_quota_restart() {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/coordination-captain-limit.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let mut parent_feed = Follower::new(&client, &parent).await;
    send(&client, "coordinate", &parent, "Review both files")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First file"}),
        Some("first"),
    )
    .await;
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    let second = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Second file"}),
        Some("second"),
    )
    .await;
    let mut first_feed = Follower::new(&client, first["sessionId"].as_str().unwrap()).await;
    let mut second_feed = Follower::new(&client, second["sessionId"].as_str().unwrap()).await;
    release(&flow, "agents.parent_turn");
    parent_feed
        .until("captain quota", |v| {
            idle(v) && v.session.usage_limit.is_some()
        })
        .await;
    let finding = cli_ok(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to":"parent","prompt":"Both files need the same fix"}),
        Some("note"),
    )
    .await;
    release(&flow, "agents.leaf_work");
    for feed in [&mut first_feed, &mut second_feed] {
        feed.until("worker finished independently", |v| {
            idle(v) && super::super::texts(v, "assistant") == ["Review complete"]
        })
        .await;
    }
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut resumed = Follower::new(&client, &parent).await;
    resumed
        .until(
            "pending addressed message survives restart and quota hold",
            |v| {
                idle(v)
                    && v.session
                        .pending_agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == finding["deliveryId"].as_str())
            },
        )
        .await;
    command::<minicode_protocol::sessions::SessionsUsageLimitUpdate>(
        &client,
        "arm",
        json!({"sessionId":parent,"resumeAtReset":true}),
    )
    .await
    .unwrap();
    let final_state = resumed
        .until(
            "one resumed captain received both outcomes and the finding",
            |v| idle(v) && agent_blocks(v).iter().any(|u| u.agent_messages.len() == 3),
        )
        .await;
    let deliveries = agent_blocks(final_state);
    assert_eq!(deliveries.len(), 1);
    let messages = &deliveries[0].agent_messages;
    assert_eq!(
        messages[0].delivery_id.as_deref(),
        finding["deliveryId"].as_str()
    );
    let mut outcomes: Vec<_> = messages
        .iter()
        .filter(|m| m.kind == AgentMessageKind::Outcome)
        .map(|m| m.request_id.as_deref())
        .collect();
    outcomes.sort();
    assert_eq!(outcomes, [Some("first"), Some("second")]);
    assert_eq!(
        final_state
            .session
            .blocks
            .iter()
            .filter(|b| matches!(&***b,Block::User(u) if u.turn.is_some()))
            .count(),
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reopening_base_format_preserves_pending_reports_and_effect_receipts() {
    let mut flow = Flow::with_fake(
        Fake::claude(&["agents/coordination-leaf.jsonl"]).with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.leaf_work")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    let child = create(&client, "create-existing-child", &project).await;
    let grandparent = create(&client, "create-existing-grandparent", &project).await;
    drop(client);
    flow.daemon.stop();
    let message = json!([{"version":1,"kind":"notice","from":child,"to":parent,"body":"Original notice","deliveryId":"old-notice","policy":"passive"}]);
    let receipt = json!({"ok":true,"requestId":"old-start","result":{"sessionId":child}});
    let reported = json!({"ok":true,"requestId":"old-finding","result":{"sessionId":grandparent,"requestId":"old-finding","deliveryId":format!("coord:{parent}:old-finding"),"deliveryState":"stored"}});
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute("INSERT INTO agent_creations(session_id,creator_id,creator_harness,parent_id,kind,depth,may_orchestrate,reports_at_creation) VALUES (?1,?2,'claude',?2,'attached',1,1,1)",[&parent,&grandparent]).unwrap();
        db.execute("INSERT INTO agent_receipts(session_id,request_id,signature,reply_json) VALUES (?1,'old-finding','a8e66d19cb5a3ee38610264e7b575e9bcf1f2617617258912b01547c920afc5f',?2)",rusqlite::params![parent,reported.to_string()]).unwrap();
        db.execute("INSERT INTO agent_creations(session_id,creator_id,creator_harness,parent_id,kind,depth,may_orchestrate,reports_at_creation) VALUES (?1,?2,'claude',?2,'attached',1,0,1)",[&child,&parent]).unwrap();
        db.execute("INSERT INTO agent_receipts(session_id,request_id,signature,reply_json) VALUES (?1,'old-start','17720c186f1648957e28703fcc9fc24833f99d46c2fba9f6cf15517cb0ab138e',?2)",rusqlite::params![parent,receipt.to_string()]).unwrap();
        db.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route) VALUES ('old-notice',?1,?2,'notice',?3,'pending','passive','watch')",rusqlite::params![parent,child,message.to_string()]).unwrap();
    }
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut parent_feed = Follower::new(&client, &parent).await;
    send(&client, "resume-parent", &parent, "Resume review")
        .await
        .unwrap();
    reached(&flow, "agents.leaf_work");
    let captain = flow.fake.starts()[0].env.clone();
    let original = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Previous assignment"}),
        Some("old-start"),
    )
    .await;
    assert_eq!(original, receipt["result"]);
    for mode in ["queue", "interrupt"] {
        cli_refused(
            &flow,
            &captain,
            "sessions.send",
            json!({"to":"parent","mode":mode,"prompt":"Invalid upward directive"}),
            Some(mode),
            "forbidden",
        )
        .await;
    }
    assert_eq!(
        cli_ok(
            &flow,
            &captain,
            "sessions.send",
            json!({"to":"parent","prompt":"Previous finding"}),
            Some("old-finding")
        )
        .await,
        reported["result"]
    );
    cli_refused(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":"parent","prompt":"Different finding"}),
        Some("old-finding"),
        "request_conflict",
    )
    .await;
    cli_refused(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Other assignment"}),
        Some("old-start"),
        "request_conflict",
    )
    .await;
    release(&flow, "agents.leaf_work");
    let observed = parent_feed
        .until("base-format notice in resumed turn", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.delivery_id.as_deref() == Some("old-notice"))
        })
        .await;
    assert_eq!(
        agent_blocks(observed)
            .iter()
            .flat_map(|u| &u.agent_messages)
            .filter(|m| m.body == "Original notice")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settled_claude_limit_keeps_quota_on_its_reported_attempt() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "sessions/usage-limited-claude.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("limited"),
    )
    .await;
    let child = first["sessionId"].as_str().unwrap();
    Follower::new(&client, child)
        .await
        .until("the child's settled limit", |v| {
            idle(v) && v.session.usage_limit.is_some()
        })
        .await;
    let checked = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId":child}),
        None,
    )
    .await;
    let coordination = &checked["coordination"];
    let report = &coordination["previousResult"]["result"];
    assert_eq!(report["status"], "settled");
    assert_eq!(report["requestId"], "limited");
    assert_eq!(
        report["quota"],
        json!({"reason":"usageLimit","window":"session","resetsAt":1000000000000_i64,"resumeAtReset":false})
    );
    assert_eq!(report["attemptId"], coordination["latestAttempt"]["runId"]);
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_followup_to_a_busy_leaf_runs_as_a_distinct_assignment() {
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
    let parent = create(&client, "create-parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let screenshot = flow.daemon.sandbox().root().join("original screenshot.png");
    let pixels = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap();
    std::fs::write(&screenshot, &pixels).unwrap();
    let prompt = format!(
        "Inspect the original screenshot at {}",
        screenshot.display()
    );
    let brief = flow.daemon.sandbox().root().join("brief.txt");
    std::fs::write(&brief, &prompt).unwrap();
    let (first, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "start",
            "--prompt-file",
            brief.to_str().unwrap(),
            "--request-id",
            "first",
        ],
    )
    .await;
    assert!(ok, "{first}");
    let child = first["result"]["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let mut follower = Follower::new(&client, child).await;
    let input = json!({"to":child,"mode":"queue","prompt":"Second assignment"});
    let (next, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "send",
            "--to",
            child,
            "--mode",
            "queue",
            "--prompt",
            "Second assignment",
            "--request-id",
            "next",
        ],
    )
    .await;
    assert!(ok, "{next}");
    let next = next["result"].clone();
    assert_eq!(
        cli_ok(&flow, &captain, "sessions.send", input, Some("next")).await,
        next
    );
    follower
        .until(
            "the second assignment queued while the first is running",
            |v| {
                v.status == SessionStatus::Running
                    && v.session
                        .queued_messages
                        .iter()
                        .any(|q| Some(q.id.as_str()) == next["queueId"].as_str())
            },
        )
        .await;
    release(&flow, "agents.leaf_work");
    let finished = follower
        .until("the two separate assignments finished", |v| {
            idle(v)
                && super::super::texts(v, "assistant") == ["Review complete", "Follow-up complete"]
        })
        .await;
    let tasks: Vec<_> = finished
        .session
        .blocks
        .iter()
        .filter_map(|b| match &**b {
            Block::User(u) => u
                .turn
                .as_ref()?
                .provenance
                .as_ref()?
                .task
                .as_ref()
                .map(|t| t.request_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tasks, ["first", "next"]);
    assert!(
        agent_blocks(finished)
            .iter()
            .flat_map(|u| &u.agent_messages)
            .any(|m| m.body == prompt)
    );
    assert_eq!(std::fs::read(&screenshot).unwrap(), pixels);
    let checked = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId":child}),
        None,
    )
    .await;
    assert_eq!(
        checked["coordination"]["previousResult"]["result"]["requestId"],
        "next"
    );
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_addressed_session_can_answer_a_question_once() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/child.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let child = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    let sibling = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Check tests"}),
        Some("tests"),
    )
    .await;
    let sibling_id = sibling["sessionId"].as_str().unwrap();
    let sibling_start = || {
        flow.fake.starts().into_iter().find(|s| {
            s.args
                .iter()
                .any(|a| a.contains(&format!("session=\"{sibling_id}\"")))
        })
    };
    Follower::new(&client, sibling_id)
        .await
        .until("the sibling's human approval", |v| {
            pending_approval(v).is_some()
        })
        .await;
    let other = sibling_start().unwrap().env;
    cli_refused(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":sibling_id,"mode":"interrupt","prompt":"Replace this task"}),
        Some("held"),
        "unsupported",
    )
    .await;
    Follower::new(&client, sibling_id)
        .await
        .until("the owner's approval survives a refused interrupt", |v| {
            pending_approval(v).is_some()
        })
        .await;
    let asked = cli_ok(
        &flow,
        &captain,
        "sessions.ask",
        json!({"sessionId":child["sessionId"],"prompt":"Which source file?"}),
        Some("source"),
    )
    .await;
    let question = &asked["questionId"];
    let answer = |prompt| json!({"questionId":question,"prompt":prompt});
    cli_refused(
        &flow,
        &other,
        "sessions.answer",
        answer("sibling"),
        Some("wrong"),
        "not_found",
    )
    .await;
    let (a, b) = tokio::join!(
        cli(
            &flow,
            &leaf,
            "sessions.answer",
            answer("one.rs"),
            Some("one")
        ),
        cli(
            &flow,
            &leaf,
            "sessions.answer",
            answer("two.rs"),
            Some("two")
        ),
    );
    assert_ne!(a.1, b.1, "{a:?} {b:?}");
    let ((won, _), (lost, _)) = if a.1 { (a, b) } else { (b, a) };
    assert_eq!(lost["code"], "stale_request");
    let request = won["requestId"].as_str().unwrap();
    let retry = cli_ok(
        &flow,
        &leaf,
        "sessions.answer",
        answer(if request == "one" { "one.rs" } else { "two.rs" }),
        Some(request),
    )
    .await;
    assert_eq!(retry, won["result"]);
    let inspected = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId":child["sessionId"]}),
        None,
    )
    .await;
    assert_eq!(inspected["coordination"]["openQuestions"], json!([]));
    assert_eq!(
        inspected["coordination"]["latestMaterialMessage"]["questionId"],
        *question
    );
    release(&flow, "agents.leaf_work");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_leaf_reports_to_its_parent_before_settling() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    let mut parent_feed = Follower::new(&client, &parent).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Review"}),
        Some("review"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    release(&flow, "agents.parent_turn");
    parent_feed
        .until("captain settled after assigning the review", |v| {
            idle(v) && super::super::texts(v, "assistant") == ["Started a reviewer."]
        })
        .await;
    let finding = json!({"to":"parent","prompt": "Found the missing input"});
    let (receipt, ok) = cli_args(
        &flow,
        &leaf,
        &[
            "sessions",
            "send",
            "--to",
            "parent",
            "--prompt",
            "Found the missing input",
            "--request-id",
            "finding",
        ],
    )
    .await;
    assert!(ok, "{receipt}");
    let receipt = receipt["result"].clone();
    assert_eq!(receipt["sessionId"], parent);
    let retry = cli_ok(&flow, &leaf, "sessions.send", finding, Some("finding")).await;
    assert_eq!(receipt, retry);
    cli_refused(
        &flow,
        &leaf,
        "sessions.report",
        json!({"prompt":"Found the missing input"}),
        Some("finding"),
        "invalid_input",
    )
    .await;
    cli_refused(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to":"parent","prompt":"Different finding"}),
        Some("finding"),
        "request_conflict",
    )
    .await;
    let own = cli_ok(&flow, &leaf, "whoami", json!({}), None).await;
    assert_eq!(own["sessionId"], child);
    parent_feed
        .until(
            "default send wakes the idle captain before the worker finishes",
            |v| {
                idle(v)
                    && super::super::texts(v, "assistant")
                        .iter()
                        .any(|text| text == "The reviewer is still reviewing.")
            },
        )
        .await;
    release(&flow, "agents.leaf_work");
    let observed = parent_feed
        .until("captain received finding and result", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.from == child && m.kind == AgentMessageKind::Outcome)
        })
        .await;
    let deliveries = agent_blocks(observed);
    assert_eq!(deliveries.len(), 2);
    assert_eq!(
        deliveries[0]
            .agent_messages
            .iter()
            .filter(|m| m.from == child
                && m.request_id.as_deref() == Some("finding")
                && m.body == "Found the missing input")
            .count(),
        1
    );
}
