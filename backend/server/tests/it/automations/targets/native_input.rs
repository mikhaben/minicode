use super::*;

const MINIBOT: AppId = AppId::new("minibot");

#[tokio::test(flavor = "multi_thread")]
async fn a_target_is_validated_at_upsert() {
    let flow = Flow::with_env(&[], &[DIRECT]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let bot_project = flow.open_project(&bot).await;
    let foreign = create(&bot, "create-bot", &bot_project).await;
    let other = flow.daemon.sandbox().root().join("other");
    std::fs::create_dir(&other).unwrap();
    let base = || definition("daily", "Daily", "Say hello", &project.cwd, &session);
    let foreign_target = definition("daily", "Daily", "Say hello", &project.cwd, &foreign);
    let error = refused(upsert(&client, foreign_target).await);
    assert_eq!(error.code, ErrorCode::NotFound, "{error:?}");
    assert!(error.message.contains(&foreign), "{error:?}");
    let cases = [
        (
            "cwd",
            definition(
                "daily",
                "Daily",
                "Say hello",
                &other.to_string_lossy(),
                &session,
            ),
        ),
        (
            "cwd",
            definition(
                "daily",
                "Daily",
                "Say hello",
                "remote://env-box/home/me/app",
                &session,
            ),
        ),
    ];
    for (field, automation) in cases {
        let error = refused(upsert(&client, automation).await);
        assert_eq!(error.code, ErrorCode::BadRequest, "{field}: {error:?}");
        assert!(error.message.contains(field), "{field}: {error:?}");
    }
    let mut worktree = base();
    worktree["workspaceMode"] = json!("worktree");
    let error = refused(upsert(&client, worktree).await);
    assert_eq!(error.reason.as_deref(), Some("invalid_automation"));
    assert!(error.message.contains("Git repository"), "{error:?}");
    let saved = upsert(&client, base()).await.unwrap();
    assert_eq!(saved["targetSessionId"], json!(session));
}

const STEER_QUEUED: &str = "automations.steer_queued";
const STEER_STARTED: &str = "automations.steer_started";

#[tokio::test(flavor = "multi_thread")]
async fn a_run_into_a_running_session_steers_it_and_later_firings_still_run() {
    let points = [FIRST_RUNNING, STEER_QUEUED, STEER_STARTED].join(",");
    let mut flow = Flow::with_env(
        &[
            "automations/targeted-steer.jsonl",
            "automations/targeted-steer-next.jsonl",
        ],
        &[DIRECT, ("MINICODE_TEST_PAUSE", &points)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut daily = definition("daily", "Daily", "Say hello", &project.cwd, &session);
    daily["missedRunGraceMinutes"] = json!(720);
    upsert(&client, daily.clone()).await.unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;

    run_now(&client, "run-1", "daily").await.unwrap();
    release(&flow);
    wait_for(&point_file(&flow, STEER_QUEUED, "reached"), true).await;
    let held = runs(&client).await;
    assert_eq!(held[0].status, AutomationRunStatus::Running, "{held:?}");

    std::fs::write(point_file(&flow, STEER_QUEUED, "release"), b"").unwrap();
    wait_for(&point_file(&flow, STEER_STARTED, "reached"), true).await;
    let value = follower
        .until("the routine joined the running turn", |value| {
            routines(value) == 1 && value.status == SessionStatus::Running
        })
        .await;
    assert_eq!(
        routine_block(value).turn,
        None,
        "it starts no turn of its own"
    );
    let run = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.session_id.as_deref(), Some(session.as_str()));

    std::fs::write(point_file(&flow, STEER_STARTED, "release"), b"").unwrap();
    let value = follower.until("the joined turn settled", idle).await;
    let Block::User(started) = &*value.session.blocks[0] else {
        panic!("the session starts with the user's message");
    };
    assert_eq!(
        started
            .turn
            .clone()
            .unwrap()
            .provenance
            .unwrap()
            .initiated_by,
        Actor::user(),
        "the turn stays whoever started it"
    );
    assert_eq!(finished_categories(&flow), ["agentFinished"]);

    daily["enabled"] = json!(true);
    let enabled: Automation =
        serde_json::from_value(upsert(&client, daily).await.unwrap()).unwrap();
    let next = enabled.next_run_at.unwrap();
    drop((follower, client));
    flow.daemon.stop();
    due_at(&flow, next - HOUR_MS);
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the next firing's turn", |value| {
            idle(value) && routines(value) == 2
        })
        .await;
    assert_eq!(routines(value), 2);
    let after = runs(&client).await;
    let statuses: Vec<_> = after.iter().map(|run| run.status).collect();
    assert_eq!(
        statuses,
        [
            AutomationRunStatus::Succeeded,
            AutomationRunStatus::Succeeded
        ],
        "the next firing isn't skipped as overlapping: {after:?}"
    );
    assert_eq!(
        finished_categories(&flow),
        ["agentFinished", "automationFinished"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_right_after_acceptance_reads_as_succeeded() {
    let points = [FIRST_RUNNING, STEER_QUEUED, STEER_STARTED].join(",");
    let mut flow = Flow::with_env(
        &["automations/targeted-steer.jsonl"],
        &[DIRECT, ("MINICODE_TEST_PAUSE", &points)],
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
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;
    run_now(&client, "run-1", "daily").await.unwrap();
    release(&flow);
    wait_for(&point_file(&flow, STEER_QUEUED, "reached"), true).await;
    std::fs::write(point_file(&flow, STEER_QUEUED, "release"), b"").unwrap();
    wait_for(&point_file(&flow, STEER_STARTED, "reached"), true).await;
    let run = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    drop(client);
    flow.daemon.kill9();
    std::fs::write(point_file(&flow, STEER_STARTED, "release"), b"").unwrap();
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
    until(&client, "daily", |automation| {
        automation.last_run_status != Some(AutomationRunStatus::Running)
    })
    .await;
    let recovered = ended(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(recovered.id, run.id);
    assert_eq!(recovered.error, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_native_input_holds_its_run_until_its_own_turn_ends_it() {
    let points = [FIRST_RUNNING, STEER_QUEUED].join(",");
    let mut flow = Flow::with_env(
        &[
            "automations/targeted-steer-refused.jsonl",
            "automations/targeted-boot-turn.jsonl",
        ],
        &[DIRECT, ("MINICODE_TEST_PAUSE", &points)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut daily = definition("daily", "Daily", "Say hello", &project.cwd, &session);
    daily["missedRunGraceMinutes"] = json!(720);
    upsert(&client, daily.clone()).await.unwrap();
    daily["enabled"] = json!(true);
    let enabled: Automation =
        serde_json::from_value(upsert(&client, daily).await.unwrap()).unwrap();
    let next = enabled.next_run_at.unwrap();
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "First").await.unwrap();
    reached(&flow).await;
    run_now(&client, "run-1", "daily").await.unwrap();
    release(&flow);
    follower
        .until("the refusal paused the queue", |value| {
            value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(runs(&client).await[0].status, AutomationRunStatus::Running);
    std::fs::write(point_file(&flow, STEER_QUEUED, "release"), b"").unwrap();
    follower.until("the first turn settled", idle).await;
    drop((follower, client));
    flow.daemon.stop();
    due_at(&flow, next - HOUR_MS);
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    until(&client, "daily", |automation| {
        automation.next_run_at == Some(next)
    })
    .await;
    let held = runs(&client).await;
    let statuses: Vec<_> = held.iter().map(|run| run.status).collect();
    assert_eq!(
        statuses,
        [AutomationRunStatus::Skipped, AutomationRunStatus::Running],
        "{held:?}"
    );

    let mut follower = Follower::new(&client, &session).await;
    command::<SessionsQueueResume>(&client, "resume-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the routine's own turn settled", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("Hello.")
        })
        .await;
    let settled = runs(&client).await;
    assert_eq!(settled[1].id, held[1].id);
    assert_eq!(settled[1].status, AutomationRunStatus::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uncertain_native_input_holds_its_run_until_a_discard_cancels_it() {
    let points = [FIRST_RUNNING, STEER_QUEUED].join(",");
    let flow = Flow::with_env(
        &["automations/targeted-steer-lost.jsonl"],
        &[DIRECT, ("MINICODE_TEST_PAUSE", &points)],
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
    release(&flow);
    let uncertain = follower
        .until("the delivery is uncertain", |value| {
            !value.session.uncertain_queue_ids.is_empty()
        })
        .await
        .session
        .uncertain_queue_ids[0]
        .clone();
    assert_eq!(runs(&client).await[0].status, AutomationRunStatus::Running);
    command::<SessionsQueueRemove>(
        &client,
        "remove-1",
        json!({ "sessionId": session, "queueId": uncertain }),
    )
    .await
    .unwrap();
    let run = ended(&client, "daily", AutomationRunStatus::Cancelled).await;
    assert!(run.error.is_some());
    std::fs::write(point_file(&flow, STEER_QUEUED, "release"), b"").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_into_a_paused_queue_waits_and_a_discard_cancels_it() {
    let flow = Flow::with_env(&["automations/targeted-restart.jsonl"], &[DIRECT]);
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
    command::<SessionsQueue>(
        &client,
        "queue-1",
        json!({ "sessionId": session, "text": "Later", "followUp": "queue" }),
    )
    .await
    .unwrap();
    command::<SessionsCancel>(&client, "stop-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the stop paused the queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    run_now(&client, "run-1", "daily").await.unwrap();
    let queued = follower
        .until("the routine waits behind the paused queue", |value| {
            value.session.queued_messages.len() == 2
        })
        .await;
    assert_eq!(queued.status, SessionStatus::Idle);
    let queued = queued.session.queued_messages[1].id.clone();
    assert_eq!(runs(&client).await[0].status, AutomationRunStatus::Running);
    command::<SessionsQueueRemove>(
        &client,
        "remove-1",
        json!({ "sessionId": session, "queueId": queued }),
    )
    .await
    .unwrap();
    ended(&client, "daily", AutomationRunStatus::Cancelled).await;
}
