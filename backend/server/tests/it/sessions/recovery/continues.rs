use super::*;
use crate::sessions::scripts::continues;

fn resumed(calls: &[Call]) -> Vec<Option<String>> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request.resume.as_ref().map(|resume| resume.0.clone())),
            _ => None,
        })
        .collect()
}

fn last_notice(value: &HostSession) -> Option<(String, Option<NoticeKind>)> {
    match &**value.session.blocks.last()? {
        Block::System(system) => Some((system.text.clone(), system.notice)),
        _ => None,
    }
}

#[tokio::test]
async fn interrupts_a_running_turn_and_continues_it_once() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs on its conversation", |value| {
            value.status == SessionStatus::Running && value.session.provider_session_id.is_some()
        })
        .await;
    let fixture = engine.stop().await;
    let stopped = fixture.find(&id).await.unwrap();
    assert_eq!(stopped.status, SessionStatus::Interrupted);
    assert!(!stopped.session.busy);
    assert!(first_user(&stopped).duration_ms.is_some());
    assert_eq!(
        last_notice(&stopped),
        Some((INTERRUPTED.to_owned(), Some(NoticeKind::Interrupt)))
    );
    let conversation = stopped.session.provider_session_id.clone();

    let restarted = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, restarted, Clock::system()).await;
    let continued = engine
        .until(&id, "the continue settles", |value| {
            value.status == SessionStatus::Idle && value.session.blocks.len() == 3
        })
        .await;
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(
        inputs
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    assert_eq!(resumed(&calls), [conversation]);
    assert!(matches!(&*continued.session.blocks[2], Block::User(user) if user.text == CONTINUE));
    let fixture = engine.stop().await;

    let again = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    boot_settled(&again, &id).await;
    assert!(again.harness.calls().is_empty());
    again.stop().await;
}

#[tokio::test]
async fn marks_a_crashed_turn_interrupted_and_continues_only_a_resumable_one() {
    let fixture = Fixture::new().await;
    crashed(&fixture, "resumable", Some("conversation")).await;
    crashed(&fixture, "fresh", None).await;
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    let continued = engine
        .until("resumable", "the continue settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    assert_eq!(first_user(&continued).duration_ms, Some(2_000));
    let calls = engine.harness.calls();
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    assert_eq!(resumed(&calls), [Some("conversation".to_owned())]);

    let fresh = engine.fixture.find("fresh").await.unwrap();
    assert_eq!(fresh.status, SessionStatus::Interrupted);
    assert!(!fresh.session.busy);
    assert_eq!(first_user(&fresh).duration_ms, Some(2_000));
    assert_eq!(
        last_notice(&fresh),
        Some((INTERRUPTED.to_owned(), Some(NoticeKind::Interrupt)))
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_the_daemon_shutdown_overtakes_is_never_continued() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), ScriptStep::Interrupt])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs on its conversation", |value| {
            value.status == SessionStatus::Running && value.session.provider_session_id.is_some()
        })
        .await;
    let cancel = json!({ "sessionId": id, "runId": running.run_id.clone().unwrap() });
    engine
        .command(SessionsCancel::NAME, "stop", cancel)
        .await
        .unwrap();
    engine
        .calls_until("the stop reaches the harness", |calls| {
            calls
                .iter()
                .any(|call| matches!(call, Call::Interrupt { .. }))
        })
        .await;
    let fixture = engine.stop().await;
    let stopped = fixture.find(&id).await.unwrap();
    assert_eq!(stopped.status, SessionStatus::Idle);
    assert_ne!(
        last_notice(&stopped),
        Some((INTERRUPTED.to_owned(), Some(NoticeKind::Interrupt)))
    );
    let again = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    boot_settled(&again, &id).await;
    assert!(
        again.harness.calls().is_empty(),
        "{:#?}",
        again.harness.calls()
    );
    again.stop().await;
}

#[tokio::test]
async fn a_fourth_interrupted_continue_in_a_row_is_refused() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs on its conversation", |value| {
            value.status == SessionStatus::Running && value.session.provider_session_id.is_some()
        })
        .await;
    let mut fixture = engine.stop().await;
    for round in 1..=3 {
        let engine = Engine::boot(
            fixture,
            ScriptedHarness::new(vec![submit()]),
            Clock::system(),
        )
        .await;
        engine
            .until(&id, "the continue runs", |value| {
                value.status == SessionStatus::Running && continues(value) == round
            })
            .await;
        fixture = engine.stop().await;
        assert_eq!(
            fixture.find(&id).await.unwrap().status,
            SessionStatus::Interrupted
        );
    }
    let again = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit()]),
        Clock::system(),
    )
    .await;
    boot_settled(&again, &id).await;
    assert!(
        again.harness.calls().is_empty(),
        "{:#?}",
        again.harness.calls()
    );
    let refused = again.fixture.find(&id).await.unwrap();
    assert_eq!(refused.status, SessionStatus::Interrupted);
    assert_eq!(continues(&refused), 3);
    again.stop().await;
}

#[tokio::test]
async fn a_turn_the_harness_never_got_is_requeued_not_continued() {
    let fixture = Fixture::new().await;
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let launcher = Arc::new(HeldOpen {
        base: Launcher {
            harness: harness.clone(),
            also: Vec::new(),
            state_dir: fixture.sandbox.root().join("harness"),
        },
        held: Mutex::new(String::new()),
        entered: Notify::new(),
        release: Notify::new(),
    });
    let started = start_with(
        &fixture,
        Arc::clone(&launcher) as Arc<dyn SessionLauncher>,
        Clock::system(),
        Default::default(),
    )
    .await;
    let engine = Engine {
        fixture,
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        harness: harness.clone(),
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    let warm = engine.create("create-warm").await;
    engine.send(&warm, "warm", "Warm up").await.unwrap();
    engine
        .until(&warm, "the warm session's turn settles", |value| {
            value.status == SessionStatus::Idle && value.session.blocks.len() == 1
        })
        .await;
    let id = engine.create("create").await;
    *launcher.held.lock().unwrap_or_else(PoisonError::into_inner) = id.clone();
    engine.send(&id, "never-sent", "Never sent").await.unwrap();
    launcher.entered.notified().await;
    let stopping = tokio::spawn(engine.stop());
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while !harness
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Park { .. } | Call::Close { .. }))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stop never began"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    launcher.release.notify_one();
    let fixture = stopping.await.unwrap();
    let requeued = fixture.find(&id).await.unwrap();
    assert_eq!(requeued.status, SessionStatus::Idle);
    assert!(
        !requeued
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.text == "Never sent")),
        "{requeued:#?}"
    );
    assert_eq!(
        requeued
            .session
            .queued_messages
            .first()
            .map(|message| message.text.as_str()),
        Some("Never sent")
    );
    assert!(
        !submits(&harness.calls())
            .iter()
            .any(|input| input.text == "Never sent")
    );

    let again = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = again
        .calls_until("the requeued turn is sent", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        ["Never sent"]
    );
    again.stop().await;
}
