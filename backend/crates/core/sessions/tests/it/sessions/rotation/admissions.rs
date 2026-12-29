use super::*;

#[tokio::test]
async fn stop_does_not_leave_a_reset_resume_armed_for_the_abandoned_rotation_turn() {
    use minicode_protocol::sessions::SessionsUsageLimitUpdate;
    let start = 1_800_000_000_000;
    let clock = ManualClock::new(start);
    let limited = |resets_at| {
        vec![
            ScriptStep::Submit(Admission::Accepted),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
                resets_at: Some(resets_at),
                window: None,
            })),
            completed(),
        ]
    };
    let engine = Engine::wired(
        Fixture::new().await,
        claude_fake(limited(start + 60_000))
            .then(limited(start + 60_000))
            .then(limited(start + 3_600_000)),
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Original").await.unwrap();
    engine
        .until(&id, "quota-limited turn", |v| {
            v.status == SessionStatus::Idle && v.session.usage_limit.is_some()
        })
        .await;
    super::super::run::<SessionsUsageLimitUpdate>(
        &engine,
        "arm",
        &id,
        serde_json::json!({"resumeAtReset":true}),
    )
    .await
    .unwrap();
    let req = rotation_request(vec![id.clone()]);
    prepared(&engine, &req).await;
    super::super::run::<SessionsUsageLimitUpdate>(
        &engine,
        "still-armed",
        &id,
        serde_json::json!({"resumeAtReset":true}),
    )
    .await
    .unwrap();
    assert!(
        engine
            .core()
            .rotation_pending()
            .await
            .unwrap()
            .iter()
            .any(|saved| saved.operation_id == req.operation_id)
    );
    engine
        .core()
        .stop_session(&SessionId(id.clone()))
        .await
        .unwrap();
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Superseded)
        .await
        .unwrap();
    tokio::time::pause();
    clock.set_ms(start + 120_000);
    tokio::time::sleep(
        minicode_sessions::core::usage_resume::RECHECK + std::time::Duration::from_millis(1),
    )
    .await;
    engine.core().rotation_pending().await.unwrap();
    tokio::time::resume();
    let mut later = rotation_request(Vec::new());
    later.operation_id = "later-rotation".into();
    prepared(&engine, &later).await;
    engine
        .core()
        .finish_rotation(later, RotationOutcome::Switched)
        .await
        .unwrap();
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .blocks
            .iter()
            .filter(|block| matches!(&***block, Block::User(_)))
            .count(),
        1
    );
    engine
        .send(&id, "new-user-run", "New user turn")
        .await
        .unwrap();
    engine
        .until(&id, "new quota-limited user run", |v| {
            v.status == SessionStatus::Idle
                && v.session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resets_at == Some(start + 3_600_000))
        })
        .await;
    super::super::run::<SessionsUsageLimitUpdate>(
        &engine,
        "rearm",
        &id,
        serde_json::json!({"resumeAtReset":true}),
    )
    .await
    .unwrap();
    let mut fresh = rotation_request(Vec::new());
    fresh.operation_id = "new-user-run-rotation".into();
    prepared(&engine, &fresh).await;
    engine
        .core()
        .finish_rotation(fresh, RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &id, 3).await;
    engine.stop().await;
}

#[tokio::test]
async fn opencode_running_first_producer_output_blocks_until_its_terminal_update() {
    use minicode_integrations::opencode::CapturedEvents;
    use serde_json::json;
    let mut producer = CapturedEvents::new("session_1");
    let frame = |status: &str| {
        json!({"type":"message.part.updated", "properties":{"part":{
            "id":"part_task", "sessionID":"session_1", "type":"tool", "tool":"task", "callID":"task",
            "state":{"status":status,"title":"Task", "metadata":{"sessionId":"child_a"}}
        }}})
    };
    let running = producer.frame(&frame("running"));
    assert!(running.iter().any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::ToolUpdated {status: Some(status), ..}) if status == "running")));
    assert!(!running.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ToolStarted { .. })
    )));
    let terminal = producer.frame(&frame("completed"));
    let done = Gate::default();
    let metadata = HarnessSignal::Event(HarnessEvent::ToolUpdated {
        call_id: "metadata-only".into(),
        title: Some("Description".into()),
        kind: None,
        status: None,
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    });
    let mut steps = vec![ScriptStep::Submit(Admission::Accepted)];
    steps.extend(running.into_iter().map(ScriptStep::Emit));
    steps.extend([
        ScriptStep::Emit(metadata.clone()),
        text("running-first"),
        ScriptStep::Wait(done.clone()),
    ]);
    steps.extend(terminal.into_iter().map(ScriptStep::Emit));
    steps.extend([
        ScriptStep::Emit(metadata),
        text("task completed"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let engine = Engine::start(
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()]).then(steps),
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "original", "Original").await.unwrap();
    shown(&engine, &id, "running-first").await;
    let req = rotation_request(vec![id.clone()]);
    let waiting = engine.core().prepare_rotation(req.clone()).await.unwrap();
    assert!(
        waiting
            .blockers
            .iter()
            .any(|b| b.reason == "execution_running_or_unknown")
    );
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. } | Call::Park { .. }))
    );
    done.release();
    shown(&engine, &id, "task completed").await;
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    engine
        .until(&id, "naturally drained stream interrupted", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    prepared(&engine, &req).await;
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &id, 2).await;
    engine.stop().await;
}

