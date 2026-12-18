use super::*;

async fn session_count(client: &TestClient, project: &HostProject) -> usize {
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    match list.next().await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data.len(),
        other => panic!("sessions.list opened with {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_run_lands_in_its_idle_session() {
    let flow = Flow::with_env(&["automations/targeted-idle.jsonl"], &[DIRECT]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();

    run_now(&client, "run-1", "daily").await.unwrap();
    let run = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.session_id.as_deref(), Some(session.as_str()));
    assert_eq!(run.path, Some(AutomationRunPath::Direct));
    let mut follower = Follower::new(&client, &session).await;
    let value = follower.until("the routine's turn", idle).await;
    assert_eq!(texts(value, "user"), [routine("Daily", "Say hello")]);
    assert_eq!(texts(value, "assistant"), ["Hello."]);
    assert_eq!(
        texts(value, "system"),
        Vec::<String>::new(),
        "no notice that the user messaged the session"
    );
    let block = routine_block(value);
    assert_eq!(
        block.turn.unwrap().provenance.unwrap().initiated_by,
        Actor::automation("daily")
    );
    assert_eq!(finished_categories(&flow), ["automationFinished"]);
    assert_eq!(session_count(&client, &project).await, 1);
    assert_eq!(
        summary(&client, &project, &session).await.automation_id,
        None
    );

    upsert(
        &client,
        definition("daily", "Renamed", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();
    let value = follower.until("the session", idle).await;
    let sender = routine_block(value).agent_messages[0].automation.clone();
    assert_eq!(sender.unwrap().name, "Daily", "stamped at firing");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_run_queues_behind_a_busy_session_and_settles() {
    let flow = Flow::with_env(
        &["automations/targeted-busy.jsonl"],
        &[DIRECT, ("MINICODE_TEST_PAUSE", FIRST_RUNNING)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;

    run_now(&client, "run-1", "daily").await.unwrap();
    let queued = follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    assert_eq!(
        queued.session.queued_messages[0].text,
        routine("Daily", "Say hello")
    );
    release(&flow);

    let run = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.session_id.as_deref(), Some(session.as_str()));
    let value = follower
        .until("both turns ran", |value| {
            idle(value) && texts(value, "assistant").len() == 2
        })
        .await;
    assert_eq!(
        texts(value, "user"),
        ["First".to_owned(), routine("Daily", "Say hello")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_routines_queue_into_one_session() {
    let flow = Flow::with_env(
        &["automations/targeted-two.jsonl"],
        &[DIRECT, ("MINICODE_TEST_PAUSE", FIRST_RUNNING)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    for (id, name, prompt) in [
        ("morning", "Morning", "Check mail"),
        ("evening", "Evening", "Plan tomorrow"),
    ] {
        upsert(
            &client,
            definition(id, name, prompt, &project.cwd, &session),
        )
        .await
        .unwrap();
    }
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;

    run_now(&client, "run-morning", "morning").await.unwrap();
    run_now(&client, "run-evening", "evening").await.unwrap();
    follower
        .until("both routines wait in the queue", |value| {
            value.session.queued_messages.len() == 2
        })
        .await;
    release(&flow);

    for id in ["morning", "evening"] {
        let run = ended(&client, id, AutomationRunStatus::Succeeded).await;
        assert_eq!(run.session_id.as_deref(), Some(session.as_str()));
    }
    let value = follower
        .until("all three turns ran", |value| {
            idle(value) && texts(value, "assistant").len() == 3
        })
        .await;
    assert_eq!(texts(value, "assistant"), ["One.", "Mail.", "Plan."]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routines_message_is_discarded_only_from_a_paused_queue_which_cancels_its_run() {
    let flow = Flow::with_env(
        &["automations/targeted-held-init.jsonl"],
        &[DIRECT, ("MINICODE_TEST_PAUSE", FIRST_RUNNING)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;
    run_now(&client, "run-1", "daily").await.unwrap();
    let queued = follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await
        .session
        .queued_messages[0]
        .id
        .clone();
    let remove = |id: &'static str| {
        command::<SessionsQueueRemove>(
            &client,
            id,
            json!({ "sessionId": session, "queueId": queued }),
        )
    };
    let delivering = refused(remove("remove-delivering").await);
    assert_eq!(delivering.reason.as_deref(), Some("session_busy"));

    release(&flow);
    follower
        .until("no native input made the routine the next turn", |value| {
            value.session.queued_messages[0].follow_up == Some(FollowUpBehavior::Queue)
        })
        .await;
    let active = refused(remove("remove-active").await);
    assert_eq!(active.reason.as_deref(), Some("agent_message"));

    command::<SessionsCancel>(&client, "stop-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the stop paused the queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(runs(&client).await[0].status, AutomationRunStatus::Running);
    remove("remove-paused").await.unwrap();
    let run = ended(&client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(
        run.error.as_deref(),
        Some("The queued automation message was removed before it ran.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_run_outlives_a_restart() {
    let mut flow = Flow::with_env(
        &[
            "automations/targeted-restart.jsonl",
            "automations/targeted-resume.jsonl",
        ],
        &[DIRECT],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut daily = definition("daily", "Daily", "Say hello", &project.cwd, &session);
    daily["missedRunGraceMinutes"] = json!(720);
    upsert(&client, daily.clone()).await.unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    follower
        .until("the first turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    run_now(&client, "run-1", "daily").await.unwrap();
    follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    command::<SessionsCancel>(&client, "stop-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the stop paused the queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    daily["enabled"] = json!(true);
    let enabled: Automation =
        serde_json::from_value(upsert(&client, daily).await.unwrap()).unwrap();
    let next = enabled.next_run_at.unwrap();
    drop((follower, client));
    flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute(
            "UPDATE automations SET next_run_at = ?1, \
             definition = json_set(definition, '$.nextRunAt', ?1) WHERE id = 'daily'",
            [next - 3_600_000],
        )
        .unwrap();
    }
    flow.daemon.restart();

    let client = flow.daemon.connect_desktop(None).await;
    until(&client, "daily", |automation| {
        automation.next_run_at == Some(next)
    })
    .await;
    let statuses = || async {
        let runs = client
            .call::<AutomationsRunsList>(AutomationIdParams {
                app: None,
                id: "daily".to_owned(),
            })
            .await
            .unwrap();
        runs.iter().map(|run| run.status).collect::<Vec<_>>()
    };
    assert_eq!(
        statuses().await,
        [AutomationRunStatus::Skipped, AutomationRunStatus::Running],
        "the due occurrence was claimed"
    );
    let mut follower = Follower::new(&client, &session).await;
    assert_eq!(follower.value.session.queued_messages.len(), 1);
    command::<SessionsQueueResume>(&client, "resume-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    let value = follower
        .until("the routine's turn ran", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("Hello.")
        })
        .await;
    let routines = texts(value, "user")
        .into_iter()
        .filter(|text| *text == routine("Daily", "Say hello"))
        .count();
    assert_eq!(routines, 1);
    assert_eq!(
        statuses().await,
        [AutomationRunStatus::Skipped, AutomationRunStatus::Succeeded]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_removed_before_a_restart_leaves_its_run_cancelled() {
    let mut flow = Flow::with_env(&["automations/targeted-restart.jsonl"], &[DIRECT]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    follower
        .until("the first turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    run_now(&client, "run-1", "daily").await.unwrap();
    let queued = follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await
        .session
        .queued_messages[0]
        .id
        .clone();
    command::<SessionsCancel>(&client, "stop-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the stop paused the queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    command::<SessionsQueueRemove>(
        &client,
        "remove-1",
        json!({ "sessionId": session, "queueId": queued }),
    )
    .await
    .unwrap();
    follower
        .until("the routine left the queue", |value| {
            value.session.queued_messages.is_empty()
        })
        .await;
    drop((follower, client));
    flow.daemon.stop();
    flow.daemon.restart();

    let client = flow.daemon.connect_desktop(None).await;
    let recovered = until(&client, "daily", |automation| {
        automation.last_run_status != Some(AutomationRunStatus::Running)
    })
    .await;
    assert_eq!(
        recovered.last_run_status,
        Some(AutomationRunStatus::Cancelled)
    );
    let run = ended(&client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(
        run.error.as_deref(),
        Some("The queued automation message was removed before it ran.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_turn_settled_takes_its_outcome_at_restart() {
    let mut flow = Flow::with_env(&["automations/targeted-idle.jsonl"], &[DIRECT]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &session),
    )
    .await
    .unwrap();
    run_now(&client, "run-1", "daily").await.unwrap();
    let run = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    drop(client);
    flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute(
            "UPDATE automation_runs SET status = 'running', \
             run = json_remove(json_set(run, '$.status', 'running'), '$.completedAt') \
             WHERE id = ?1",
            [&run.id],
        )
        .unwrap();
        db.execute(
            "UPDATE automations SET \
             definition = json_set(definition, '$.lastRunStatus', 'running') WHERE id = 'daily'",
            [],
        )
        .unwrap();
    }
    flow.daemon.restart();

    let client = flow.daemon.connect_desktop(None).await;
    let automation = until(&client, "daily", |automation| {
        automation.last_run_status != Some(AutomationRunStatus::Running)
    })
    .await;
    assert_eq!(
        automation.last_run_status,
        Some(AutomationRunStatus::Succeeded)
    );
    let recovered = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(recovered.id, run.id);
    assert_eq!(recovered.error, None);
}
