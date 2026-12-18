use minicode_protocol::backend::{BackendStatusTopic, NoParams};

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_tree_announces_its_finish_once() {
    let fake = Fake::claude(&["agents/parent.jsonl", "agents/child.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.attention_turn",
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let mut banners = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    let mut pending: Vec<Notification> = match banners.next().await {
        minicode_client::Step::Snapshot { data, .. } => data,
        other => panic!("the notifications topic opened with {other:?}"),
    };
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &parent).await;
    send(&client, "send-1", &parent, "Coordinate the check")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();
    let (started, ok) = cli(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "List the files" }),
        None,
    )
    .await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut child_follower = Follower::new(&client, &child).await;
    let waiting = child_follower
        .until("the child's approval", |value| {
            pending_approval(value).is_some()
        })
        .await
        .clone();

    release(&flow, "agents.parent_turn");
    reached(&flow, "agents.attention_turn");
    let answer = json!({ "sessionId": child, "runId": waiting.run_id.clone().unwrap(),
        "requestId": pending_approval(&waiting).unwrap(), "decision": "allow" });
    command::<SessionsApprove>(&client, "approve-1", answer)
        .await
        .unwrap();
    child_follower.until("the child to settle", idle).await;
    release(&flow, "agents.attention_turn");
    follower
        .until("the child's outcome reaching the parent", |value| {
            idle(value) && agent_blocks(value).len() == 2
        })
        .await;

    let last = summary(&client, &project, &parent)
        .await
        .latest_turn
        .expect("the parent's last turn")
        .run_id;
    let banner = format!("finished:{parent}:{last}");
    while !pending.iter().any(|notification| notification.id == banner) {
        pending = match banners.next().await {
            minicode_client::Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {other:?}"),
        };
    }
    let finished: Vec<&str> = pending
        .iter()
        .filter(|notification| notification.kind == NotificationKind::Finished)
        .map(|notification| notification.id.as_str())
        .collect();
    assert_eq!(finished, [banner.as_str()], "{pending:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_childs_background_subagent_holds_its_parents_finished_banner() {
    let fake = Fake::claude(&["agents/parent-reports.jsonl", "agents/child-subagent.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.child_subagent",
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let mut banners = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    let mut pending: Vec<Notification> = match banners.next().await {
        minicode_client::Step::Snapshot { data, .. } => data,
        other => panic!("the notifications topic opened with {other:?}"),
    };
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &parent).await;
    send(&client, "send-1", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();
    let (started, ok) = cli(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "Review the change" }),
        None,
    )
    .await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut child_follower = Follower::new(&client, &child).await;
    release(&flow, "agents.parent_turn");
    child_follower
        .until("the child settles over its subagent", |value| {
            idle(value) && value.session.background_agents == 1
        })
        .await;
    reached(&flow, "agents.child_subagent");
    release(&flow, "agents.child_subagent");
    let heard = follower
        .until("the parent settles after the child's wake", |value| {
            idle(value) && agent_blocks(value).len() == 1
        })
        .await;
    let bodies: Vec<String> = agent_blocks(heard)
        .into_iter()
        .flat_map(|block| block.agent_messages)
        .map(|message| message.body)
        .collect();
    assert_eq!(bodies, ["The review passed."]);

    let last = summary(&client, &project, &parent)
        .await
        .latest_turn
        .expect("the parent's last turn")
        .run_id;
    let banner = format!("finished:{parent}:{last}");
    while !pending.iter().any(|notification| notification.id == banner) {
        pending = match banners.next().await {
            minicode_client::Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {other:?}"),
        };
    }
    let finished: Vec<&str> = pending
        .iter()
        .filter(|notification| notification.kind == NotificationKind::Finished)
        .map(|notification| notification.id.as_str())
        .collect();
    assert_eq!(finished, [banner.as_str()], "{pending:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_in_a_child_reports_to_its_parent_with_no_banner() {
    let fake = Fake::claude(&["agents/parent-reports.jsonl", "agents/child-routine.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[
            ("MINICODE_TEST_PAUSE", "agents.parent_turn"),
            crate::automations::DIRECT,
        ],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &parent).await;
    send(&client, "send-1", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();
    let started = cli_ok(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "Review the change" }),
        None,
    )
    .await;
    let child = started["sessionId"].as_str().unwrap().to_owned();
    let mut child_follower = Follower::new(&client, &child).await;
    release(&flow, "agents.parent_turn");
    follower
        .until("the parent heard the child's first turn", |value| {
            idle(value) && agent_blocks(value).len() == 1
        })
        .await;
    child_follower.until("the child settled", idle).await;

    save_routine(&client, "morning", "Morning", &project.cwd, Some(&child)).await;
    command::<AutomationsRunNow>(&client, "run-1", json!({ "id": "morning" }))
        .await
        .unwrap();
    let heard = follower
        .until("the parent heard the routine's turn", |value| {
            idle(value) && agent_blocks(value).len() == 2
        })
        .await;
    let report = &agent_blocks(heard)[1].agent_messages[0].body;
    assert!(report.ends_with("Routine done."), "{report}");
    let mut banners = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    let minicode_client::Step::Snapshot { data, .. } = banners.next().await else {
        panic!("the notifications topic opened without its snapshot");
    };
    assert!(
        !data
            .iter()
            .any(|banner| banner.session_id.as_deref() == Some(child.as_str())),
        "{data:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_waiting_for_its_watcher_holds_no_update() {
    let fake = Fake::claude(&["agents/operator.jsonl", "agents/tab.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.operator_turn,agents.tab_turn",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = operator_turn(&flow, &client, &project).await;
    let mut follower = Follower::new(&client, &session).await;
    let (started, ok) = cli_args(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--prompt",
            "Check the build",
            "--name",
            "Checker",
        ],
    )
    .await;
    assert!(ok, "{started}");
    let tab = started["result"]["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.tab_turn");
    release(&flow, "agents.operator_turn");
    follower.until("the Operator turn to settle", idle).await;
    command::<minicode_protocol::sessions::SessionsDraft>(
        &client,
        "draft-1",
        json!({ "sessionId": session, "text": "Owner draft" }),
    )
    .await
    .unwrap();
    release(&flow, "agents.tab_turn");
    Follower::new(&client, &tab)
        .await
        .until("the tab's turn to settle", idle)
        .await;
    follower
        .until("the report to wait behind the draft", |value| {
            value.session.queued_messages.len() == 1 && !value.session.busy
        })
        .await;
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let mut running = None;
    loop {
        match status.next_or_quiet().await {
            Some(Step::Snapshot { data, .. } | Step::Event { data, .. })
                if data.running.kinds.get("report").copied().unwrap_or(0) == 0 =>
            {
                break;
            }
            Some(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                running = Some(data.running);
            }
            Some(other) => panic!("backend.status ended with {other:?}"),
            None => panic!("the waiting report kept its delivery lease: running {running:?}"),
        }
    }

    let reserved = client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: "a".repeat(64),
        })
        .await
        .unwrap();
    assert!(reserved.reserved, "{reserved:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_refused_after_its_create_names_the_session() {
    let fake = Fake::claude(&["agents/operator.jsonl"]).with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.operator_turn,agents.start_after_create",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = operator_turn(&flow, &client, &project).await;
    let switch = async {
        let pause = flow.daemon.sandbox().root().join("pause");
        let created = pause.join("agents.start_after_create.reached");
        tokio::task::spawn_blocking(move || wait_for_file(&created))
            .await
            .unwrap();
        command::<SessionsSetAgentMode>(
            &client,
            "mode-1",
            json!({ "sessionId": session, "mode": "orchestrate" }),
        )
        .await
        .unwrap();
        release(&flow, "agents.start_after_create");
    };
    let ((refused, ok), ()) = tokio::join!(
        cli_args(
            &flow,
            &env,
            &[
                "sessions",
                "start",
                "--prompt",
                "Check the build",
                "--name",
                "Checker"
            ],
        ),
        switch
    );
    assert!(!ok);
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    let mut list = client
        .subscribe::<SessionsListTopic>(SessionsListParams {
            app: None,
            project_id: project.id.clone(),
            accept_unchanged: None,
            filter: None,
            known: None,
        })
        .await
        .unwrap();
    let minicode_client::Step::Snapshot {
        data: SessionsListSnapshot::List(data),
        ..
    } = list.next().await
    else {
        panic!("expected the session list");
    };
    let created = data
        .into_iter()
        .map(|summary| summary.id)
        .find(|id| *id != session)
        .expect("the started session");
    assert!(
        refused["error"].as_str().unwrap().contains(&created),
        "{refused}"
    );
    release(&flow, "agents.operator_turn");
}
