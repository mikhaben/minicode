use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_turn_the_next_start_sent_stays_running() {
    let mut flow = Flow::with_env(
        &[
            "automations/targeted-first.jsonl",
            "automations/targeted-boot-turn.jsonl",
        ],
        &[
            DIRECT,
            (
                "MINICODE_TEST_PAUSE",
                &format!("{FIRST_RUNNING},{BOOT_TURN}"),
            ),
        ],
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
    follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    daily["enabled"] = json!(true);
    let enabled: Automation =
        serde_json::from_value(upsert(&client, daily).await.unwrap()).unwrap();
    let next = enabled.next_run_at.unwrap();
    drop((follower, client));
    flow.daemon.stop();
    due_at(&flow, next - HOUR_MS);
    flow.daemon.restart();
    wait_for(&point_file(&flow, BOOT_TURN, "reached"), true).await;
    let client = flow.daemon.connect_desktop(None).await;
    until(&client, "daily", |automation| {
        automation.next_run_at == Some(next)
    })
    .await;
    let recovered = runs(&client).await;
    let statuses: Vec<_> = recovered.iter().map(|run| run.status).collect();
    assert_eq!(
        statuses,
        [AutomationRunStatus::Skipped, AutomationRunStatus::Running],
        "{recovered:?}"
    );
    let mut follower = Follower::new(&client, &session).await;
    std::fs::write(point_file(&flow, BOOT_TURN, "release"), b"").unwrap();
    let value = follower
        .until("the routine's turn settled", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("Hello.")
        })
        .await;
    assert_eq!(routines(value), 1);
    let settled = runs(&client).await;
    assert_eq!(settled[1].id, recovered[1].id);
    assert_eq!(
        settled[1].status,
        AutomationRunStatus::Succeeded,
        "{settled:?}"
    );
}

const BOOT_TURN: &str = "automations.boot_turn";

const HELD_LAUNCHES: [&str; 2] = ["automations.held_launch", "automations.held_launch_again"];

async fn routine_requeued_at_crashes(crashes: usize, settle_first: bool, orderly: bool) {
    let held = &HELD_LAUNCHES[..crashes];
    let mut scenarios = vec!["automations/targeted-restart.jsonl"];
    scenarios.extend(
        [
            "automations/targeted-held-launch.jsonl",
            "automations/targeted-held-launch-again.jsonl",
        ][..crashes]
            .iter(),
    );
    scenarios.extend([
        "automations/targeted-boot-routine.jsonl",
        "automations/targeted-idle.jsonl",
    ]);
    let mut armed = vec![BOOT_TURN];
    armed.extend(held);
    let mut flow = Flow::with_env(
        &scenarios,
        &[DIRECT, ("MINICODE_TEST_PAUSE", &armed.join(","))],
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
        .until("the first turn replies", |value| {
            !texts(value, "assistant").is_empty()
        })
        .await;
    run_now(&client, "run-1", "daily").await.unwrap();
    follower
        .until("the routine waits in the queue", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    daily["enabled"] = json!(true);
    let enabled: Automation =
        serde_json::from_value(upsert(&client, daily).await.unwrap()).unwrap();
    let next = enabled.next_run_at.unwrap();
    command::<SessionsCancel>(&client, "stop-1", json!({ "sessionId": session }))
        .await
        .unwrap();
    follower
        .until("the first turn ended with the routine waiting", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    flow.daemon.kill9();
    drop((follower, client));
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute(
            "UPDATE sessions SET body = json_set(body, '$.session.queueStatus', 'active')",
            [],
        )
        .unwrap();
    }
    for point in held {
        flow.daemon.restart();
        wait_for(&point_file(&flow, point, "reached"), true).await;
        if orderly {
            flow.daemon.stop();
        } else {
            flow.daemon.kill9();
        }
        std::fs::write(point_file(&flow, point, "release"), b"").unwrap();
    }
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let aged = db
            .execute(
                "UPDATE receipts SET created_at = ?1",
                [now - minicode_runtime::receipts::RETENTION_MS - HOUR_MS],
            )
            .unwrap();
        assert!(aged > 0);
    }
    due_at(&flow, next - HOUR_MS);
    flow.daemon.restart();
    wait_for(&point_file(&flow, BOOT_TURN, "reached"), true).await;
    let pruned = || {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.query_row(
            "SELECT count(*) FROM receipts WHERE created_at < ?1",
            [next - minicode_runtime::receipts::RETENTION_MS],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(pruned(), 0, "the start pruned every aged receipt");
    if settle_first {
        let cli = flow.daemon.connect().await;
        let mut follower = Follower::new(&cli, &session).await;
        std::fs::write(point_file(&flow, BOOT_TURN, "release"), b"").unwrap();
        let value = follower
            .until("the routine's turn settled", |value| {
                idle(value)
                    && texts(value, "assistant").last().map(String::as_str) == Some("Hello.")
            })
            .await;
        assert_eq!(routines(value), 1);
        let settled = runs(&cli).await;
        let statuses: Vec<_> = settled.iter().map(|run| run.status).collect();
        assert_eq!(statuses, [AutomationRunStatus::Succeeded], "{settled:?}");
        return;
    }

    let client = flow.daemon.connect_desktop(None).await;
    until(&client, "daily", |automation| {
        automation.next_run_at == Some(next)
    })
    .await;
    let recovered = runs(&client).await;
    let statuses: Vec<_> = recovered.iter().map(|run| run.status).collect();
    assert_eq!(
        statuses,
        [AutomationRunStatus::Skipped, AutomationRunStatus::Running],
        "{recovered:?}"
    );
    let mut follower = Follower::new(&client, &session).await;
    std::fs::write(point_file(&flow, BOOT_TURN, "release"), b"").unwrap();
    let value = follower
        .until("the routine's turn settled", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("Hello.")
        })
        .await;
    assert_eq!(routines(value), 1);
    let settled = runs(&client).await;
    assert_eq!(settled[1].id, recovered[1].id);
    assert_eq!(
        settled[1].status,
        AutomationRunStatus::Succeeded,
        "{settled:?}"
    );

    drop((follower, client));
    flow.daemon.stop();
    due_at(&flow, next - 2 * HOUR_MS);
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the next occurrence's turn settled", |value| {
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
            AutomationRunStatus::Skipped,
            AutomationRunStatus::Skipped,
            AutomationRunStatus::Succeeded
        ],
        "{after:?}"
    );
    assert_eq!(after[0].trigger, AutomationRunTrigger::Scheduled);
    assert_eq!(after[3].id, recovered[1].id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_requeued_routine_keeps_its_run_past_receipt_retention() {
    routine_requeued_at_crashes(1, false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_message_requeued_at_two_crashes_keeps_its_run() {
    routine_requeued_at_crashes(2, false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_requeued_routine_turn_settles_its_run() {
    routine_requeued_at_crashes(1, true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_withdrawn_at_an_orderly_stop_keeps_its_run() {
    routine_requeued_at_crashes(1, false, true).await;
}
