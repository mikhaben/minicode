use super::*;

async fn stored_until(
    engine: &Engine,
    id: &str,
    ready: impl Fn(&minicode_protocol::sessions::HostSession) -> bool,
) {
    let mut events = engine.events();
    let ready = async || {
        engine
            .fixture
            .find(id)
            .await
            .is_some_and(|value| ready(&value))
    };
    if !ready().await {
        saved_at(&mut events, id, 1, ready).await;
    }
}

async fn compaction_list_visibility(automatic: bool, seen: bool) {
    use minicode_harness::api::HarnessEvent;
    use minicode_protocol::sessions::{SessionsCompact, TurnState};
    use minicode_sessions::metadata::SessionPatch;
    let clock = ManualClock::new(START);
    let gate = minicode_testkit::Gate::default();
    let mut script = first_turn();
    script.extend([
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::Context {
            used: Some(123),
            window: Some(1000),
        })),
        ScriptStep::Wait(gate.clone()),
        completed(),
        quiescent(),
    ]);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(script),
        clock.clock(),
        Wiring {
            settled: vec![Arc::new(OutcomeProjection(count.clone()))],
            ..Wiring::default()
        },
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Substantive work").await.unwrap();
    engine
        .until(&id, "substantive turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    let key = SessionId(id.clone());
    let before = if seen {
        engine
            .module
            .api()
            .update_session(
                AppId::MINICODE,
                &key,
                SessionPatch {
                    seen_at: Some(START),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap()
    } else {
        engine
            .module
            .api()
            .summary_any_app(&key)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(before.status, SessionStatus::Idle);
    assert_eq!(
        before.latest_turn.as_ref().unwrap().state,
        TurnState::Settled
    );
    assert_eq!(unseen(&before), !seen);
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    tokio::time::pause();
    clock.set_ms(START + FIFTY_MINUTES);
    if automatic {
        fire(&engine, &clock, START + FIFTY_MINUTES).await;
    } else {
        run::<SessionsCompact>(&engine, "user-compact", &id, json!({}))
            .await
            .unwrap();
    }
    stored_until(&engine, &id, |value| {
        value
            .session
            .context
            .as_ref()
            .is_some_and(|context| context.used == 123)
    })
    .await;
    barrier(&engine).await;
    let running = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    if automatic {
        unchanged_list_state(&before, &running);
    } else {
        assert_eq!(running.status, SessionStatus::Running);
        assert!(running.updated_at > before.updated_at);
    }
    gate.release();
    stored_until(&engine, &id, |value| value.status == SessionStatus::Idle).await;
    barrier(&engine).await;
    let after = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unseen(&after), !automatic || !seen);
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        if automatic { 1 } else { 2 }
    );
    if automatic {
        unchanged_list_state(&before, &after);
    } else {
        assert_ne!(after.latest_turn, before.latest_turn);
    }
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    barrier(&engine).await;
    let reconnected = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    unchanged_list_state(&after, &reconnected);
    engine.stop().await;
}

#[tokio::test]
async fn automatic_compaction_keeps_the_seen_list_state() {
    compaction_list_visibility(true, true).await;
}

#[tokio::test]
async fn automatic_compaction_preserves_the_same_unseen_completion() {
    compaction_list_visibility(true, false).await;
}

#[tokio::test]
async fn a_summary_without_optional_maintenance_metadata_keeps_its_turn() {
    let clock = ManualClock::new(START);
    let (engine, id, _) = started(ScriptedHarness::new(first_turn()), &clock).await;
    let key = SessionId(id.clone());
    let before = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    engine
        .fixture
        .sql(&format!(
            "UPDATE sessions SET body = json_remove(body, '$.maintenance') WHERE id = '{id}'"
        ))
        .await;
    unchanged_list_state(
        &before,
        &engine
            .module
            .api()
            .summary_any_app(&key)
            .await
            .unwrap()
            .unwrap(),
    );
    engine.stop().await;
}

#[tokio::test]
async fn user_compaction_remains_visible_in_the_list() {
    compaction_list_visibility(false, true).await;
}

#[tokio::test]
async fn failed_cancelled_or_exited_maintenance_preserves_the_list() {
    use minicode_harness::api::{HarnessEvent, TurnOutcome};
    use minicode_sessions::metadata::SessionPatch;
    for terminal in [
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed {
                message: "Compaction failed".into(),
                auth_required: false,
                unavailable: None,
            },
        }),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        ScriptStep::Exit {
            code: Some(1),
            signal: None,
        },
    ] {
        let clock = ManualClock::new(START);
        let gate = minicode_testkit::Gate::default();
        let mut script = first_turn();
        script.extend([
            ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::Context {
                used: Some(123),
                window: Some(1000),
            })),
            ScriptStep::Wait(gate.clone()),
            terminal,
        ]);
        let (engine, id, _) = started(ScriptedHarness::new(script), &clock).await;
        let key = SessionId(id.clone());
        let before = engine
            .module
            .api()
            .update_session(
                AppId::MINICODE,
                &key,
                SessionPatch {
                    seen_at: Some(START),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap();
        tokio::time::pause();
        fire(&engine, &clock, START + FIFTY_MINUTES).await;
        stored_until(&engine, &id, |value| {
            value
                .session
                .context
                .as_ref()
                .is_some_and(|context| context.used == 123)
        })
        .await;
        unchanged_list_state(
            &before,
            &engine
                .module
                .api()
                .summary_any_app(&key)
                .await
                .unwrap()
                .unwrap(),
        );
        gate.release();
        compact_settled(&engine, &id).await;
        barrier(&engine).await;
        unchanged_list_state(
            &before,
            &engine
                .module
                .api()
                .summary_any_app(&key)
                .await
                .unwrap()
                .unwrap(),
        );
        engine.stop().await;
        tokio::time::resume();
    }
}

