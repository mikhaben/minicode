use super::*;

#[tokio::test]
async fn waits_for_tools_and_native_children_then_resumes_same_conversations_ten_seconds_apart() {
    let tools_a = Gate::default();
    let tools_b = Gate::default();
    let child = Gate::default();
    let harness = claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()])
        .then(streaming(&tools_a, &child))
        .then(streaming(&tools_b, &child));
    let clock = ManualClock::new(1_800_000_000_000);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let a = engine.create("create-a").await;
    let b = engine.create("create-b").await;
    engine.send(&a, "send-a", "Original A").await.unwrap();
    engine.send(&b, "send-b", "Original B").await.unwrap();
    for id in [&a, &b] {
        engine.until(id, "tool and acceptance", |value| value.session.blocks.iter().any(|block| matches!(&**block, Block::Tool(_))) && value.session.blocks.iter().any(|block| matches!(&**block, Block::User(u) if u.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some())))).await;
    }
    let old_ids: Vec<_> = opens(&engine.harness.calls())
        .iter()
        .map(|open| open.session_id.clone())
        .collect();
    let mut req = rotation_request(vec![a.clone(), b.clone()]);
    req.session_ids.sort();
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    tools_a.release();
    shown(&engine, &a, "tool ended").await;
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    tools_b.release();
    shown(&engine, &b, "tool ended").await;
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. } | Call::Park { .. }))
    );
    child.release();
    for id in [&a, &b] {
        shown(&engine, id, "child ended").await;
    }
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    for id in [&a, &b] {
        engine
            .until(id, "rotation interrupt settlement", |value| {
                value.status != SessionStatus::Running
            })
            .await;
    }
    prepared(&engine, &req).await;
    let mut preserved = Vec::new();
    for id in [&a, &b] {
        preserved.push(
            engine
                .fixture
                .find(id)
                .await
                .unwrap()
                .session
                .provider_session_id
                .unwrap(),
        );
    }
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
    submitted(&engine, &req.session_ids[0], 3).await;
    tokio::time::advance(std::time::Duration::from_secs(9)).await;
    clock.set_ms(1_800_000_009_000);
    let early = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(early.next_resume_at.is_some());
    assert_eq!(submits(&engine.harness.calls()).len(), 3);
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    clock.set_ms(1_800_000_010_000);
    engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &req.session_ids[1], 4).await;
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    let calls = engine.harness.calls();
    assert_eq!(
        submits(&calls)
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
    let resumed: Vec<_> = opens(&calls)
        .into_iter()
        .skip(2)
        .map(|open| {
            open.resume
                .as_ref()
                .expect("rotation lost resume")
                .0
                .clone()
        })
        .collect();
    assert!(resumed.iter().all(|id| preserved.contains(id)));
    assert!(
        opens(&calls)
            .iter()
            .skip(2)
            .all(|open| old_ids.contains(&open.session_id))
    );
    keep.cancel();
    keeper.await.unwrap();
    tokio::time::resume();
    engine.stop().await;
}

#[tokio::test]
async fn stop_supersedes_a_saved_rotation_intent() {
    let gate = Gate::default();
    let engine = Engine::start(claude_fake(vec![
        ScriptStep::Submit(Admission::Accepted),
        tool("running"),
        ScriptStep::Wait(gate.clone()),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Do work").await.unwrap();
    engine
        .until(&id, "tool", |v| {
            v.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::Tool(_)))
        })
        .await;
    let req = rotation_request(vec![id.clone()]);
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    engine.core().stop_session(&SessionId(id)).await.unwrap();
    let result = engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    assert!(!result.blockers.is_empty());
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    gate.release();
    engine.stop().await;
}

#[tokio::test]
async fn waiting_intent_survives_recovery_without_an_automatic_prompt() {
    let gate = Gate::default();
    let engine = Engine::start(claude_fake(vec![
        ScriptStep::Submit(Admission::Accepted),
        tool("running"),
        ScriptStep::Wait(gate.clone()),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Original").await.unwrap();
    engine
        .until(&id, "tool", |v| {
            v.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::Tool(_)))
        })
        .await;
    let req = rotation_request(vec![id]);
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    let fixture = engine.stop().await;
    gate.release();
    let recovered = Engine::boot(
        fixture,
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()]),
        minicode_kernel::Clock::system(),
    )
    .await;
    assert_eq!(
        recovered
            .core()
            .rotation_pending()
            .await
            .unwrap()
            .as_slice(),
        std::slice::from_ref(&req)
    );
    recovered
        .core()
        .finish_rotation(req, RotationOutcome::Superseded)
        .await
        .unwrap();
    assert!(submits(&recovered.harness.calls()).is_empty());
    recovered.stop().await;
}

