use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_switches_a_session_to_operator_and_back() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    assert_eq!(
        summary(&client, &project, &session).await.agent_mode,
        Some(AgentModeSetting::Orchestrate)
    );
    for (id, mode) in [
        ("mode-1", AgentModeSetting::Operator),
        ("mode-2", AgentModeSetting::Orchestrate),
    ] {
        let receipt = command::<SessionsSetAgentMode>(
            &client,
            id,
            json!({ "sessionId": session, "mode": mode }),
        )
        .await
        .unwrap();
        let AgentModeReceipt { agent_mode, .. } = receipt;
        assert_eq!(agent_mode, mode);
        assert_eq!(
            summary(&client, &project, &session).await.agent_mode,
            Some(mode)
        );
    }
    let missing = command::<SessionsSetAgentMode>(
        &client,
        "mode-3",
        json!({ "sessionId": "nope", "mode": "operator" }),
    )
    .await;
    let Err(CallError::Server(error)) = missing else {
        panic!("expected a refusal, got {missing:?}");
    };
    assert_eq!(error.code, ErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_created_in_operator_runs_its_first_turn_in_it() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    operator_lists_its_apps_projects(&flow, &client).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_operator_lists_its_own_apps_projects() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect_app(MINIBOT).await;
    operator_lists_its_apps_projects(&flow, &client).await;
}