#[tokio::test]
async fn new_root_manual_queue_and_reset_admissions_wait_only_at_the_pending_place() {
    use minicode_protocol::Method;
    use minicode_protocol::sessions::{SessionsQueue, SessionsUsageLimitUpdate, UsageLimit};
    use serde_json::json;
    let now = 1_800_000_000_000;
    let clock = ManualClock::new(now);
    let engine = Engine::wired(
        Fixture::new().await,
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()]),
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let mut other = rotation_request(Vec::new());
    other.operation_id = "other-provider".into();
    other.provider = AccountProvider::Codex;
    assert!(
        engine
            .core()
            .prepare_rotation(other.clone())
            .await
            .unwrap()
            .ready
    );
    let unrelated = engine.create("unrelated").await;
    engine
        .send(
            &unrelated,
            "other-send",
            "Other provider hold does not apply",
        )
        .await
        .unwrap();
    engine
        .until(&unrelated, "unrelated settled", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    engine
        .core()
        .finish_rotation(other, RotationOutcome::Switched)
        .await
        .unwrap();
    let mut other_place = rotation_request(Vec::new());
    other_place.operation_id = "other-place".into();
    other_place.place_id = "@pi".into();
    assert!(
        engine
            .core()
            .prepare_rotation(other_place.clone())
            .await
            .unwrap()
            .ready
    );
    engine
        .send(
            &unrelated,
            "other-place-send",
            "Other place hold does not apply",
        )
        .await
        .unwrap();
    engine
        .until(&unrelated, "second unrelated turn settled", |v| {
            v.status == SessionStatus::Idle
                && v.session
                    .blocks
                    .iter()
                    .filter(|b| matches!(&***b, Block::User(_)))
                    .count()
                    == 2
        })
        .await;
    engine
        .core()
        .finish_rotation(other_place, RotationOutcome::Switched)
        .await
        .unwrap();
    let req = rotation_request(Vec::new());
    assert!(
        engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    let late = engine.create("late-root").await;
    let mut previous = rotation_request(vec![late.clone()]);
    previous.operation_id = "completed-previous-operation".into();
    let stale = serde_json::to_string(&json!({"request": previous, "runId": null, "nativeId": "old-native",
        "harness":"claude", "cwd":engine.fixture.project.cwd, "stage":"dispatched", "interrupted":true, "error":null})).unwrap();
    let key = late.clone();
    engine.fixture.store.write(move |tx| {
        tx.execute("UPDATE sessions SET body=json_set(body,'$.rotationContinuation',json(?2)) WHERE id=?1", rusqlite::params![key, stale])?;
        Ok(())
    }).await.unwrap();
    engine.core().rotation_pending().await.unwrap();
    let refused = engine
        .send(&late, "late-send", "Must wait")
        .await
        .unwrap_err();
    assert_eq!(refused.code, minicode_kernel::error::ErrorCode::Busy);
    super::super::run::<SessionsQueue>(
        &engine,
        "late-queue",
        &late,
        json!({"text":"Queued until rotation finishes"}),
    )
    .await
    .unwrap();
    let mut limited = engine.fixture.session("late-reset", Vec::new());
    limited.session.usage_limit = Some(UsageLimit {
        resets_at: Some(now - 60_000),
        resume_at_reset: false,
        rotation_error: None,
        account_block: None,
    });
    engine
        .fixture
        .save(
            &limited,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    super::super::run::<SessionsUsageLimitUpdate>(
        &engine,
        "late-reset-arm",
        "late-reset",
        json!({"resumeAtReset":true}),
    )
    .await
    .unwrap();
    engine.core().rotation_pending().await.unwrap();
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    let queued = engine.fixture.find(&late).await.unwrap();
    assert_eq!(queued.session.queued_messages.len(), 1);
    assert_ne!(
        queued.session.queue_status,
        Some(minicode_protocol::sessions::QueueStatus::Paused)
    );
    assert!(
        !queued
            .session
            .blocks
            .iter()
            .any(|b| matches!(&**b, Block::User(_)))
    );
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    engine.until(&late, "queue released", |v| v.session.queued_messages.is_empty() && v.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.text == "Queued until rotation finishes"))).await;
    engine
        .until("late-reset", "reset rearmed", |v| {
            v.session.blocks.iter().any(
                |b| matches!(&**b, Block::User(u) if u.text == "Continue from where you left off."),
            )
        })
        .await;
    assert!(
        engine
            .command(
                SessionsQueue::NAME,
                "barrier",
                json!({"sessionId":"missing", "text":"none"})
            )
            .await
            .is_err()
    );
    engine.stop().await;
}