#[tokio::test]
async fn running_minicode_descendants_defer_parent_interruption() {
    let child_done = Gate::default();
    let parent_script = vec![
        ScriptStep::Submit(Admission::Accepted),
        text("parent streaming"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ];
    let child_script = vec![
        ScriptStep::Submit(Admission::Accepted),
        tool("child-command"),
        ScriptStep::Wait(child_done.clone()),
        ended("child-command"),
        completed(),
    ];
    let engine = Engine::start(
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()])
            .then(parent_script)
            .then(child_script),
    )
    .await;
    let parent = engine.create("parent").await;
    let child = engine.create("child").await;
    let original = engine.fixture.find(&child).await.unwrap();
    let mut attached = original.clone();
    attached.revision += 1;
    attached.session.parent_session_id = Some(parent.clone());
    engine
        .fixture
        .save(
            &attached,
            Some(&original),
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    engine
        .send(&parent, "parent-send", "Parent original")
        .await
        .unwrap();
    shown(&engine, &parent, "parent streaming").await;
    engine
        .send(&child, "child-send", "Child original")
        .await
        .unwrap();
    engine
        .until(&child, "child tool", |v| {
            v.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::Tool(_)))
        })
        .await;
    let req = rotation_request(vec![parent.clone()]);
    let waiting = engine.core().prepare_rotation(req.clone()).await.unwrap();
    assert!(
        waiting
            .blockers
            .iter()
            .any(|blocker| blocker.session_id == child)
    );
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    child_done.release();
    engine
        .until(&child, "child settled", |v| v.status == SessionStatus::Idle)
        .await;
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    engine
        .until(&parent, "parent interrupt settled", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    prepared(&engine, &req).await;
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &parent, 3).await;
    assert_eq!(
        submits(&engine.harness.calls())
            .iter()
            .filter(|input| input.text == "Child original")
            .count(),
        1
    );
    engine.stop().await;
}

#[tokio::test]
async fn post_stop_and_post_switch_recovery_never_replays_dispatched_input() {
    for stage in ["switching", "pendingResume", "dispatched"] {
        let engine = Engine::start(claude_fake(vec![
            ScriptStep::Submit(Admission::Accepted),
            text("streaming"),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ]))
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "original", "Original").await.unwrap();
        shown(&engine, &id, "streaming").await;
        let req = rotation_request(vec![id.clone()]);
        engine.core().prepare_rotation(req.clone()).await.unwrap();
        engine
            .until(&id, "stopped stream", |v| v.status == SessionStatus::Idle)
            .await;
        prepared(&engine, &req).await;
        let fixture = engine.stop().await;
        fixture.sql(&format!("UPDATE sessions SET body = json_set(body, '$.rotationContinuation.stage', '{stage}')")).await;
        let recovered = Engine::boot(
            fixture,
            claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()]),
            minicode_kernel::Clock::system(),
        )
        .await;
        assert_eq!(
            recovered
                .core()
                .rotation_pending()
                .await
                .unwrap()
                .as_slice(),
            std::slice::from_ref(&req)
        );
        let result = recovered
            .core()
            .finish_rotation(req.clone(), RotationOutcome::Switched)
            .await
            .unwrap();
        if stage == "dispatched" {
            assert!(!result.blockers.is_empty());
            assert!(submits(&recovered.harness.calls()).is_empty());
        } else {
            submitted(&recovered, &id, 1).await;
            recovered
                .core()
                .finish_rotation(req, RotationOutcome::Switched)
                .await
                .unwrap();
            assert_eq!(submits(&recovered.harness.calls()).len(), 1);
            assert_eq!(
                submits(&recovered.harness.calls())[0].text,
                "Continue from where you left off."
            );
        }
        recovered.stop().await;
    }
}
