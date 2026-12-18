use super::*;

#[tokio::test]
async fn a_turn_ended_before_its_acceptance_arrives_records_it_accepted() {
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let gate = harness.gate_submits();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Quick").await.unwrap();
    let ended = engine
        .until(&id, "the turn ends before its admission returns", |value| {
            value.status == SessionStatus::Idle
                && first_user(value)
                    .turn
                    .is_some_and(|turn| turn.state == TurnState::Settled)
        })
        .await;
    gate.release();
    let turn = first_user(&ended).turn.unwrap();
    assert!(turn.dispatched_at.is_some(), "{turn:?}");
    assert!(turn.accepted_at.is_some(), "{turn:?}");
    engine.stop().await;
}

#[tokio::test]
async fn a_send_rejected_while_stopping_is_requeued_not_continued() {
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Rejected {
        reason: "busy".to_owned(),
        cause: None,
    })]);
    let admission = harness.gate_submits();
    let parking = harness.gate_parks();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "refused", "Refused").await.unwrap();
    engine
        .calls_until("the harness takes the input", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    let dispatched = engine.fixture.find(&id).await.unwrap();
    assert!(
        first_user(&dispatched)
            .turn
            .is_some_and(|turn| turn.dispatched_at.is_some()),
        "{dispatched:#?}"
    );
    let mut events = engine.events();
    let Engine {
        fixture,
        harness,
        workers,
        ..
    } = engine;
    let stopping = tokio::spawn(async move { workers.stop().await });
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while !harness
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Park { .. }))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stop never began"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    admission.release();
    loop {
        if fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status != SessionStatus::Running)
        {
            break;
        }
        assert!(
            tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_ok(),
            "the rejected turn never settled"
        );
    }
    parking.release();
    stopping.await.unwrap();

    let requeued = fixture.find(&id).await.unwrap();
    assert_eq!(requeued.status, SessionStatus::Idle, "{requeued:#?}");
    assert!(
        !requeued
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.text == "Refused")),
        "{requeued:#?}"
    );
    assert_eq!(
        requeued
            .session
            .queued_messages
            .first()
            .map(|message| message.text.as_str()),
        Some("Refused")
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
        ["Refused"]
    );
    again.stop().await;
}

#[tokio::test]
async fn a_send_rejected_while_running_fails_and_is_not_requeued() {
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Rejected {
        reason: "busy".to_owned(),
        cause: None,
    })]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "refused", "Refused").await.unwrap();
    let failed = engine
        .until(&id, "the rejected turn fails", |value| {
            value.status != SessionStatus::Running
        })
        .await;
    let turn = first_user(&failed).turn.unwrap();
    assert_eq!(turn.state, TurnState::Failed, "{turn:?}");
    assert!(turn.dispatched_at.is_some(), "{turn:?}");
    assert!(failed.session.queued_messages.is_empty(), "{failed:#?}");
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_rejection_after_its_turn_settled_while_stopping_is_requeued() {
    let fixture = Fixture::new().await;
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Rejected {
        reason: "busy".to_owned(),
        cause: None,
    })]);
    let admission = harness.gate_submits();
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
    let id = engine.create("create").await;
    engine.send(&id, "refused", "Refused").await.unwrap();
    engine
        .calls_until("the harness takes the input", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    let other = engine.create("create-other").await;
    *launcher.held.lock().unwrap_or_else(PoisonError::into_inner) = other.clone();
    engine.send(&other, "opening", "Opening").await.unwrap();
    launcher.entered.notified().await;

    let mut events = engine.events();
    let Engine {
        fixture, workers, ..
    } = engine;
    let stopping = tokio::spawn(async move { workers.stop().await });
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    let mut until = async |what: &str, done: &dyn Fn(&HostSession) -> bool| loop {
        if fixture.find(&id).await.is_some_and(|value| done(&value)) {
            return;
        }
        assert!(
            tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_ok(),
            "{what}: not within {:?}; the session is {:#?}",
            crate::support::test_module::WAIT,
            fixture.find(&id).await
        );
    };
    until("the turn settles interrupted", &|value| {
        value.status == SessionStatus::Interrupted
    })
    .await;
    admission.release();
    until("the late rejection requeues the message", &|value| {
        value.status == SessionStatus::Idle
    })
    .await;
    launcher.release.notify_one();
    stopping.await.unwrap();

    let requeued = fixture.find(&id).await.unwrap();
    assert!(
        requeued.session.blocks.is_empty(),
        "the turn and its notice stay: {requeued:#?}"
    );
    assert_eq!(
        requeued
            .session
            .queued_messages
            .first()
            .map(|message| message.text.as_str()),
        Some("Refused")
    );
    let again = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = again
        .calls_until("the requeued turn is sent", |calls| {
            submits(calls).iter().any(|input| input.text == "Refused")
        })
        .await;
    assert!(
        !submits(&calls).iter().any(|input| input.text == CONTINUE),
        "{calls:#?}"
    );
    again.stop().await;
}

