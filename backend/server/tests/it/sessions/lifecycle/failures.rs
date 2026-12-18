use super::*;

const STORAGE_FAILED: &str =
    "Session storage failed during this turn. Inspect its work before continuing.";

const RETRY_SETTLE: Duration = Duration::from_secs(1);

async fn seed_conversation(engine: &Engine, id: &str) {
    let created = engine.fixture.find(id).await.unwrap();
    let mut seeded = created.clone();
    seeded.revision = 2;
    seeded.session.provider_session_id = Some("conversation".to_owned());
    engine
        .fixture
        .save(
            &seeded,
            Some(&created),
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_event_save_ends_the_turn_interrupted() {
    if !in_probe() {
        run_probe(
            module_path!(),
            "a_failed_event_save_ends_the_turn_interrupted",
            "MINICODE_TEST_FAULT",
            "session_save_events",
        );
        return;
    }
    let delta = emit(HarnessEvent::MessageDelta {
        text: "Never handed over".to_owned(),
    });
    let harness = ScriptedHarness::new(vec![submit(), delta, ask_approval("1")]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    seed_conversation(&engine, &id).await;
    let mut events = engine.events();
    engine.send(&id, "send", "Work").await.unwrap();
    saved_at(&mut events, &id, 4, async || {
        engine.fixture.find(&id).await.unwrap().status == SessionStatus::Interrupted
    })
    .await;
    let calls = engine.harness.calls();
    assert!(
        !calls.iter().any(|call| matches!(call, Call::Submit { .. })),
        "the turn was handed over: {calls:#?}"
    );
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(value.status, SessionStatus::Interrupted);
    assert_eq!(said(&value), "");
    assert!(!value.session.busy && !awaits_approval(&value));
    assert_eq!(
        notices(&value).last(),
        Some(&(STORAGE_FAILED.to_owned(), Some(NoticeKind::Error)))
    );
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("interrupted")
    );
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_settlement_saves_again_a_second_later() {
    if !in_probe() {
        run_probe(
            module_path!(),
            "a_failed_settlement_saves_again_a_second_later",
            "MINICODE_TEST_FAULT",
            "session_save_settled",
        );
        return;
    }
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    let mut events = engine.events();
    let sent = tokio::time::Instant::now();
    engine.send(&id, "send", "Work").await.unwrap();
    saved_at(&mut events, &id, 5, async || true).await;
    let row = engine.fixture.find(&id).await.unwrap();
    eprintln!(
        "the settlement fails once; the row reads {:?} at revision {} until its retry saves 6",
        row.status, row.revision
    );
    saved_at(&mut events, &id, 6, async || {
        engine.fixture.find(&id).await.unwrap().status == SessionStatus::Interrupted
    })
    .await;
    let waited = sent.elapsed();
    assert!(
        (RETRY_SETTLE..RETRY_SETTLE * 2).contains(&waited),
        "the settlement saved again after {waited:?}"
    );
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(value.status, SessionStatus::Interrupted);
    assert!(!value.session.busy);
    assert_eq!(
        notices(&value).last(),
        Some(&(STORAGE_FAILED.to_owned(), Some(NoticeKind::Error)))
    );
    assert!(parked(&engine.harness.calls()));
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("interrupted")
    );
    engine.stop().await;
}
