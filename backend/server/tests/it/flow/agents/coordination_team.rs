use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn teamed_siblings_share_summaries_exchange_passive_handoffs_and_isolate_outsiders() {
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/coordination-journey-tester.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/tab.jsonl",
            "agents/wake-report-child.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,coord-journey.tester,agents.child_running,agents.tab_turn,agents.child_turn",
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

    let env_for = |flow: &Flow, id: &str| {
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
    };

    let ungrouped = cli_ok(&flow, &captain, "whoami", json!({}), None).await;
    assert_eq!(ungrouped["capabilities"]["canUseTeam"], false);
    let worker_a = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker A private brief", "name": "Worker A", "team": "core"}),
        Some("start-a"),
    )
    .await;
    assert_eq!(worker_a["team"], "core");
    let id_a = worker_a["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.leaf_work");
    let env_a = env_for(&flow, &id_a);

    let worker_b = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Worker B private brief", "name": "Worker B", "team": "core"}),
        Some("start-b"),
    )
    .await;
    assert_eq!(worker_b["team"], "core");
    let id_b = worker_b["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "coord-journey.tester");
    let env_b = env_for(&flow, &id_b);

    let reviewer = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Independent reviewer", "name": "Reviewer"}),
        Some("start-rev"),
    )
    .await;
    assert!(reviewer.get("team").is_none());
    let id_rev = reviewer["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.child_running");
    let env_rev = env_for(&flow, &id_rev);

    let outsider = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Other team worker", "name": "Outsider", "team": "other"}),
        Some("start-out"),
    )
    .await;
    let id_out = outsider["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.tab_turn");
    let env_out = env_for(&flow, &id_out);

    let (parent_help, ok) = cli_args(&flow, &captain, &["help", "team"]).await;
    assert!(ok, "{parent_help}");
    let commands = parent_help["result"]["commands"].as_array().unwrap();
    assert_eq!(
        commands
            .iter()
            .map(|cmd| cmd["command"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["team list", "team read"]
    );
    let whoami_a = cli_ok(&flow, &env_a, "whoami", json!({}), None).await;
    assert_eq!(whoami_a["team"], "core");
    assert_eq!(whoami_a["capabilities"]["canUseTeam"], true);

    let whoami_rev = cli_ok(&flow, &env_rev, "whoami", json!({}), None).await;
    assert!(whoami_rev.get("team").is_none());
    assert_eq!(whoami_rev["capabilities"]["canUseTeam"], false);
    let (rev_help, ok) = cli_args(&flow, &env_rev, &["help"]).await;
    assert!(ok);
    assert!(
        !rev_help["result"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["command"]
                .as_str()
                .is_some_and(|n| n.starts_with("team "))),
        "isolated reviewer help must omit team commands: {rev_help}"
    );
    for command in [vec!["help", "team"], vec!["help", "team", "send"]] {
        let (help, ok) = cli_args(&flow, &env_rev, &command).await;
        assert!(!ok, "{help}");
    }
    let rev_list = cli_refused(&flow, &env_rev, "team.list", json!({}), None, "forbidden").await;
    assert_eq!(rev_list["data"]["reason"], "not_in_team");
    cli_refused(
        &flow,
        &env_rev,
        "team.send",
        json!({"to": id_a, "prompt": "Sneak in"}),
        Some("rev-sneak"),
        "not_found",
    )
    .await;

    cli_refused(
        &flow,
        &env_out,
        "team.send",
        json!({"to": id_a, "prompt": "Cross-team"}),
        Some("out-cross"),
        "not_found",
    )
    .await;
    cli_refused(
        &flow,
        &env_out,
        "team.list",
        json!({"team": "core"}),
        None,
        "not_found",
    )
    .await;

    let too_long = cli_refused(
        &flow,
        &env_a,
        "team.update",
        json!({"summary": "x".repeat(600)}),
        Some("too-long"),
        "limit",
    )
    .await;
    assert!(
        too_long["error"]
            .as_str()
            .unwrap()
            .contains("team_summary_bytes=512, asked for 600"),
        "{too_long}"
    );

    let updated_a = cli_ok(
        &flow,
        &env_a,
        "team.update",
        json!({
            "summary": "Finished auth token refactor",
            "commit": "abc1234",
            "dependencies": ["schema-freeze"],
            "claims": ["backend/src/auth"],
            "checks": {
                "status": "pass",
                "summary": "unit tests green",
                "command": "cargo nextest"
            }
        }),
        Some("upd-a"),
    )
    .await;
    assert_eq!(updated_a["team"], "core");
    assert_eq!(updated_a["overlaps"], json!([]));

    let updated_b = cli_ok(
        &flow,
        &env_b,
        "team.update",
        json!({
            "summary": "Updating token verifier",
            "claims": ["backend/src/auth/verify.rs"]
        }),
        Some("upd-b"),
    )
    .await;
    assert_eq!(updated_b["overlaps"].as_array().unwrap().len(), 1);
    assert_eq!(updated_b["overlaps"][0]["path"], "backend/src/auth");

    cli_refused(
        &flow,
        &env_a,
        "sessions.read",
        json!({"sessionId": id_b}),
        None,
        "forbidden",
    )
    .await;
    cli_refused(
        &flow,
        &env_a,
        "sessions.send",
        json!({"to": id_b, "prompt": "Escalate"}),
        Some("esc-send"),
        "forbidden",
    )
    .await;
    cli_refused(
        &flow,
        &env_a,
        "sessions.stop",
        json!({"sessionId": id_b}),
        Some("esc-stop"),
        "forbidden",
    )
    .await;

    let live_ask = cli_ok(
        &flow,
        &env_a,
        "team.ask",
        json!({"to": id_b, "prompt": "Live peer check?"}),
        Some("live-q1"),
    )
    .await;
    let live_qid = live_ask["questionId"].as_str().unwrap().to_owned();
    let b_read_live = cli_ok(&flow, &env_b, "team.read", json!({"id": live_qid}), None).await;
    assert_eq!(b_read_live["body"], "Live peer check?");
    let b_answer_input = json!({"questionId": live_qid, "prompt": "Use invalid_input"});
    let b_answered = cli_ok(
        &flow,
        &env_b,
        "sessions.answer",
        b_answer_input.clone(),
        Some("live-ans-1"),
    )
    .await;
    assert_eq!(
        cli_ok(
            &flow,
            &env_b,
            "sessions.answer",
            b_answer_input,
            Some("live-ans-1")
        )
        .await,
        b_answered
    );
    let a_delivery = cli_ok(
        &flow,
        &env_a,
        "deliveries.get",
        json!({"id": live_qid}),
        None,
    )
    .await;
    assert_eq!(a_delivery["answered"], true);
    assert_eq!(a_delivery["answer"]["deliveryId"], b_answered["deliveryId"]);
    let a_read_ans = cli_ok(
        &flow,
        &env_a,
        "team.read",
        json!({"id": b_answered["deliveryId"]}),
        None,
    )
    .await;
    assert_eq!(a_read_ans["body"], "Use invalid_input");

    release(&flow, "coord-journey.tester");
    let mut feed_b = Follower::new(&client, &id_b).await;
    feed_b.until("worker B settled idle", idle).await;
    let turns_b_before = feed_b
        .value
        .session
        .blocks
        .iter()
        .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
        .count();

    let handoff_input = json!({"to": id_b, "prompt": "Commit abc1234 ready for verify"});
    let handoff = cli_ok(
        &flow,
        &env_a,
        "team.send",
        handoff_input.clone(),
        Some("handoff-1"),
    )
    .await;
    assert_eq!(handoff["deliveryState"], "stored");
    assert_eq!(handoff["deliveryReason"], "passive_waiting_for_next_turn");
    assert_eq!(
        cli_ok(&flow, &env_a, "team.send", handoff_input, Some("handoff-1")).await,
        handoff
    );
    let handoff_id = handoff["deliveryId"].as_str().unwrap().to_owned();

    let peer_ask = cli_ok(
        &flow,
        &env_a,
        "team.ask",
        json!({"to": id_b, "prompt": "Which error code?"}),
        Some("peer-q1"),
    )
    .await;
    assert_eq!(peer_ask["deliveryReason"], "passive_waiting_for_next_turn");
    let peer_qid = peer_ask["questionId"].as_str().unwrap().to_owned();

    assert_eq!(
        feed_b
            .value
            .session
            .blocks
            .iter()
            .filter(|b| matches!(&***b, Block::User(u) if u.turn.is_some()))
            .count(),
        turns_b_before,
        "team send/ask must never wake an idle teammate"
    );

    let delivery_view = cli_ok(
        &flow,
        &env_a,
        "deliveries.get",
        json!({"id": handoff_id}),
        None,
    )
    .await;
    assert_eq!(delivery_view["deliveryState"], "stored");
    assert_eq!(delivery_view["reason"], "passive_waiting_for_next_turn");
    assert!(delivery_view.get("body").is_none());

    let listed_a = cli_ok(&flow, &env_a, "team.list", json!({}), None).await;
    assert_eq!(listed_a["teams"].as_array().unwrap().len(), 1);
    assert_eq!(listed_a["teams"][0]["members"].as_array().unwrap().len(), 2);
    assert!(
        !listed_a.to_string().contains("Worker B private brief"),
        "team list must not expose private parent prompts"
    );

    let parent_teams = cli_ok(&flow, &captain, "team.list", json!({}), None).await;
    assert_eq!(parent_teams["teams"].as_array().unwrap().len(), 2);
    let parent_read = cli_ok(
        &flow,
        &captain,
        "team.read",
        json!({"id": handoff_id}),
        None,
    )
    .await;
    assert_eq!(parent_read["body"], "Commit abc1234 ready for verify");

    let rev_read_real = cli_refused(
        &flow,
        &env_rev,
        "team.read",
        json!({"id": handoff_id}),
        None,
        "forbidden",
    )
    .await;
    assert_eq!(rev_read_real["data"]["reason"], "not_in_team");
    let rev_read_fake = cli_refused(
        &flow,
        &env_rev,
        "team.read",
        json!({"id": "team:missing:fake"}),
        None,
        "forbidden",
    )
    .await;
    assert_eq!(rev_read_fake["data"]["reason"], "not_in_team");
    cli_refused(
        &flow,
        &env_out,
        "team.read",
        json!({"id": handoff_id}),
        None,
        "not_found",
    )
    .await;

    let parent_get_a = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId": id_a}),
        None,
    )
    .await;
    assert_eq!(parent_get_a["team"], "core");
    assert_eq!(parent_get_a["coordination"]["openQuestions"], json!([]));

    let parent_whoami = cli_ok(&flow, &captain, "whoami", json!({}), None).await;
    assert!(
        parent_whoami["coordination"]["recoverySummary"]["teams"]
            .as_array()
            .is_some_and(|teams| teams
                .iter()
                .any(|t| t["team"] == "core" && t["overlapCount"] == 1)),
        "{parent_whoami}"
    );

    cli_refused(
        &flow,
        &env_rev,
        "sessions.answer",
        json!({"questionId": peer_qid, "prompt": "Hijack"}),
        Some("hijack"),
        "not_found",
    )
    .await;

    flow.daemon.stop();
    flow.daemon.restart();
    let _client = flow.daemon.connect().await;
    reached(&flow, "agents.child_turn");
    let captain_after = env_for(&flow, &parent);
    let after_restart = cli_ok(
        &flow,
        &captain_after,
        "team.list",
        json!({"team": "core"}),
        None,
    )
    .await;
    assert_eq!(
        after_restart["teams"][0]["overlaps"][0]["path"],
        "backend/src/auth"
    );
    assert_eq!(
        after_restart["teams"][0]["members"][0]["selfReported"]["commit"],
        "abc1234"
    );
    assert!(
        after_restart["teams"][0]["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["deliveryId"] == handoff_id)
    );
    release(&flow, "agents.child_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn team_revocation_prevents_late_delivery_and_operator_minibot_stay_refused() {
    let flow = Flow::with_fake(
        Fake::claude(&[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/legacy-child-claude.jsonl",
            "agents/operator.jsonl",
            "agents/operator-second.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.leaf_work,agents.child_running,agents.operator_turn,agents.second_turn",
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

    let env_for = |flow: &Flow, id: &str| {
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
    };

    let ungrouped = cli_ok(&flow, &captain, "whoami", json!({}), None).await;
    assert_eq!(ungrouped["capabilities"]["canUseTeam"], false);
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
    reached(&flow, "agents.child_running");
    let mut feed_b = Follower::new(&client, &id_b).await;
    release(&flow, "agents.child_running");
    feed_b.until("worker B idle after turn 1", idle).await;

    let sent = cli_ok(
        &flow,
        &env_a,
        "team.send",
        json!({"to": id_b, "prompt": "REVOKED_PEER_HANDOFF"}),
        Some("revoked-msg"),
    )
    .await;
    assert_eq!(sent["deliveryState"], "stored");
    assert_eq!(sent["deliveryReason"], "passive_waiting_for_next_turn");
    let revoked_id = sent["deliveryId"].as_str().unwrap().to_owned();

    release(&flow, "agents.leaf_work");
    let mut feed_a = Follower::new(&client, &id_a).await;
    feed_a.until("worker A idle", idle).await;

    cli_ok(
        &flow,
        &captain,
        "sessions.archive",
        json!({"sessionId": id_a}),
        Some("archive-a"),
    )
    .await;

    let wake_b = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": id_b, "prompt": "Start turn 2 after revocation"}),
        Some("wake-b"),
    )
    .await;
    let after_b = feed_b
        .until("worker B completes turn 2", |v| {
            idle(v)
                && agent_blocks(v)
                    .iter()
                    .flat_map(|u| &u.agent_messages)
                    .any(|m| m.delivery_id.as_deref() == wake_b["deliveryId"].as_str())
        })
        .await;
    assert!(
        !agent_blocks(after_b)
            .iter()
            .flat_map(|u| &u.agent_messages)
            .any(|m| m.delivery_id.as_deref() == Some(revoked_id.as_str())
                || m.body.contains("REVOKED_PEER_HANDOFF")),
        "revoked peer content must not be delivered to a later turn"
    );

    let op_id = create(&client, "op", &project).await;
    command::<SessionsSetAgentMode>(
        &client,
        "op-mode",
        json!({"sessionId": op_id, "mode": "operator"}),
    )
    .await
    .unwrap();
    send(&client, "op-go", &op_id, "Tidy every project")
        .await
        .unwrap();
    reached(&flow, "agents.operator_turn");
    let op_env = env_for(&flow, &op_id);
    cli_refused(&flow, &op_env, "team.list", json!({}), None, "forbidden").await;
    cli_refused(
        &flow,
        &op_env,
        "sessions.start",
        json!({"prompt": "Tab", "team": "core"}),
        Some("op-team"),
        "forbidden",
    )
    .await;

    let bot = flow.daemon.connect_app(MINIBOT).await;
    let bot_project = flow.open_project(&bot).await;
    let bot_id = create(&bot, "bot", &bot_project).await;
    send(&bot, "bot-go", &bot_id, "Tidy every project")
        .await
        .unwrap();
    reached(&flow, "agents.second_turn");
    let bot_env = env_for(&flow, &bot_id);
    let bot_team = cli_refused(&flow, &bot_env, "team.list", json!({}), None, "forbidden").await;
    assert_eq!(bot_team["data"]["reason"], "minicode_app_only");
    cli_refused(
        &flow,
        &bot_env,
        "sessions.start",
        json!({"prompt": "Child", "team": "core"}),
        Some("bot-team"),
        "invalid_input",
    )
    .await;

    release(&flow, "agents.second_turn");
    release(&flow, "agents.operator_turn");
    release(&flow, "agents.parent_turn");
}
