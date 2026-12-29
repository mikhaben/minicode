use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn later_reports_do_not_change_the_packet_already_written_to_the_harness() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/coordination-inflight-captain.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.mail-ready,agents.mail-in-flight,agents.leaf_work",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let mut feed = Follower::new(&client, &parent).await;
    send(&client, "begin", &parent, "Coordinate").await.unwrap();
    reached(&flow, "agents.mail-ready");
    let captain = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let worker = flow.fake.starts().last().unwrap().env.clone();
    release(&flow, "agents.mail-ready");
    let first = cli_ok(
        &flow,
        &worker,
        "sessions.send",
        json!({"to":"parent","prompt":"First written finding"}),
        Some("first"),
    )
    .await;
    reached(&flow, "agents.mail-in-flight");
    let second = cli_ok(
        &flow,
        &worker,
        "sessions.send",
        json!({"to":"parent","prompt":"Later pending finding"}),
        Some("second"),
    )
    .await;
    let held = feed
        .until(
            "new finding waits while the old finding is in flight",
            |v| {
                v.session
                    .pending_agent_messages
                    .iter()
                    .any(|m| m.delivery_id.as_deref() == second["deliveryId"].as_str())
            },
        )
        .await;
    let in_flight = &held.session.queued_messages[0];
    assert_eq!(in_flight.agent_messages.len(), 1);
    assert_eq!(
        in_flight.agent_messages[0].delivery_id.as_deref(),
        first["deliveryId"].as_str()
    );
    let frozen = in_flight.text.clone();
    assert!(agent_blocks(held).is_empty());
    release(&flow, "agents.leaf_work");
    let mut leaf = Follower::new(&client, child).await;
    leaf.until("worker settles before the first steer starts", idle)
        .await;
    release(&flow, "agents.mail-in-flight");
    let done = feed
        .until("both packets reach the same turn", |v| {
            idle(v) && agent_blocks(v).len() == 2
        })
        .await;
    let blocks = agent_blocks(done);
    assert_eq!(blocks[0].text, frozen);
    assert_eq!(blocks[0].agent_messages.len(), 1);
    assert_eq!(blocks[1].agent_messages.len(), 2);
    assert_eq!(
        blocks[1].agent_messages[0].delivery_id.as_deref(),
        second["deliveryId"].as_str()
    );
    assert_eq!(blocks[1].agent_messages[1].kind, AgentMessageKind::Outcome);
    let delivered: Vec<_> = crate::support::fake::stdin(&flow.fake.log())
        .into_iter()
        .filter(|data| data["priority"] == "next")
        .collect();
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[0]["message"]["content"][0]["text"], frozen);
    assert!(
        delivered[1]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Later pending finding")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_progress_and_outcome_reach_a_non_steerable_parent_in_order() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/legacy-child-claude.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.child_running,agents.leaf_work",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let mut feed = Follower::new(&client, &parent).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.child_running");
    let captain = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let worker = flow.fake.starts().last().unwrap().env.clone();
    let mut progress = Vec::new();
    for (request, prompt) in [
        ("first", "First review finding"),
        ("second", "Second review finding"),
    ] {
        let receipt = cli_ok(
            &flow,
            &worker,
            "sessions.send",
            json!({"to":"parent","prompt":prompt}),
            Some(request),
        )
        .await;
        progress.push(receipt["deliveryId"].as_str().unwrap().to_owned());
        feed.until("progress waits for delivery", |v| {
            v.session
                .pending_agent_messages
                .iter()
                .chain(
                    v.session
                        .queued_messages
                        .iter()
                        .flat_map(|q| &q.agent_messages),
                )
                .any(|m| m.delivery_id.as_deref() == progress.last().map(String::as_str))
        })
        .await;
    }
    release(&flow, "agents.leaf_work");
    let mut worker_feed = Follower::new(&client, child).await;
    worker_feed.until("worker finishes", idle).await;
    release(&flow, "agents.child_running");
    let delivered = feed
        .until("first progress reaches the transcript", |v| {
            agent_blocks(v)
                .iter()
                .flat_map(|u| &u.agent_messages)
                .any(|m| m.delivery_id.as_ref() == Some(&progress[0]))
        })
        .await;
    let blocks = agent_blocks(delivered);
    assert_eq!(
        blocks.len(),
        1,
        "waiting reports require a single harness input"
    );
    let messages = &blocks[0].agent_messages;
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].delivery_id.as_ref(), Some(&progress[0]));
    assert_eq!(messages[1].delivery_id.as_ref(), Some(&progress[1]));
    assert_eq!(messages[2].kind, AgentMessageKind::Outcome);
    assert!(
        messages
            .iter()
            .all(|m| m.attempt_id == messages[2].attempt_id)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn releasing_approval_steers_progress_before_the_same_workers_outcome() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/coordination-held-captain.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.leaf_work,coord-journey.tester-redirected",
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let mut feed = Follower::new(&client, &parent).await;
    send(&client, "start", &parent, "Coordinate").await.unwrap();
    let held = feed
        .until("captain awaits human approval", |v| {
            pending_approval(v).is_some()
        })
        .await
        .clone();
    let captain = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let worker = flow.fake.starts().last().unwrap().env.clone();
    let mut packets = Vec::new();
    for request in ["finding-one", "finding-two"] {
        let receipt = cli_ok(
            &flow,
            &worker,
            "sessions.send",
            json!({"to":"parent","prompt":request}),
            Some(request),
        )
        .await;
        packets.push(receipt["deliveryId"].as_str().unwrap().to_owned());
    }
    feed.until("both findings wait for approval", |s| {
        s.session.pending_agent_messages.len() == 2
    })
    .await;
    release(&flow, "agents.leaf_work");
    let mut child_feed = Follower::new(&client, child).await;
    child_feed
        .until("worker settles during the approval", idle)
        .await;
    command::<SessionsApprove>(&client, "approve", json!({
        "sessionId":parent, "runId":held.run_id, "requestId":pending_approval(&held).unwrap(), "decision":"allow"
    })).await.unwrap();
    reached(&flow, "coord-journey.tester-redirected");
    let observed = feed
        .until("the original turn accepts the reports", |s| {
            agent_blocks(s).iter().any(|u| u.accepted_at.is_some())
        })
        .await;
    assert_eq!(observed.run_id, held.run_id);
    let blocks = agent_blocks(observed);
    assert_eq!(blocks.len(), 1);
    let reports = &blocks[0].agent_messages;
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[0].delivery_id.as_ref(), Some(&packets[0]));
    assert_eq!(reports[1].delivery_id.as_ref(), Some(&packets[1]));
    assert_eq!(reports[2].kind, AgentMessageKind::Outcome);
    assert!(observed.session.pending_agent_messages.is_empty());
    release(&flow, "coord-journey.tester-redirected");
}

