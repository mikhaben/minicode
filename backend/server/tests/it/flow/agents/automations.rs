use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn ac3_a_supervised_bot_manages_automations_that_target_itself() {
    let fake = Fake::claude(&[
        "agents/bot-automations.jsonl",
        "agents/operator-second.jsonl",
    ]);
    let points = HELD_TURNS.join(",");
    let env = [
        ("MINICODE_TEST_PAUSE", points.as_str()),
        crate::automations::DIRECT,
    ];
    let flow = Flow::with_fake(fake, &env);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&bot).await;
    let (session, env) = held_turn(&flow, &bot, &project, "create-bot", "orchestrate", 1).await;

    let (help, ok) = cli(&flow, &env, "help", json!({}), None).await;
    assert!(ok, "{help}");
    let listed_help = help.to_string();
    for command in [
        "automations list",
        "automations save",
        "automations delete",
        "automations run",
    ] {
        assert!(
            listed_help.contains(&format!("minicode-cli {command}")),
            "{command}: {help}"
        );
    }
    let save = json!({ "name": "Morning brief", "prompt": "Summarize my inbox",
        "scheduleKind": "weekdays", "time": "08:30" });
    let (saved, ok) = cli(&flow, &env, "automations.save", save, Some("save-1")).await;
    assert!(ok, "{saved}");
    let automation = &saved["result"];
    let id = automation["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("agent-"), "{automation}");
    assert_eq!(automation["targetSessionId"], json!(session));
    assert_eq!(automation["cwd"], json!(project.cwd));
    assert_eq!(automation["reuseSession"], json!(false));
    assert_eq!(automation["workspaceMode"], json!("current"));
    assert_eq!(automation["runtimeMode"], json!("supervised"));
    assert_eq!(automation["missedRunGraceMinutes"], json!(720));
    assert_eq!(automation["enabled"], json!(true));
    let triggers = automation["triggers"].as_array().unwrap();
    assert_eq!(triggers.len(), 1, "{automation}");
    assert_eq!(triggers[0]["kind"], "time");
    assert_eq!(triggers[0]["scheduleKind"], "weekdays");
    assert_eq!(triggers[0]["time"], "08:30");
    let (list, ok) = cli(&flow, &env, "automations.list", json!({}), None).await;
    assert!(ok, "{list}");
    assert_eq!(list["result"]["automations"][0]["id"], json!(id), "{list}");

    let (_, other_env) = held_turn(&flow, &bot, &project, "create-other", "orchestrate", 2).await;
    let (other_list, ok) = cli(&flow, &other_env, "automations.list", json!({}), None).await;
    assert!(ok, "{other_list}");
    assert_eq!(other_list["result"]["automations"], json!([]));
    for (action, request) in [
        ("automations.delete", "other-delete"),
        ("automations.run", "other-run"),
    ] {
        let (reply, ok) = cli(
            &flow,
            &other_env,
            action,
            json!({ "id": id }),
            Some(request),
        )
        .await;
        assert!(!ok, "{action}: {reply}");
        assert_eq!(reply["code"], "not_found", "{action}: {reply}");
    }

    let mut follower = Follower::new(&bot, &session).await;
    let (run, ok) = cli(
        &flow,
        &env,
        "automations.run",
        json!({ "id": id }),
        Some("run-1"),
    )
    .await;
    assert!(ok, "{run}");
    assert_eq!(run["result"]["sessionId"], json!(session));
    let routine = format!(
        "<minicode kind=\"automation\" name=\"Morning brief\" id=\"{id}\">\nSummarize my inbox\n</minicode>"
    );
    follower
        .until("the routine waits in the bot's queue", |value| {
            value.session.queued_messages.iter().any(|message| {
                message.text == routine && message.agent_messages[0].automation.is_some()
            })
        })
        .await;
    let (deleted, ok) = cli(
        &flow,
        &env,
        "automations.delete",
        json!({ "id": id }),
        Some("delete-1"),
    )
    .await;
    assert!(ok, "{deleted}");
    let (list, ok) = cli(&flow, &env, "automations.list", json!({}), None).await;
    assert!(ok, "{list}");
    assert_eq!(list["result"]["automations"], json!([]));

    for point in HELD_TURNS {
        release(&flow, point);
    }
    let value = follower
        .until("the routine's turn ran in the bot's session", |value| {
            idle(value) && super::super::texts(value, "assistant").len() == 2
        })
        .await;
    assert_eq!(
        super::super::texts(value, "user"),
        ["Tidy every project".to_owned(), routine]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ac2_a_minicode_agent_manages_automations_and_runs_them_in_a_new_session() {
    let fake = Fake::claude(&[
        "agents/operator-full.jsonl",
        "agents/operator-second.jsonl",
        "automations/any-turn.jsonl",
    ]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &HELD_TURNS.join(","))]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (session, env) =
        super::super::held_full_turn(&flow, &client, &project, "create-code", "orchestrate", 1)
            .await;
    let (help, ok) = cli(&flow, &env, "help", json!({}), None).await;
    assert!(ok, "{help}");
    for command in [
        "automations list",
        "automations get",
        "automations save",
        "automations delete",
        "automations run",
        "automations runs",
    ] {
        assert!(help.to_string().contains(command), "{command}: {help}");
    }

    let (_, own_env) = held_turn(&flow, &client, &project, "create-own", "off", 2).await;
    let reply = cli_refused(
        &flow,
        &own_env,
        "automations.save",
        daily("Nightly"),
        Some("save-own"),
        "forbidden",
    )
    .await;
    assert_eq!(reply["data"]["permission"], "start-agents", "{reply}");

    let saved = cli_ok(
        &flow,
        &env,
        "automations.save",
        daily("Nightly"),
        Some("save-1"),
    )
    .await;
    let id = saved["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("agent-"), "{saved}");
    assert_eq!(saved.get("targetSessionId"), None, "{saved}");
    assert_eq!(saved["creatorSessionId"], json!(session), "{saved}");
    assert_eq!(saved["runtimeMode"], "full-access", "{saved}");
    assert_eq!(saved["cwd"], json!(project.cwd), "{saved}");

    let got = cli_ok(&flow, &env, "automations.get", json!({ "id": id }), None).await;
    assert_eq!(got, saved);
    let listed = cli_ok(&flow, &env, "automations.list", json!({}), None).await;
    assert_eq!(listed["automations"], json!([saved]));

    let paused = cli_ok(
        &flow,
        &env,
        "automations.save",
        json!({ "id": id, "enabled": false }),
        Some("pause-1"),
    )
    .await;
    assert_eq!(paused["enabled"], false, "{paused}");
    assert_eq!(paused.get("nextRunAt"), None, "{paused}");
    for field in [
        "name",
        "prompt",
        "harness",
        "model",
        "cwd",
        "workspaceMode",
        "runtimeMode",
        "triggers",
        "scheduleKind",
        "time",
        "missedRunGraceMinutes",
        "creatorSessionId",
        "createdAt",
    ] {
        assert_eq!(paused[field], saved[field], "{field}: {paused}");
    }

    let run = cli_ok(
        &flow,
        &env,
        "automations.run",
        json!({ "id": id }),
        Some("run-1"),
    )
    .await;
    let started = run["sessionId"].as_str().unwrap().to_owned();
    assert_ne!(started, session, "{run}");
    let again = cli_ok(
        &flow,
        &env,
        "automations.run",
        json!({ "id": id }),
        Some("run-1"),
    )
    .await;
    assert_eq!(again, run, "a replay answers as the first call did");
    let mut follower = Follower::new(&client, &started).await;
    let value = follower.until("the run's turn", idle).await;
    assert_eq!(super::super::texts(value, "user"), ["Check the news"]);
    let runs = cli_ok(&flow, &env, "automations.runs", json!({ "id": id }), None).await;
    assert_eq!(runs["runs"].as_array().unwrap().len(), 1, "{runs}");
    assert_eq!(runs["runs"][0]["id"], run["id"], "{runs}");
    assert_eq!(runs["runs"][0].get("prompt"), None, "{runs}");

    let own = cli_ok(
        &flow,
        &env,
        "automations.save",
        with(daily("Mine"), json!({ "target": "self" })),
        Some("save-self"),
    )
    .await;
    assert_eq!(own["targetSessionId"], json!(session), "{own}");
    let deleted = cli_ok(
        &flow,
        &env,
        "automations.delete",
        json!({ "id": id }),
        Some("delete-1"),
    )
    .await;
    assert_eq!(deleted, json!({ "ok": true }));
    cli_refused(
        &flow,
        &env,
        "automations.get",
        json!({ "id": id }),
        None,
        "not_found",
    )
    .await;

    for point in HELD_TURNS {
        release(&flow, point);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_reach_over_automations_follows_its_mode() {
    let fake = Fake::claude(&["agents/operator-full.jsonl", "agents/operator-second.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &HELD_TURNS.join(","))]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (session, env) =
        super::super::held_full_turn(&flow, &client, &project, "create-code", "orchestrate", 1)
            .await;
    let (_, operator) = held_turn(&flow, &client, &project, "create-operator", "operator", 2).await;
    save_routine(&client, "the-users", "The user's", &project.cwd, None).await;
    save_routine(
        &client,
        "points-here",
        "Into it",
        &project.cwd,
        Some(&session),
    )
    .await;
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let bot_project = flow.open_project(&bot).await;
    save_routine(&bot, "the-bots", "The bot's", &bot_project.cwd, None).await;
    let mine = cli_ok(
        &flow,
        &env,
        "automations.save",
        daily("Mine"),
        Some("save-1"),
    )
    .await;

    let ids = |listed: &Value| -> Vec<String> {
        let mut ids: Vec<String> = listed["automations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|automation| automation["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    let mine_id = mine["id"].as_str().unwrap().to_owned();
    let mut expected = vec![mine_id.clone(), "points-here".to_owned()];
    expected.sort();
    let listed = cli_ok(&flow, &env, "automations.list", json!({}), None).await;
    assert_eq!(ids(&listed), expected);
    expected.push("the-users".to_owned());
    expected.sort();
    let listed = cli_ok(&flow, &operator, "automations.list", json!({}), None).await;
    assert_eq!(ids(&listed), expected);

    for (env, id) in [
        (&env, "the-users"),
        (&env, "the-bots"),
        (&operator, "the-bots"),
    ] {
        let input = json!({ "id": id });
        let pause = json!({ "id": id, "enabled": true });
        for (action, input) in [
            ("automations.get", input.clone()),
            ("automations.runs", input.clone()),
            ("automations.save", pause),
            ("automations.delete", input.clone()),
            ("automations.run", input.clone()),
        ] {
            let request = format!("{action}-{id}").replace('.', "-");
            let request = (action != "automations.get" && action != "automations.runs")
                .then_some(request.as_str());
            cli_refused(&flow, env, action, input, request, "not_found").await;
        }
    }
    let got = cli_ok(
        &flow,
        &operator,
        "automations.get",
        json!({ "id": "the-users" }),
        None,
    )
    .await;
    assert_eq!(got["name"], "The user's");
    let got = cli_ok(
        &flow,
        &env,
        "automations.get",
        json!({ "id": "points-here" }),
        None,
    )
    .await;
    assert_eq!(got["name"], "Into it");
    let kept = cli_ok(
        &flow,
        &env,
        "automations.save",
        json!({ "id": "points-here", "name": "Renamed" }),
        Some("rename"),
    )
    .await;
    assert_eq!(kept["name"], "Renamed");
    assert_eq!(kept["targetSessionId"], json!(session));
    assert_eq!(kept.get("creatorSessionId"), None, "{kept}");
    for point in HELD_TURNS {
        release(&flow, point);
    }
}
