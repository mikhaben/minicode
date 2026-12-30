use super::*;

#[tokio::test]
async fn boot_recovery_preserves_the_conversations_delivered_objectives_hash() {
    let fixture = Fixture::new().await;
    crashed(&fixture, "goals", Some("conversation")).await;
    fixture.sql("UPDATE sessions SET body=json_set(body, '$.objectivesDelivered', 'delivered-hash') WHERE id='goals'").await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    engine
        .until("goals", "recovered turn", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    assert_eq!(
        engine
            .fixture
            .rows(
                "SELECT json_extract(body,'$.objectivesDelivered') FROM sessions WHERE id='goals'"
            )
            .await,
        vec![vec![Some("delivered-hash".into())]]
    );
    let opens: Vec<_> = engine
        .harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        opens[0].objectives_delivered.as_deref(),
        Some("delivered-hash")
    );
    engine.stop().await;
}

#[tokio::test]
async fn malformed_row_bodies_are_retained_without_blocking_healthy_boot() {
    let fixture = Fixture::new().await;
    crashed(&fixture, "broken", Some("lost")).await;
    crashed(&fixture, "healthy", Some("conversation")).await;
    let idle = fixture.session("broken-idle", Vec::new());
    fixture
        .save(&idle, None, fields(), SaveEvent::Changed)
        .await;
    fixture
        .sql("UPDATE sessions SET body='not json' WHERE id IN ('broken','broken-idle')")
        .await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    engine
        .until("healthy", "healthy continuation", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    assert_eq!(
        submits(&engine.harness.calls())
            .iter()
            .map(|v| v.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    let rows = engine
        .fixture
        .rows("SELECT id,status,body FROM sessions WHERE id LIKE 'broken%' ORDER BY id")
        .await;
    assert_eq!(
        rows,
        vec![
            vec![
                Some("broken".into()),
                Some("interrupted".into()),
                Some("not json".into())
            ],
            vec![
                Some("broken-idle".into()),
                Some("idle".into()),
                Some("not json".into())
            ]
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_cancel_receipt_persists_only_its_exact_running_turn() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), ScriptStep::Interrupt])).await;
    let id = engine.create("create-stop").await;
    engine.send(&id, "send-stop", "Work").await.unwrap();
    let running = engine
        .until(&id, "running turn", |v| {
            v.status == SessionStatus::Running && v.session.provider_session_id.is_some()
        })
        .await;
    let run_id = running.run_id.unwrap();
    engine
        .command(
            SessionsCancel::NAME,
            "cancel-stop",
            json!({"sessionId":id,"runId":run_id}),
        )
        .await
        .unwrap();
    let rows = engine
        .fixture
        .rows(&format!(
            "SELECT run_id,json_extract(body,'$.userStopRunId') FROM sessions WHERE id='{id}'"
        ))
        .await;
    assert_eq!(rows, vec![vec![Some(run_id.clone()), Some(run_id)]]);
    engine.stop().await;
}

const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[tokio::test]
async fn boot_releases_the_update_reservation_and_prunes_old_receipts() {
    let fixture = Fixture::new().await;
    let fence = WorkFence::open(fixture.store.clone()).await.unwrap();
    assert_eq!(
        fence.reserve(BUILD).await.unwrap(),
        ReserveOutcome::Reserved
    );
    let now = 100 * DAY_MS;
    fixture
        .sql(&format!(
            "INSERT INTO receipts (command_id, signature, result_json, created_at) VALUES
             ('old', 's', '{{}}', {old}), ('fresh', 's', '{{}}', {fresh})",
            old = now - 31 * DAY_MS,
            fresh = now - DAY_MS,
        ))
        .await;
    let clock = ManualClock::new(now);
    let harness = ScriptedHarness::new(vec![submit()]);
    let engine = Engine::boot(fixture, harness, clock.clock()).await;
    let reserved = engine
        .fixture
        .rows("SELECT value FROM metadata WHERE key = 'updateReservation'")
        .await;
    assert!(reserved.is_empty());
    let kept = engine.fixture.rows("SELECT command_id FROM receipts").await;
    assert_eq!(kept, vec![vec![Some("fresh".to_owned())]]);
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn boot_drains_an_idle_session_with_a_waiting_queue() {
    let fixture = Fixture::new().await;
    let mut value = fixture.session("queued", Vec::new());
    value.session.queued_messages = vec![QueuedMessage {
        id: "waiting".to_owned(),
        text: "Waiting".to_owned(),
        ..QueuedMessage::default()
    }];
    value.session.queue_status = Some(QueueStatus::Active);
    fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    let calls = engine
        .calls_until("the boot drain", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        ["Waiting"]
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_undecodable_session_does_not_block_boot() {
    let fixture = Fixture::new().await;
    crashed(&fixture, "broken", Some("lost")).await;
    fixture
        .sql("UPDATE session_blocks SET body = 'not json' WHERE session_id = 'broken'")
        .await;
    crashed(&fixture, "resumable", Some("conversation")).await;
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    engine
        .until("resumable", "the continue settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    let broken = engine
        .fixture
        .rows("SELECT status FROM sessions WHERE id = 'broken'")
        .await;
    assert_eq!(broken, vec![vec![Some("interrupted".to_owned())]]);
    engine.stop().await;
}