#[tokio::test]
async fn the_stop_waits_for_a_rejection_after_the_only_turn_settled() {
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Rejected {
        reason: "busy".to_owned(),
        cause: None,
    })]);
    let admission = harness.gate_submits();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "refused", "Refused").await.unwrap();
    engine
        .calls_until("the harness takes the input", |calls| {
            !submits(calls).is_empty()
        })
        .await;

    let mut events = engine.events();
    let Engine {
        fixture, workers, ..
    } = engine;
    let stopping = tokio::spawn(async move { workers.stop().await });
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    loop {
        if fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Interrupted)
        {
            break;
        }
        assert!(
            tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_ok(),
            "the turn never settled interrupted: {:#?}",
            fixture.find(&id).await
        );
    }
    admission.release();
    stopping.await.unwrap();

    let requeued = fixture.find(&id).await.unwrap();
    assert_eq!(requeued.status, SessionStatus::Idle, "{requeued:#?}");
    assert!(requeued.session.blocks.is_empty(), "{requeued:#?}");
    assert_eq!(
        requeued
            .session
            .queued_messages
            .first()
            .map(|message| message.text.as_str()),
        Some("Refused")
    );
    let again = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = again
        .calls_until("the requeued turn is sent", |calls| {
            submits(calls).iter().any(|input| input.text == "Refused")
        })
        .await;
    assert!(
        !submits(&calls).iter().any(|input| input.text == CONTINUE),
        "{calls:#?}"
    );
    again.stop().await;
}

#[tokio::test]
async fn the_stop_ends_when_a_submit_panics() {
    let harness = ScriptedHarness::new(vec![submit()]);
    let admission = harness.gate_submits();
    harness.panic_submits();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "lost", "Lost").await.unwrap();
    engine
        .calls_until("the harness takes the input", |calls| {
            !submits(calls).is_empty()
        })
        .await;

    let mut events = engine.events();
    let Engine {
        fixture, workers, ..
    } = engine;
    let stopping = tokio::spawn(async move { workers.stop().await });
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    loop {
        if fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Interrupted)
        {
            break;
        }
        assert!(
            tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_ok(),
            "the turn never settled interrupted: {:#?}",
            fixture.find(&id).await
        );
    }
    admission.release();
    assert!(
        tokio::time::timeout_at(deadline, stopping).await.is_ok(),
        "the stop never ended after the submit panicked"
    );

    let interrupted = fixture.find(&id).await.unwrap();
    assert_eq!(interrupted.status, SessionStatus::Interrupted);
    assert!(
        interrupted.session.queued_messages.is_empty(),
        "{interrupted:#?}"
    );
    assert!(
        first_user(&interrupted)
            .turn
            .is_some_and(|turn| turn.dispatched_at.is_some()),
        "{interrupted:#?}"
    );
    let again = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = again
        .calls_until("the turn is continued", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    again.stop().await;
}

#[tokio::test]
async fn a_crash_during_a_wake_never_resends_the_previous_message() {
    let woke = ScriptStep::Emit(minicode_harness::api::HarnessSignal::TurnStarted {
        wake: minicode_protocol::sessions::Wake {
            reason: minicode_protocol::sessions::WakeReason::Background,
            summary: None,
        },
    });
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed(), woke])).await;
    let id = engine.create("create").await;
    engine.send(&id, "commit", "Commit and push").await.unwrap();
    let crashed = engine
        .until(&id, "the wake's run is adopted", |value| {
            value.status == SessionStatus::Running
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::User(user) if user.wake.is_some()))
        })
        .await;
    let requeue = engine
        .fixture
        .rows(&format!(
            "SELECT turn_requeue FROM sessions WHERE id = '{id}'"
        ))
        .await;
    engine.stop().await;

    let fixture = Fixture::new().await;
    let mut value = crashed.clone();
    value.project_id = fixture.project.id.clone();
    let ids: Vec<&str> = value
        .session
        .blocks
        .iter()
        .map(|block| block.id())
        .collect();
    fixture
        .save(
            &value,
            None,
            super::super::changed(&ids),
            SaveEvent::Changed,
        )
        .await;
    if let Some(Some(saved)) = requeue.first().and_then(|row| row.first()) {
        fixture
            .sql(&format!(
                "UPDATE sessions SET turn_requeue = '{}' WHERE id = '{id}'",
                saved.replace('\'', "''")
            ))
            .await;
    }

    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    let recovered = engine
        .until(&id, "the continue settles", |value| {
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
    assert!(
        recovered.session.queued_messages.is_empty(),
        "{recovered:#?}"
    );
    let sent = recovered
        .session
        .blocks
        .iter()
        .filter(|block| matches!(&***block, Block::User(user) if user.text == "Commit and push"))
        .count();
    assert_eq!(sent, 1, "{recovered:#?}");
    assert!(
        recovered
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::System(system) if system.text == INTERRUPTED)),
        "{recovered:#?}"
    );
    assert!(
        recovered
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.wake.is_some())),
        "{recovered:#?}"
    );
    engine.stop().await;
}
