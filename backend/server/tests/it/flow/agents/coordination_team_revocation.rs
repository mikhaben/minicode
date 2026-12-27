use super::*;
use minicode_protocol::sessions::{Actor, SessionsQueue, SessionsQueueHold};

fn env_for(flow: &Flow, id: &str) -> BTreeMap<String, String> {
    flow.fake
        .starts()
        .into_iter()
        .rfind(|s| {
            s.args
                .iter()
                .any(|arg| arg.contains(&format!("session=\"{id}\"")))
        })
        .unwrap()
        .env
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_team_handoff_is_hidden_from_whoami_after_user_prompt() {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/tab.jsonl",
            "agents/wake-report-child.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,agents.tab_turn,agents.child_turn",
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

    let worker_a = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker A", "team": "core"}),
        Some("a"),
    )
    .await;
    let id_a = worker_a["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.leaf_work");
    let env_a = env_for(&flow, &id_a);

    let worker_b = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker B", "team": "core"}),
        Some("b"),
    )
    .await;
    let id_b = worker_b["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.tab_turn");
    let mut feed_b = Follower::new(&client, &id_b).await;
    release(&flow, "agents.tab_turn");
    feed_b.until("worker B idle after turn 1", idle).await;

    let sent = cli_ok(
        &flow,
        &env_a,
        "team.send",
        json!({"to": id_b, "prompt": "REVOKED_PEER_HANDOFF"}),
        Some("revoked-whoami"),
    )
    .await;
    assert_eq!(sent["deliveryState"], "stored");

    release(&flow, "agents.leaf_work");
    Follower::new(&client, &id_a)
        .await
        .until("worker A idle", idle)
        .await;

    cli_ok(
        &flow,
        &captain,
        "sessions.archive",
        json!({"sessionId": id_a}),
        Some("archive-a"),
    )
    .await;

    let mut feed_parent = Follower::new(&client, &parent).await;
    release(&flow, "agents.parent_turn");
    feed_parent
        .until("parent drained child outcomes before restart", |v| {
            idle(v)
                && v.session.queued_messages.is_empty()
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.from == id_b)
        })
        .await;

    drop(feed_parent);
    drop(feed_b);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut feed_b = Follower::new(&client, &id_b).await;

    send(&client, "user-wake-b", &id_b, "Continue with user prompt")
        .await
        .unwrap();
    reached(&flow, "agents.child_turn");
    let env_b = flow.fake.starts().last().unwrap().env.clone();

    let whoami_b = cli_ok(&flow, &env_b, "whoami", json!({}), None).await;
    assert_eq!(whoami_b["sessionId"], id_b);
    assert!(
        !whoami_b.to_string().contains("REVOKED_PEER_HANDOFF"),
        "whoami must not expose revoked team handoff after user prompt: {whoami_b}"
    );
    assert_eq!(whoami_b["coordination"]["openQuestions"], json!([]));

    release(&flow, "agents.child_turn");
    let after_b = feed_b.until("worker B settles user turn", idle).await;
    assert!(
        !agent_blocks(after_b)
            .iter()
            .flat_map(|u| &u.agent_messages)
            .any(|m| m.body.contains("REVOKED_PEER_HANDOFF")),
        "user prompt turn must not include revoked team handoff"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn post_queue_revocation_drops_revoked_team_entries_across_restart_and_preserves_mixed_provenance()
 {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/tab.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,agents.child_running,agents.tab_turn",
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

    let worker_a = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker A", "team": "core"}),
        Some("a"),
    )
    .await;
    let id_a = worker_a["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.leaf_work");
    let env_a = env_for(&flow, &id_a);

    let worker_c = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker C", "team": "core"}),
        Some("c"),
    )
    .await;
    let id_c = worker_c["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.child_running");
    let env_c = env_for(&flow, &id_c);

    let worker_b = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker B", "team": "core"}),
        Some("b"),
    )
    .await;
    let id_b = worker_b["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.tab_turn");
    let mut feed_b = Follower::new(&client, &id_b).await;

    command::<SessionsQueue>(
        &client,
        "hold-slot",
        json!({"sessionId": id_b, "text": "Hold slot", "followUp": "queue"}),
    )
    .await
    .unwrap();
    command::<SessionsQueueHold>(
        &client,
        "hold-slot-lock",
        json!({"sessionId": id_b, "queueId": "hold-slot"}),
    )
    .await
    .unwrap();
    release(&flow, "agents.tab_turn");
    feed_b
        .until("worker B settled idle with held head", |v| {
            idle(v) && v.session.queued_messages.len() == 1
        })
        .await;

    let revoked_sent = cli_ok(
        &flow,
        &env_a,
        "team.send",
        json!({"to": id_b, "prompt": "REVOKED_QUEUED_FINDING"}),
        Some("revoked-queued"),
    )
    .await;
    let revoked_id = revoked_sent["deliveryId"].as_str().unwrap().to_owned();

    let valid_sent = cli_ok(
        &flow,
        &env_c,
        "team.send",
        json!({"to": id_b, "prompt": "VALID_PEER_FINDING"}),
        Some("valid-queued"),
    )
    .await;
    let valid_id = valid_sent["deliveryId"].as_str().unwrap().to_owned();

    let parent_wake = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": id_b, "prompt": "Parent wake task"}),
        Some("parent-wake"),
    )
    .await;
    let wake_id = parent_wake["deliveryId"].as_str().unwrap().to_owned();

    feed_b
        .until("mixed group admitted into worker B queue", |v| {
            v.session.queued_messages.iter().any(|q| {
                let ids: Vec<_> = q
                    .agent_messages
                    .iter()
                    .filter_map(|m| m.delivery_id.as_deref())
                    .collect();
                ids.contains(&revoked_id.as_str())
                    && ids.contains(&valid_id.as_str())
                    && ids.contains(&wake_id.as_str())
            })
        })
        .await;

    release(&flow, "agents.child_running");
    Follower::new(&client, &id_c)
        .await
        .until("worker C idle", idle)
        .await;
    release(&flow, "agents.leaf_work");
    Follower::new(&client, &id_a)
        .await
        .until("worker A idle", idle)
        .await;

    cli_ok(
        &flow,
        &captain,
        "sessions.archive",
        json!({"sessionId": id_a}),
        Some("archive-a-after-queue"),
    )
    .await;

    let read_wake = cli_ok(
        &flow,
        &captain,
        "sessions.read",
        json!({"sessionId": id_b, "deliveryId": wake_id}),
        None,
    )
    .await;
    let wake_text = read_wake["text"].as_str().unwrap_or_default();
    assert!(
        wake_text.contains("VALID_PEER_FINDING") && wake_text.contains("Parent wake task"),
        "parent sessions.read for valid wake must keep surviving entries: {read_wake}"
    );
    assert!(
        !wake_text.contains("REVOKED_QUEUED_FINDING"),
        "parent sessions.read for valid wake must exclude revoked queued finding: {read_wake}"
    );
    let (read_revoked, revoked_ok) = cli(
        &flow,
        &captain,
        "sessions.read",
        json!({"sessionId": id_b, "deliveryId": revoked_id}),
        None,
    )
    .await;
    assert!(
        !revoked_ok && read_revoked["code"] == "not_found",
        "parent sessions.read for revoked queued deliveryId must return not_found: {read_revoked}"
    );
    assert!(
        !read_revoked.to_string().contains("REVOKED_QUEUED_FINDING"),
        "parent sessions.read error must not leak revoked body: {read_revoked}"
    );
    let read_page = cli_ok(
        &flow,
        &captain,
        "sessions.read",
        json!({"sessionId": id_b}),
        None,
    )
    .await;
    assert!(
        !read_page.to_string().contains("REVOKED_QUEUED_FINDING"),
        "parent ordinary sessions.read must not leak revoked body: {read_page}"
    );

    let mut feed_parent_before = Follower::new(&client, &parent).await;
    release(&flow, "agents.parent_turn");
    feed_parent_before
        .until("parent drained pre-restart child outcomes", |v| {
            let senders: std::collections::HashSet<String> = agent_blocks(v)
                .into_iter()
                .flat_map(|u| u.agent_messages)
                .map(|m| m.from)
                .collect();
            v.session.queued_messages.is_empty()
                && senders.contains(id_b.as_str())
                && senders.contains(id_c.as_str())
        })
        .await;

    drop(feed_parent_before);
    drop(feed_b);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut feed_b = Follower::new(&client, &id_b).await;
    let mut feed_parent = Follower::new(&client, &parent).await;

    let after_b = feed_b
        .until("worker B settled resumed turn", |v| {
            idle(v)
                && agent_blocks(v).iter().any(|u| {
                    u.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some(wake_id.as_str()))
                })
        })
        .await;

    let resumed_block = agent_blocks(after_b)
        .into_iter()
        .find(|u| {
            u.agent_messages
                .iter()
                .any(|m| m.delivery_id.as_deref() == Some(wake_id.as_str()))
        })
        .expect("resumed turn user block");
    let delivered_ids: Vec<_> = resumed_block
        .agent_messages
        .iter()
        .filter_map(|m| m.delivery_id.as_deref())
        .collect();
    assert_eq!(
        delivered_ids,
        vec![valid_id.as_str(), wake_id.as_str()],
        "revoked finding must drop while valid peer finding and parent wake preserve order"
    );
    assert!(
        !resumed_block.text.contains("REVOKED_QUEUED_FINDING"),
        "revoked peer body must not reach harness: {}",
        resumed_block.text
    );
    assert_eq!(
        resumed_block.actor.as_deref(),
        Some(&Actor::agent(&parent)),
        "user block actor must attribute mixed wake to parent"
    );
    let provenance = resumed_block
        .turn
        .as_ref()
        .and_then(|t| t.provenance.as_ref())
        .expect("turn provenance");
    assert_eq!(provenance.initiated_by, Actor::agent(&parent));
    assert_eq!(
        provenance
            .task
            .as_ref()
            .map(|task| task.sender_session_id.as_str()),
        Some(parent.as_str())
    );
    let resumed_run_id = resumed_block
        .turn
        .as_ref()
        .map(|t| t.run_id.clone())
        .unwrap();

    let parent_after = feed_parent
        .until("parent received outcome for worker B resumed turn", |v| {
            agent_blocks(v)
                .iter()
                .flat_map(|u| &u.agent_messages)
                .any(|m| {
                    m.kind == AgentMessageKind::Outcome
                        && m.from == id_b
                        && m.attempt_id.as_deref() == Some(resumed_run_id.as_str())
                })
        })
        .await;
    let outcome = agent_blocks(parent_after)
        .into_iter()
        .flat_map(|u| u.agent_messages)
        .find(|m| {
            m.kind == AgentMessageKind::Outcome
                && m.from == id_b
                && m.attempt_id.as_deref() == Some(resumed_run_id.as_str())
        })
        .expect("worker B outcome on parent");
    assert_eq!(
        outcome.origin,
        Some(Actor::agent(&parent)),
        "outcome origin must track actual parent wake rather than passive peer"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn self_sessions_read_filters_revoked_queued_and_preserves_delivered_history() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/tab.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,agents.child_running,agents.tab_turn",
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

    let worker_a = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker A", "team": "core"}),
        Some("a"),
    )
    .await;
    let id_a = worker_a["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.leaf_work");
    let env_a = env_for(&flow, &id_a);

    let worker_c = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker C", "team": "core"}),
        Some("c"),
    )
    .await;
    let id_c = worker_c["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.child_running");
    let env_c = env_for(&flow, &id_c);

    let worker_b = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker B delivered history", "team": "core"}),
        Some("b"),
    )
    .await;
    let id_b = worker_b["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.tab_turn");
    let env_b = env_for(&flow, &id_b);
    let mut feed_b = Follower::new(&client, &id_b).await;

    command::<SessionsQueue>(
        &client,
        "hold-slot",
        json!({"sessionId": id_b, "text": "Hold slot", "followUp": "queue"}),
    )
    .await
    .unwrap();
    command::<SessionsQueueHold>(
        &client,
        "hold-slot-lock",
        json!({"sessionId": id_b, "queueId": "hold-slot"}),
    )
    .await
    .unwrap();

    let revoked_sent = cli_ok(
        &flow,
        &env_a,
        "team.send",
        json!({"to": id_b, "prompt": "REVOKED_SELF_FINDING"}),
        Some("revoked-self"),
    )
    .await;
    let revoked_id = revoked_sent["deliveryId"].as_str().unwrap().to_owned();

    let valid_sent = cli_ok(
        &flow,
        &env_c,
        "team.send",
        json!({"to": id_b, "prompt": "VALID_SELF_FINDING"}),
        Some("valid-self"),
    )
    .await;
    let valid_id = valid_sent["deliveryId"].as_str().unwrap().to_owned();

    let parent_wake = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": id_b, "prompt": "Parent self wake"}),
        Some("parent-self-wake"),
    )
    .await;
    let wake_id = parent_wake["deliveryId"].as_str().unwrap().to_owned();

    feed_b
        .until("mixed group queued behind hold slot while B runs", |v| {
            v.session.queued_messages.iter().any(|q| {
                let ids: Vec<_> = q
                    .agent_messages
                    .iter()
                    .filter_map(|m| m.delivery_id.as_deref())
                    .collect();
                ids.contains(&revoked_id.as_str())
                    && ids.contains(&valid_id.as_str())
                    && ids.contains(&wake_id.as_str())
            })
        })
        .await;

    release(&flow, "agents.leaf_work");
    Follower::new(&client, &id_a)
        .await
        .until("worker A idle", idle)
        .await;

    cli_ok(
        &flow,
        &captain,
        "sessions.archive",
        json!({"sessionId": id_a}),
        Some("archive-a-self-read"),
    )
    .await;

    let read_wake = cli_ok(
        &flow,
        &env_b,
        "sessions.read",
        json!({"sessionId": id_b, "deliveryId": wake_id}),
        None,
    )
    .await;
    let wake_text = read_wake["text"].as_str().unwrap_or_default();
    assert!(
        wake_text.contains("VALID_SELF_FINDING") && wake_text.contains("Parent self wake"),
        "self sessions.read for valid wake must keep surviving entries: {read_wake}"
    );
    assert!(
        !wake_text.contains("REVOKED_SELF_FINDING"),
        "self sessions.read for valid wake must exclude revoked queued finding: {read_wake}"
    );

    let (read_revoked, revoked_ok) = cli(
        &flow,
        &env_b,
        "sessions.read",
        json!({"sessionId": id_b, "deliveryId": revoked_id}),
        None,
    )
    .await;
    assert!(
        !revoked_ok && read_revoked["code"] == "not_found",
        "self sessions.read for revoked queued deliveryId must return not_found: {read_revoked}"
    );
    assert!(
        !read_revoked.to_string().contains("REVOKED_SELF_FINDING"),
        "self sessions.read error must not leak revoked body: {read_revoked}"
    );

    let read_page = cli_ok(
        &flow,
        &env_b,
        "sessions.read",
        json!({"sessionId": id_b}),
        None,
    )
    .await;
    assert!(
        read_page.to_string().contains("Worker B delivered history"),
        "self ordinary sessions.read must preserve delivered turn history: {read_page}"
    );
    assert!(
        !read_page.to_string().contains("REVOKED_SELF_FINDING"),
        "self ordinary sessions.read must not leak revoked body: {read_page}"
    );

    release(&flow, "agents.child_running");
    release(&flow, "agents.tab_turn");
    release(&flow, "agents.parent_turn");
}
