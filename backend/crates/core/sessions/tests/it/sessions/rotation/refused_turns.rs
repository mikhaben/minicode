use super::*;

fn refused_turn() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        })),
        completed(),
    ]
}

fn continued_turn() -> Vec<ScriptStep> {
    vec![ScriptStep::Submit(Admission::Accepted), completed()]
}

fn continues_in(value: &minicode_protocol::sessions::HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| matches!(&***block, Block::User(user) if user.text == "Continue from where you left off."))
        .count()
}

#[tokio::test]
async fn two_refused_turns_on_one_place_each_continue_once_after_one_switch() {
    let start = 1_800_000_000_000;
    let clock = ManualClock::new(start);
    let engine = Engine::wired(
        Fixture::new().await,
        claude_fake(continued_turn())
            .then(refused_turn())
            .then(refused_turn()),
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let mut ids = Vec::new();
    for (command, text) in [("send-a", "Original A"), ("send-b", "Original B")] {
        let id = engine.create(&format!("create-{command}")).await;
        engine.send(&id, command, text).await.unwrap();
        engine
            .until(&id, "the refused turn settled paused", |v| {
                v.status == SessionStatus::Idle && v.session.usage_limit.is_some()
            })
            .await;
        ids.push(id);
    }
    let req = rotation_request(Vec::new());
    prepared(&engine, &req).await;
    tokio::time::pause();
    let keep = tokio_util::sync::CancellationToken::new();
    let running = keep.clone();
    let keeper = tokio::spawn(async move {
        while !running.is_cancelled() {
            tokio::task::yield_now().await;
        }
    });
    let first = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(!first.ready);
    submitted(&engine, &ids[0], 3).await;
    let early = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(early.next_resume_at.is_some(), "the second waits its turn");
    assert_eq!(submits(&engine.harness.calls()).len(), 3);
    tokio::time::advance(std::time::Duration::from_secs(10)).await;
    clock.set_ms(start + 10_000);
    engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &ids[1], 4).await;
    keep.cancel();
    keeper.await.unwrap();
    tokio::time::resume();
    for id in &ids {
        let value = engine
            .until(id, "the continue settled", |v| {
                v.status == SessionStatus::Idle && continues_in(v) == 1
            })
            .await;
        assert_eq!(value.session.usage_limit, None);
    }
    let done = engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(done.ready);
    assert_eq!(
        submits(&engine.harness.calls())
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [
            "Original A",
            "Original B",
            "Continue from where you left off.",
            "Continue from where you left off."
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_turn_that_failed_for_sign_in_after_its_limit_gets_no_continue() {
    let engine = Engine::start(claude_fake(continued_turn()).then(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        })),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed {
                message: "Please sign in again.".into(),
                auth_required: true,
                unavailable: None,
            },
        }),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Original").await.unwrap();
    engine
        .until(&id, "the turn failed for sign-in", |v| {
            v.status == SessionStatus::Idle
                && v.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user)
                        if user.turn.as_ref().is_some_and(|turn| turn.error.is_some()))
                })
        })
        .await;
    let req = rotation_request(Vec::new());
    prepared(&engine, &req).await;
    let done = engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(done.ready);
    assert_eq!(
        submits(&engine.harness.calls())
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        ["Original"],
        "no continue for a sign-in failure"
    );
    engine.stop().await;
}