async fn operator_lists_its_apps_projects(flow: &Flow, client: &TestClient) {
    let project = flow.open_project(client).await;
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "operator",
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, "create-1", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(client, &session).await;
    reached(flow, "agents.operator_turn");

    let env = &flow.fake.starts()[0].env;
    let added_dir = flow.daemon.sandbox().root().join("added");
    std::fs::create_dir(&added_dir).unwrap();
    let added = client
        .call::<ProjectsAdd>(ProjectsOpenParams {
            app: None,
            cwd: added_dir.display().to_string(),
        })
        .await
        .unwrap();
    let (listed, ok) = cli(flow, env, "projects.list", json!({}), None).await;
    assert!(ok, "{listed}");
    let rows = listed["result"]["projects"].as_array().unwrap();
    let listed_flag = |cwd: &str| {
        rows.iter()
            .find(|row| row["cwd"] == cwd)
            .map(|row| row["listed"].clone())
    };
    assert_eq!(listed_flag(&project.cwd), Some(json!(false)), "{listed}");
    assert_eq!(listed_flag(&added.cwd), Some(json!(true)), "{listed}");
    assert_eq!(
        summary(client, &project, &session).await.agent_mode,
        Some(AgentModeSetting::Operator)
    );
    release(flow, "agents.operator_turn");
    follower.until("the first turn to settle", idle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn started_sessions_list_and_watched_rows_carry_model_settings_only_when_set() {
    let fake = Fake::claude(&["agents/operator.jsonl"]).with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (parent, env) = operator_turn(&flow, &client, &project).await;
    let (started, ok) = cli(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "Check the files", "model": "claude:opus", "effort": "high", "draft": true }),
        Some("with-effort"),
    ).await;
    assert!(ok, "{started}");
    let with_effort = started["result"]["sessionId"].as_str().unwrap();
    let without_settings = create(&client, "without-settings", &project).await;
    let (watched, ok) = cli(
        &flow,
        &env,
        "sessions.watch",
        json!({ "sessionId": without_settings }),
        None,
    )
    .await;
    assert!(ok, "{watched}");
    for (child, effort) in [
        (with_effort, Some("high")),
        (without_settings.as_str(), None),
    ] {
        let detail = Follower::new(&client, child).await.value;
        assert_eq!(
            detail
                .session
                .model_settings
                .get("effort")
                .map(String::as_str),
            effort
        );
        if effort.is_none() {
            assert!(detail.session.model_settings.is_empty());
        }
        let listed = serde_json::to_value(summary(&client, &project, child).await).unwrap();
        let mut watching = client
            .subscribe::<AgentsWatching>(AgentsWatchingParams {
                session_id: parent.clone(),
                app: None,
            })
            .await
            .unwrap();
        let watched = match watching.next().await {
            minicode_client::Step::Snapshot { data, .. } => data,
            other => panic!("expected watched rows, got {other:?}"),
        };
        let row = watched
            .sessions
            .iter()
            .find(|entry| entry.session_id == child)
            .unwrap()
            .row
            .as_ref()
            .unwrap();
        let watched = serde_json::to_value(row).unwrap();
        let expected = (!detail.session.model_settings.is_empty())
            .then(|| serde_json::to_value(&detail.session.model_settings).unwrap());
        assert_eq!(
            (listed.get("modelSettings"), watched.get("modelSettings")),
            (expected.as_ref(), expected.as_ref())
        );
    }
    release(&flow, "agents.operator_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_list_and_move_follow_the_project_folders() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (_operator, env) = operator_turn(&flow, &client, &project).await;
    let other = create(&client, "create-other", &project).await;
    client
        .call::<FoldersUpsert>(FoldersUpsertParams {
            app: None,
            folder: crate::support::folder("work", &project, 0, &["blank-tab"]),
        })
        .await
        .unwrap();
    let mut folders = client
        .subscribe::<FoldersTopic>(FoldersTopicParams {
            app: None,
            project_id: project.id.clone(),
        })
        .await
        .unwrap();
    let Step::Snapshot { data: first, .. } = folders.next().await else {
        panic!("the folders topic opened with something else than a snapshot");
    };

    let (listed, ok) = cli(&flow, &env, "folders.list", json!({}), None).await;
    assert!(ok, "{listed}");
    assert_eq!(listed["result"]["cwd"], project.cwd.as_str(), "{listed}");
    assert_eq!(
        listed["result"]["folders"],
        json!([{ "id": "work", "name": "work", "sessionIds": ["blank-tab"] }])
    );
    let (moved, ok) = cli(
        &flow,
        &env,
        "folders.move",
        json!({ "sessionId": other, "folderId": "work" }),
        None,
    )
    .await;
    assert!(ok, "{moved}");
    assert_eq!(
        moved["result"],
        json!({ "sessionId": other, "folderId": "work", "folderName": "work" })
    );
    let Step::Event { data: after, .. } = folders.next().await else {
        panic!("the folders topic went on with something else than an event");
    };
    assert_eq!(after.revision, first.revision + 1);
    assert_eq!(after.folders[0].session_ids, ["blank-tab", other.as_str()]);
    release(&flow, "agents.operator_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_reaches_only_its_own_apps_sessions() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let other = create(&client, "create-other", &project).await;
    let (operator, env) = bot_turn(&flow, &project, "operator").await;
    for (action, input) in [
        ("sessions.get", json!({ "sessionId": other })),
        ("sessions.read", json!({ "sessionId": other })),
        (
            "sessions.send",
            json!({ "sessionId": other, "prompt": "Take over" }),
        ),
        ("sessions.watch", json!({ "sessionId": other })),
        ("sessions.stop", json!({ "sessionId": other })),
        ("sessions.archive", json!({ "sessionId": other })),
        ("sessions.unarchive", json!({ "sessionId": other })),
        (
            "sessions.rename",
            json!({ "sessionId": other, "title": "Taken" }),
        ),
        ("sessions.focus", json!({ "sessionId": other })),
    ] {
        let (reply, ok) = cli(&flow, &env, action, input, None).await;
        assert!(!ok, "{action}: {reply}");
        assert_eq!(reply["code"], "not_found", "{action}: {reply}");
    }
    let (list, ok) = cli(&flow, &env, "sessions.list", json!({}), None).await;
    assert!(ok, "{list}");
    let ids = listed(&list);
    assert!(ids.contains(&operator) && !ids.contains(&other), "{list}");
    assert_eq!(summary(&client, &project, &other).await.title, "claude");
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let mut seen = Vec::new();
    for id in [
        other.clone(),
        operator.clone(),
        "missing-session".to_owned(),
    ] {
        let mut subscription = bot
            .subscribe::<AgentsWatching>(AgentsWatchingParams {
                session_id: id.clone(),
                app: None,
            })
            .await
            .unwrap();
        match subscription.next().await {
            Step::Snapshot { data, cursor } => seen.push((data, cursor)),
            step => panic!("{id}: {step:?}"),
        }
    }
    assert!(seen.windows(2).all(|pair| pair[0] == pair[1]), "{seen:?}");
    assert!(seen[0].0.sessions.is_empty(), "{seen:?}");
    release(&flow, "agents.operator_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orchestrator_gets_not_found_not_not_your_child_for_another_app() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let other = create(&client, "create-other", &project).await;
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let own = create(&bot, "create-own", &project).await;
    let (_orchestrator, env) = bot_turn(&flow, &project, "orchestrate").await;
    for action in ["sessions.get", "sessions.read", "sessions.stop"] {
        let (reply, ok) = cli(&flow, &env, action, json!({ "sessionId": other }), None).await;
        assert!(!ok, "{action}: {reply}");
        assert_eq!(reply["code"], "not_found", "{action}: {reply}");
        let (reply, ok) = cli(&flow, &env, action, json!({ "sessionId": own }), None).await;
        assert!(!ok, "{action}: {reply}");
        assert_eq!(
            reply["data"]["reason"], "not_your_child",
            "{action}: {reply}"
        );
    }
    release(&flow, "agents.operator_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_is_created_in_its_parents_app() {
    let fake = Fake::claude(&["agents/operator.jsonl"]).with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (_parent, env) = bot_turn(&flow, &project, "operator").await;
    let (started, ok) = cli(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "Check the files", "draft": true }),
        Some("start-child"),
    )
    .await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let bot = flow.daemon.connect_app(MINIBOT).await;
    assert_eq!(summary(&bot, &project, &child).await.id, child);
    let theirs = client
        .call::<minicode_protocol::history::SessionsList>(SessionsListParams {
            app: None,
            project_id: project.id.clone(),
            accept_unchanged: None,
            filter: None,
            known: None,
        })
        .await
        .unwrap();
    assert!(
        theirs.iter().all(|summary| summary.id != child),
        "{theirs:?}"
    );
    release(&flow, "agents.operator_turn");
}