#[tokio::test]
async fn native_compaction_metadata_keeps_the_seen_list_state() {
    use minicode_harness::api::HarnessEvent;
    use minicode_sessions::metadata::SessionPatch;
    let clock = ManualClock::new(START);
    let gate = minicode_testkit::Gate::default();
    let unknown = minicode_testkit::Gate::default();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ObjectivesDelivered {
            hash: Some("delivered".into()),
        })),
        completed(),
        quiescent(),
        ScriptStep::Wait(gate.clone()),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ObjectivesDelivered {
            hash: Some(minicode_harness::shared::objectives::UNKNOWN.into()),
        })),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::Context {
            used: Some(123),
            window: Some(1000),
        })),
        ScriptStep::Wait(unknown.clone()),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ContextUnknown)),
    ]);
    let (engine, id, _) = started(harness, &clock).await;
    let key = SessionId(id.clone());
    let before = engine
        .module
        .api()
        .update_session(
            AppId::MINICODE,
            &key,
            SessionPatch {
                seen_at: Some(START),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    clock.set_ms(START + FIFTY_MINUTES);
    gate.release();
    engine
        .until(&id, "native compaction context estimate", |value| {
            value
                .session
                .context
                .as_ref()
                .is_some_and(|context| context.used == 123)
        })
        .await;
    barrier(&engine).await;
    let measured = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(measured.updated_at, before.updated_at);
    assert_eq!(measured.latest_turn, before.latest_turn);
    assert_eq!(measured.status, before.status);
    assert_eq!(measured.seen_at, before.seen_at);
    unknown.release();
    engine
        .until(&id, "native compaction invalidates context", |value| {
            value.session.context.is_none()
        })
        .await;
    barrier(&engine).await;
    let after = engine
        .module
        .api()
        .summary_any_app(&key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.latest_turn, before.latest_turn);
    assert_eq!(after.status, before.status);
    assert!(after.updated_at <= after.seen_at.unwrap());
    engine.stop().await;
}