#[tokio::test(flavor = "multi_thread")]
async fn minibot_bare_parent_send_preserves_passive_delivery_and_report_identity() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.parent_turn,agents.leaf_work")],
    );
    let client = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let mut feed = Follower::new(&client, &parent).await;
    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Review"}),
        Some("review"),
    )
    .await;
    reached(&flow, "agents.leaf_work");
    let worker = flow.fake.starts().last().unwrap().env.clone();
    let (parent_help, ok) = cli_args(&flow, &captain, &["help", "sessions", "send"]).await;
    assert!(ok);
    assert!(
        parent_help["result"]["fields"].get("--mode").is_none()
            && parent_help["result"]["fields"].get("--no-start").is_none()
    );
    cli_refused(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":started["sessionId"],"mode":"interrupt","prompt":"Replace this task"}),
        Some("force"),
        "invalid_input",
    )
    .await;
    release(&flow, "agents.parent_turn");
    feed.until("captain settled", idle).await;
    let receipt = cli_ok(
        &flow,
        &worker,
        "sessions.send",
        json!({"to":"parent","prompt":"Finding"}),
        Some("finding"),
    )
    .await;
    assert_eq!(
        receipt,
        cli_ok(
            &flow,
            &worker,
            "sessions.send",
            json!({"to":"parent","prompt":"Finding"}),
            Some("finding")
        )
        .await
    );
    cli_refused(
        &flow,
        &worker,
        "sessions.report",
        json!({"prompt":"Finding"}),
        Some("finding"),
        "invalid_input",
    )
    .await;
    let inspected = cli_ok(&flow, &worker, "whoami", json!({}), None).await;
    let signature: String = rusqlite::Connection::open_with_flags(
        flow.daemon.data("db/host.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
    .query_row(
        "SELECT signature FROM agent_receipts WHERE session_id=?1 AND request_id='finding'",
        [started["sessionId"].as_str().unwrap()],
        |row| row.get(0),
    )
    .unwrap();
    assert_eq!(
        signature,
        "0f803c3a58b2fa8880ccb2d3fd73ff763aab70f2d10495edc95ad4bd987b4e22"
    );
    cli_refused(
        &flow,
        &worker,
        "sessions.send",
        json!({"to":"parent","prompt":"Different finding"}),
        Some("finding"),
        "request_conflict",
    )
    .await;
    assert_eq!(
        inspected["coordination"]["latestMaterialMessage"]["policy"],
        "passive"
    );
    for (field, value) in [
        ("mode", json!("queue")),
        ("mode", json!("force-steer")),
        ("noStart", json!(true)),
    ] {
        cli_refused(
            &flow,
            &worker,
            "sessions.send",
            json!({"to":"parent","prompt":"Private controls",field:value}),
            None,
            "invalid_input",
        )
        .await;
    }
    let (help, ok) = cli_args(&flow, &worker, &["help", "sessions", "send"]).await;
    assert!(ok);
    assert!(
        help["result"]["fields"].get("--no-start").is_none()
            && help["result"]["fields"].get("--mode").is_none()
    );
    let asked = cli_ok(
        &flow,
        &worker,
        "sessions.ask",
        json!({"to":"parent","prompt":"Which file?"}),
        Some("ask"),
    )
    .await;
    let observed = feed
        .until("question wakes captain with both packets", |s| {
            agent_blocks(s).iter().any(|u| {
                u.agent_messages
                    .iter()
                    .any(|m| m.delivery_id.as_deref() == asked["deliveryId"].as_str())
            })
        })
        .await;
    assert!(
        agent_blocks(observed)
            .iter()
            .any(|u| u.agent_messages.len() == 2
                && u.agent_messages[0].delivery_id.as_deref() == receipt["deliveryId"].as_str())
    );
    assert_eq!(started["sessionId"], inspected["sessionId"]);
    assert!(observed.session.pending_agent_messages.is_empty());
    release(&flow, "agents.leaf_work");
}

#[tokio::test(flavor = "multi_thread")]
async fn ordinary_send_reaches_a_running_child_without_creating_another_turn() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-journey-tester.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,coord-journey.tester,coord-journey.tester-redirected",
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
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("start"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "coord-journey.tester");
    let mut feed = Follower::new(&client, child).await;
    let run = feed
        .until("original run", |v| v.run_id.is_some())
        .await
        .run_id
        .clone();
    release(&flow, "coord-journey.tester");
    let (receipt, ok) = cli_args(
        &flow,
        &captain,
        &[
            "sessions",
            "send",
            "--to",
            child,
            "--prompt",
            "Check the empty checkout",
            "--request-id",
            "empty",
        ],
    )
    .await;
    assert!(ok, "{receipt}");
    reached(&flow, "coord-journey.tester-redirected");
    let observed = feed
        .until("same run accepted the steer", |v| {
            agent_blocks(v).iter().any(|u| {
                u.accepted_at.is_some()
                    && u.agent_messages.iter().any(|m| {
                        m.delivery_id.as_deref() == receipt["result"]["deliveryId"].as_str()
                    })
            })
        })
        .await;
    assert_eq!(observed.run_id, run);
    release(&flow, "coord-journey.tester-redirected");
    let done = feed.until("child settled", idle).await;
    assert_eq!(
        done.session
            .blocks
            .iter()
            .filter(|b| matches!(&***b,Block::User(u) if u.turn.is_some()))
            .count(),
        1
    );
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attached_parent_can_queue_a_followup_only_to_its_own_child() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.child_running,agents.leaf_work",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let root = create(&client, "root", &project).await;
    send(&client, "begin", &root, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let lead = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"Lead the review","allowAgents":true}),
        Some("lead"),
    )
    .await;
    reached(&flow, "agents.child_running");
    let lead_env = flow.fake.starts().last().unwrap().env.clone();
    let started = cli_ok(
        &flow,
        &lead_env,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("start"),
    )
    .await;
    let id = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();
    for (sender, to) in [(&leaf, "parent"), (&lead_env, "parent"), (&captain, id)] {
        for mode in ["queue", "interrupt"] {
            cli_refused(
                &flow,
                sender,
                "sessions.send",
                json!({"to":to,"mode":mode,"prompt":"Invalid follow-up"}),
                Some(mode),
                "forbidden",
            )
            .await;
        }
    }
    cli_refused(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to":"parent","noStart":true,"prompt":"Finding"}),
        Some("removed"),
        "invalid_input",
    )
    .await;
    let receipt = cli_ok(
        &flow,
        &lead_env,
        "sessions.send",
        json!({"to":id,"mode":"queue","prompt":"Review the update"}),
        Some("down"),
    )
    .await;
    let delivery = receipt["deliveryId"].as_str().unwrap();
    let mut feed = Follower::new(&client, id).await;
    feed.until("explicit queue holds behind the running turn", |v| {
        v.status == SessionStatus::Running
            && v.session.queued_messages.iter().any(|q| {
                Some(q.id.as_str()) == receipt["queueId"].as_str()
                    && q.follow_up == Some(minicode_protocol::settings::FollowUpBehavior::Queue)
                    && q.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some(delivery))
            })
    })
    .await;
    let overtaking = cli_ok(
        &flow,
        &lead_env,
        "sessions.send",
        json!({"to":id,"mode":"passive","prompt":"The update moved"}),
        Some("later"),
    )
    .await;
    let next = overtaking["nextAction"].as_str().unwrap();
    assert!(
        next.starts_with(
            "The recipient's queue still holds 1 earlier message(s) from you: down. Their receipt \
             is unconfirmed"
        ),
        "{next}"
    );
    let question = cli_ok(
        &flow,
        &lead_env,
        "sessions.ask",
        json!({"to":id,"prompt":"Which update?"}),
        Some("ask-later"),
    )
    .await;
    let next = question["nextAction"].as_str().unwrap();
    assert!(!next.contains("still holds"), "{next}");
    release(&flow, "agents.leaf_work");
    let accepted = feed
        .until("queued assignment starts a later turn", |v| {
            agent_blocks(v).iter().any(|u| {
                u.turn.is_some()
                    && u.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some(delivery))
            })
        })
        .await;
    assert!(
        accepted
            .session
            .pending_agent_messages
            .iter()
            .all(|m| m.delivery_id.as_deref() != Some(delivery))
    );
    assert_eq!(
        accepted.session.parent_session_id.as_deref(),
        lead["sessionId"].as_str()
    );
    release(&flow, "agents.child_running");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_interrupt_waits_for_child_stop_then_delivers_once() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
            "agents/coordination-leaf.jsonl",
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
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("start"),
    )
    .await;
    let id = started["sessionId"].as_str().unwrap();
    let mut feed = Follower::new(&client, id).await;
    feed.until("child executing", |v| {
        super::super::texts(v, "assistant") == ["Working"]
    })
    .await;
    let input = json!({"to":id,"mode":"interrupt","prompt":"Use the corrected input"});
    let receipt = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        input.clone(),
        Some("redirect"),
    )
    .await;
    assert_eq!(
        receipt,
        cli_ok(&flow, &captain, "sessions.send", input, Some("redirect")).await
    );
    let finished = feed
        .until("replacement reached child", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.delivery_id.as_deref() == receipt["deliveryId"].as_str())
        })
        .await;
    let turns: Vec<_> = finished
        .session
        .blocks
        .iter()
        .filter_map(|b| match &**b {
            Block::User(u) => u.turn.as_ref().map(|t| t.state),
            _ => None,
        })
        .collect();
    assert_eq!(
        turns,
        [
            minicode_protocol::sessions::TurnState::Stopped,
            minicode_protocol::sessions::TurnState::Settled
        ]
    );
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_interrupt_on_busy_non_steerable_child_runs_replacement_without_user_resume() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.child_running",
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
    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt":"First assignment"}),
        Some("start"),
    )
    .await;
    let id = started["sessionId"].as_str().unwrap();
    let mut feed = Follower::new(&client, id).await;
    reached(&flow, "agents.child_running");
    let earlier = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"prompt":"Earlier queued follow-up"}),
        Some("earlier"),
    )
    .await;
    feed.until("earlier send queued behind non-steerable turn", |v| {
        v.status == SessionStatus::Running
            && v.session.queued_messages.iter().any(|q| {
                q.agent_messages
                    .iter()
                    .any(|m| m.delivery_id.as_deref() == earlier["deliveryId"].as_str())
            })
    })
    .await;
    let replacement = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to":id,"mode":"interrupt","prompt":"Replacement after interrupt"}),
        Some("redirect"),
    )
    .await;
    let finished = feed
        .until(
            "replacement and earlier queued message both complete without human resume",
            |v| {
                idle(v)
                    && v.session.queued_messages.is_empty()
                    && super::super::texts(v, "assistant")
                        == ["Working", "Review complete", "Follow-up complete"]
            },
        )
        .await;
    assert_ne!(
        finished.session.queue_status,
        Some(minicode_protocol::sessions::QueueStatus::Paused)
    );
    assert_eq!(finished.session.queue_pause, None);
    let turns: Vec<_> = finished
        .session
        .blocks
        .iter()
        .filter_map(|b| match &**b {
            Block::User(u) => u.turn.as_ref().map(|t| (t.state, u.agent_messages.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].0, minicode_protocol::sessions::TurnState::Stopped);
    assert_eq!(turns[1].0, minicode_protocol::sessions::TurnState::Settled);
    assert_eq!(turns[2].0, minicode_protocol::sessions::TurnState::Settled);
    assert!(
        turns[1]
            .1
            .iter()
            .any(|m| m.delivery_id.as_deref() == replacement["deliveryId"].as_str())
    );
    assert!(
        turns[2]
            .1
            .iter()
            .any(|m| m.delivery_id.as_deref() == earlier["deliveryId"].as_str())
    );
    release(&flow, "agents.parent_turn");
}
