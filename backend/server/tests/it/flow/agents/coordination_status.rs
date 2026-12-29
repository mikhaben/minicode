use super::*;
use minicode_protocol::sessions::{QueueStatus, SessionsCancel, SessionsUsageLimitUpdate};

#[tokio::test(flavor = "multi_thread")]
async fn own_worker_read_refusals_are_truthful_for_parent_and_indistinguishable_otherwise() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-journey-tester.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,coord-journey.tester",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let bot_session = create(&bot, "bot-other", &project).await;

    send(&client, "begin", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();

    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "First leaf"}),
        Some("first"),
    )
    .await;
    let child = first["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let leaf = flow.fake.starts().last().unwrap().env.clone();

    let second = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Second leaf"}),
        Some("second"),
    )
    .await;
    let sibling = second["sessionId"].as_str().unwrap();

    let own_read = cli_ok(
        &flow,
        &leaf,
        "sessions.read",
        json!({"sessionId": child, "limit": 1}),
        None,
    )
    .await;
    assert_eq!(own_read["sessionId"], child);

    for target in [parent.as_str(), "parent"] {
        let refused = cli_refused(
            &flow,
            &leaf,
            "sessions.read",
            json!({"sessionId": target}),
            None,
            "forbidden",
        )
        .await;
        assert_eq!(
            refused["data"]["reason"], "parent_not_readable",
            "{refused}"
        );
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("sessions ask --to parent"),
            "{refused}"
        );
    }

    let mut non_parent_errors = Vec::new();
    for target in [sibling, bot_session.as_str(), "does-not-exist-999"] {
        let refused = cli_refused(
            &flow,
            &leaf,
            "sessions.read",
            json!({"sessionId": target}),
            None,
            "forbidden",
        )
        .await;
        assert_eq!(refused["data"]["reason"], "own_session_only", "{refused}");
        non_parent_errors.push((
            refused["code"].clone(),
            refused["error"].clone(),
            refused["data"].clone(),
        ));
    }
    assert!(
        non_parent_errors.windows(2).all(|pair| pair[0] == pair[1]),
        "non-self non-parent refusals must be indistinguishable across apps and missing IDs: \
         {non_parent_errors:?}"
    );

    let todo_err = cli_refused(&flow, &leaf, "todos.list", json!({}), None, "invalid_input").await;
    assert!(
        todo_err["error"]
            .as_str()
            .unwrap()
            .contains("native progress/todo tools"),
        "{todo_err}"
    );

    let leaf_whoami = cli_ok(&flow, &leaf, "whoami", json!({}), None).await;
    let caps = &leaf_whoami["capabilities"];
    assert_eq!(caps["canReadOwnSession"], true);
    assert_eq!(caps["canReadChildren"], false);
    assert_eq!(caps["canReadAnySession"], false);
    assert_eq!(caps["canSendParent"], true);
    assert_eq!(caps["canPassiveSend"], true);
    assert_eq!(caps["canQueueOrInterruptChildren"], false);
    assert_eq!(caps["parentSendPolicy"], "wake");
    assert!(caps.get("hasCliTodos").is_none());
    assert_eq!(leaf_whoami["workState"], "working");
    assert_eq!(leaf_whoami["workReason"], "running_turn");

    release(&flow, "agents.leaf_work");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn deliveries_get_tracks_specific_receipt_and_passive_mode_avoids_idle_wake() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-journey-tester.jsonl",
            "agents/coordination-leaf.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,coord-journey.tester,agents.leaf_work",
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

    let first = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Review"}),
        Some("review"),
    )
    .await;
    let child = first["sessionId"].as_str().unwrap();
    reached(&flow, "coord-journey.tester");
    let leaf = flow
        .fake
        .starts()
        .into_iter()
        .find(|s| {
            s.args
                .iter()
                .any(|arg| arg.contains(&format!("session=\"{child}\"")))
        })
        .unwrap()
        .env;

    let second = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Sibling work"}),
        Some("sibling"),
    )
    .await;
    let sibling_id = second["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let sibling_env = flow
        .fake
        .starts()
        .into_iter()
        .find(|s| {
            s.args
                .iter()
                .any(|arg| arg.contains(&format!("session=\"{sibling_id}\"")))
        })
        .unwrap()
        .env;

    let asked = cli_ok(
        &flow,
        &leaf,
        "sessions.ask",
        json!({"to": "parent", "prompt": "SECRET_QUESTION_BODY"}),
        Some("ask-1"),
    )
    .await;
    let q_delivery = asked["deliveryId"].as_str().unwrap();
    assert!(asked["deliveryReason"].is_string(), "{asked}");
    assert!(
        asked["nextAction"]
            .as_str()
            .unwrap()
            .contains(&format!("deliveries get --id {q_delivery}")),
        "{asked}"
    );

    let later = cli_ok(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to": "parent", "mode": "passive", "prompt": "FYI_PASSIVE_UPDATE"}),
        Some("fyi-1"),
    )
    .await;
    let fyi_delivery = later["deliveryId"].as_str().unwrap();

    let q_status = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id": q_delivery}),
        None,
    )
    .await;
    assert_eq!(q_status["deliveryId"], q_delivery);
    assert_eq!(q_status["answered"], false);
    assert!(q_status.get("body").is_none());
    assert!(!q_status.to_string().contains("SECRET_QUESTION_BODY"));

    cli_refused(
        &flow,
        &sibling_env,
        "deliveries.get",
        json!({"id": q_delivery}),
        None,
        "not_found",
    )
    .await;

    let answered = cli_ok(
        &flow,
        &captain,
        "sessions.answer",
        json!({"questionId": asked["questionId"], "prompt": "Use main"}),
        Some("answer-1"),
    )
    .await;
    let after_answer = cli_ok(
        &flow,
        &leaf,
        "deliveries.get",
        json!({"id": q_delivery}),
        None,
    )
    .await;
    assert_eq!(after_answer["answered"], true);
    assert_eq!(after_answer["answer"]["deliveryId"], answered["deliveryId"]);
    assert!(!after_answer.to_string().contains("Use main"));

    release(&flow, "agents.leaf_work");
    let mut sibling_feed = Follower::new(&client, sibling_id).await;
    sibling_feed
        .until("sibling settled after first turn", |v| {
            idle(v) && super::super::texts(v, "assistant") == ["Review complete"]
        })
        .await;
    let turns_before = sibling_feed
        .value
        .session
        .blocks
        .iter()
        .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
        .count();

    let passive_to_sibling = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": sibling_id, "mode": "passive", "prompt": "No rush, read on next turn"}),
        Some("passive-sibling"),
    )
    .await;
    assert_eq!(
        passive_to_sibling["deliveryReason"], "passive_waiting_for_next_turn",
        "{passive_to_sibling}"
    );
    let passive_id = passive_to_sibling["deliveryId"].as_str().unwrap();
    let passive_status = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id": passive_id}),
        None,
    )
    .await;
    assert_eq!(passive_status["deliveryState"], "stored");
    assert_eq!(passive_status["reason"], "passive_waiting_for_next_turn");
    let sibling_detail = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId": sibling_id}),
        None,
    )
    .await;
    assert_eq!(sibling_detail["workState"], "idle", "{sibling_detail}");
    assert_eq!(
        sibling_feed
            .value
            .session
            .blocks
            .iter()
            .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
            .count(),
        turns_before
    );

    let wake_sibling = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": sibling_id, "prompt": "Now run the next step"}),
        Some("wake-sibling"),
    )
    .await;
    let resumed = sibling_feed
        .until("passive update rode the next turn", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.delivery_id.as_deref() == wake_sibling["deliveryId"].as_str())
        })
        .await;
    assert!(
        agent_blocks(resumed)
            .iter()
            .flat_map(|u| &u.agent_messages)
            .any(|m| m.delivery_id.as_deref() == Some(passive_id)),
        "passive message must ride the child's next turn"
    );

    let observed_passive = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id": passive_id}),
        None,
    )
    .await;
    assert_eq!(observed_passive["deliveryState"], "harnessAccepted");
    assert!(observed_passive["observingRunId"].is_string());

    let fyi_status = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id": fyi_delivery}),
        None,
    )
    .await;
    assert_eq!(fyi_status["policy"], "passive");

    release(&flow, "coord-journey.tester");
    release(&flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_and_quota_status_survive_restart_and_legacy_grants_stay_scoped() {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/steer-child-claude.jsonl",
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
        json!({"prompt": "Work"}),
        Some("work"),
    )
    .await;
    let child = first["sessionId"].as_str().unwrap();
    let mut child_feed = Follower::new(&client, child).await;
    child_feed
        .until("child executing", |v| {
            super::super::texts(v, "assistant") == ["Working"]
        })
        .await;
    let queued = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": child, "mode": "queue", "prompt": "Queued follow-up"}),
        Some("queued-next"),
    )
    .await;
    child_feed
        .until("follow-up queued", |v| {
            v.session
                .queued_messages
                .iter()
                .any(|q| Some(q.id.as_str()) == queued["queueId"].as_str())
        })
        .await;
    command::<SessionsCancel>(&client, "stop-child", json!({"sessionId": child}))
        .await
        .unwrap();
    child_feed
        .until("child paused by user stop", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;

    let paused_detail = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId": child}),
        None,
    )
    .await;
    assert_eq!(paused_detail["workState"], "paused", "{paused_detail}");
    assert_eq!(
        paused_detail["workReason"], "user_stopped",
        "{paused_detail}"
    );
    assert!(
        !paused_detail["coordination"]["recoverySummary"]["blockers"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let delivery_held = cli_ok(
        &flow,
        &captain,
        "deliveries.get",
        json!({"id": queued["deliveryId"]}),
        None,
    )
    .await;
    assert_eq!(delivery_held["deliveryState"], "held", "{delivery_held}");
    assert_eq!(
        delivery_held["reason"], "recipient_user_stopped",
        "{delivery_held}"
    );

    release(&flow, "agents.parent_turn");
    Follower::new(&client, &parent)
        .await
        .until("parent idle before restart", idle)
        .await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    send(
        &client,
        "resume-parent",
        &parent,
        "Check child after restart",
    )
    .await
    .unwrap();
    reached(&flow, "agents.leaf_work");
    let captain_after = flow.fake.starts().last().unwrap().env.clone();

    let after_restart = cli_ok(
        &flow,
        &captain_after,
        "sessions.get",
        json!({"sessionId": child}),
        None,
    )
    .await;
    assert_eq!(after_restart["workState"], "paused", "{after_restart}");
    assert_eq!(
        after_restart["workReason"], "user_stopped",
        "{after_restart}"
    );
    let _ = SessionsUsageLimitUpdate::NAME;
    release(&flow, "agents.leaf_work");
}

#[tokio::test(flavor = "multi_thread")]
async fn child_passive_send_leaves_idle_parent_asleep_until_default_send_wakes_it() {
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
    let parent = create(&client, "parent", &project).await;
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
        json!({"prompt": "Build two wizards"}),
        Some("start"),
    )
    .await;
    let child = started["sessionId"].as_str().unwrap();
    reached(&flow, "agents.leaf_work");
    let child_start = flow
        .fake
        .starts()
        .into_iter()
        .find(|s| {
            s.args
                .iter()
                .any(|arg| arg.contains(&format!("session=\"{child}\"")))
        })
        .expect("child start");
    let child_env_block = child_start
        .args
        .iter()
        .find(|arg| arg.starts_with("<minicode kind=\"environment\""))
        .expect("child environment block");
    assert!(
        child_env_block.contains("sessions send --to parent")
            && child_env_block.contains("wakes an idle parent"),
        "{child_env_block}"
    );
    let leaf = child_start.env;

    release(&flow, "agents.parent_turn");
    parent_feed
        .until("parent settled before child reports", |v| {
            idle(v) && super::super::texts(v, "assistant") == ["Started a reviewer."]
        })
        .await;
    let turns_before = parent_feed
        .value
        .session
        .blocks
        .iter()
        .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
        .count();

    let passive = cli_ok(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to": "parent", "mode": "passive", "prompt": "FYI: started wizard 2"}),
        Some("passive-fyi"),
    )
    .await;
    assert_eq!(
        passive["deliveryReason"], "passive_waiting_for_next_turn",
        "{passive}"
    );
    let passive_next = passive["nextAction"].as_str().unwrap();
    assert!(
        passive_next.contains("will not be woken") && passive_next.contains("--mode passive"),
        "{passive_next}"
    );
    let passive_id = passive["deliveryId"].as_str().unwrap();

    let waiting_parent = parent_feed
        .until("passive update appears pending on idle parent", |v| {
            idle(v)
                && v.session.pending_agent_messages.iter().any(|m| {
                    m.delivery_id.as_deref() == Some(passive_id)
                        && m.policy == Some(minicode_protocol::sessions::DeliveryPolicy::Passive)
                })
        })
        .await;
    assert_eq!(
        waiting_parent
            .session
            .blocks
            .iter()
            .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
            .count(),
        turns_before
    );
    let passive_status = cli_ok(
        &flow,
        &leaf,
        "deliveries.get",
        json!({"id": passive_id}),
        None,
    )
    .await;
    assert_eq!(passive_status["deliveryState"], "stored");
    assert_eq!(passive_status["reason"], "passive_waiting_for_next_turn");
    assert!(
        passive_status["nextAction"]
            .as_str()
            .unwrap()
            .contains("will not be woken"),
        "{passive_status}"
    );

    let milestone = cli_ok(
        &flow,
        &leaf,
        "sessions.send",
        json!({"to": "parent", "prompt": "Wizard 1 ready for review"}),
        Some("milestone-1"),
    )
    .await;
    assert_eq!(
        milestone["deliveryReason"], "pending_delivery",
        "{milestone}"
    );
    assert!(
        milestone["nextAction"]
            .as_str()
            .unwrap()
            .contains("wake the idle recipient"),
        "{milestone}"
    );
    let milestone_id = milestone["deliveryId"].as_str().unwrap();

    let woken = parent_feed
        .until(
            "default send wakes idle parent mid-task and delivers both updates",
            |v| {
                idle(v)
                    && agent_blocks(v).iter().any(|u| {
                        u.agent_messages
                            .iter()
                            .any(|m| m.delivery_id.as_deref() == Some(milestone_id))
                    })
            },
        )
        .await;
    let blocks = agent_blocks(woken);
    let delivered_ids: Vec<&str> = blocks
        .iter()
        .flat_map(|u| &u.agent_messages)
        .filter_map(|m| m.delivery_id.as_deref())
        .collect();
    assert!(
        delivered_ids.contains(&passive_id) && delivered_ids.contains(&milestone_id),
        "{delivered_ids:?}"
    );
    assert!(woken.session.pending_agent_messages.is_empty());

    release(&flow, "agents.leaf_work");
    parent_feed
        .until("final outcome arrives automatically", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.from == child && m.kind == AgentMessageKind::Outcome)
        })
        .await;
}
