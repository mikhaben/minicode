use super::*;

#[tokio::test]
async fn sends_turns_on_one_warm_process_and_saves_only_what_changed() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        delta("Found "),
        delta("it"),
        emit(HarnessEvent::MessageCompleted),
        completed(),
        submit(),
        delta("Again"),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let first = engine
        .send(&id, "first", "Inspect the project")
        .await
        .unwrap();
    let settled = engine
        .until(&id, "the first turn settles", |value| {
            idle(value) && value.revision > first.revision
        })
        .await;
    let Block::User(turn) = &*settled.session.blocks[0] else {
        panic!("the turn starts with its user block");
    };
    assert_eq!(turn.id, "first");
    assert!(turn.started_at.is_some() && turn.duration_ms.is_some());
    let model = turn.turn_model.clone().unwrap();
    assert_eq!(
        (model.harness, model.id.as_str()),
        (HarnessId::new("claude"), "claude:sonnet-5")
    );
    assert_eq!(said(&settled), "Found it");
    assert_eq!(settled.session.title, "claude · Inspect the project");
    assert!(!settled.session.busy);
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("settled")
    );

    let second = engine.send(&id, "second", "Next").await.unwrap();
    engine
        .until(&id, "the second turn settles", |value| {
            idle(value) && user_ids(value).len() == 2
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(opens(&calls).len(), 1, "a warm process takes the next turn");
    let inputs = submits(&calls);
    assert_eq!(
        inputs
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        ["Inspect the project", "Next"]
    );
    assert_ne!(inputs[0].run_id, inputs[1].run_id);
    assert_eq!(stopped(&calls), 0);

    let earlier = engine
        .fixture
        .rows(&format!(
            "SELECT block_id, revision FROM session_blocks WHERE session_id = '{id}' \
             AND revision >= {}",
            second.revision
        ))
        .await;
    let rewritten: Vec<_> = earlier
        .iter()
        .filter(|row| row[0].as_deref() == Some("first"))
        .collect();
    assert!(rewritten.is_empty(), "turn two rewrote {rewritten:?}");
    assert_eq!(
        earlier.len(),
        2,
        "turn two writes its user and assistant blocks"
    );
    engine.stop().await;
}

#[tokio::test]
async fn keeps_working_without_a_client_and_replays_a_lost_acknowledgement() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        delta("still working while disconnected"),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let receipt = engine.send(&id, "send-once", "Do the work").await.unwrap();
    assert_eq!(
        engine.send(&id, "send-once", "Do the work").await.unwrap(),
        receipt
    );
    let done = engine.until(&id, "the turn settles", idle).await;
    assert_eq!(said(&done), "still working while disconnected");
    assert_eq!(
        engine.send(&id, "send-once", "Do the work").await.unwrap(),
        receipt
    );
    let calls = engine.harness.calls();
    assert_eq!((opens(&calls).len(), submits(&calls).len()), (1, 1));
    assert_eq!(stopped(&calls), 0);
    assert_eq!(
        conflict_reason(engine.send(&id, "send-once", "Changed payload").await),
        (
            ErrorCode::Conflict,
            Some("command_signature_mismatch".to_owned())
        )
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_command_id_that_names_an_earlier_block_is_refused() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        delta("Found it"),
        emit(HarnessEvent::MessageCompleted),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Inspect").await.unwrap();
    let settled = engine
        .until(&id, "the turn settles", |value| {
            idle(value) && said(value) == "Found it"
        })
        .await;
    let earlier = settled
        .session
        .blocks
        .iter()
        .find(|block| matches!(***block, Block::Assistant(_)))
        .expect("the turn has an assistant block")
        .id()
        .to_owned();

    let sent = engine.send(&id, &earlier, "Again").await;
    let stored = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        stored.session.blocks, settled.session.blocks,
        "the store lost or replaced a block"
    );
    assert_eq!(stored.revision, settled.revision);
    assert_eq!(
        conflict_reason(sent),
        (ErrorCode::Conflict, Some("block_id_in_use".to_owned()))
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn serializes_concurrent_sends_and_accepts_one_approval() {
    let harness = ScriptedHarness::new(vec![submit(), ask_approval("7"), ScriptStep::Respond]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let (one, two) = tokio::join!(
        engine.send(&id, "send", "Work"),
        engine.send(&id, "other-send", "More work")
    );
    let (admitted, refused) = if one.is_ok() { (one, two) } else { (two, one) };
    admitted.unwrap();
    assert_eq!(
        conflict_reason(refused),
        (ErrorCode::Busy, Some("session_running".to_owned()))
    );
    let asked = engine
        .until(&id, "the approval is asked", awaits_approval)
        .await;
    let run = asked.run_id.clone().unwrap();
    assert_eq!(
        conflict_reason(approve(&engine, "approval-0", &id, "stale", "7", "allow").await),
        (ErrorCode::Conflict, Some("stale_run".to_owned()))
    );
    let (first, repeat, other) = tokio::join!(
        approve(&engine, "approval-1", &id, &run, "7", "allow"),
        approve(&engine, "approval-1", &id, &run, "7", "allow"),
        approve(&engine, "approval-2", &id, &run, "7", "deny"),
    );
    assert_eq!(first.unwrap(), repeat.unwrap());
    assert_eq!(
        conflict_reason(other),
        (ErrorCode::Conflict, Some("already_resolved".to_owned()))
    );
    let calls = engine
        .calls_until("the harness gets the decision", |calls| {
            !responds(calls).is_empty()
        })
        .await;
    assert_eq!(
        responds(&calls),
        [&InteractionReply::Approval(PermissionDecision::Allow)]
    );
    assert_eq!(submits(&calls).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn drops_stale_run_events() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        delta("one"),
        completed(),
        delta("late"),
        settle(TurnOutcome::Failed {
            message: "again".to_owned(),
            auth_required: false,
            unavailable: None,
        }),
        ScriptStep::Emit(HarnessSignal::Bound {
            resume: minicode_harness::api::ResumeRef("after".to_owned()),
            model: None,
            transcript: None,
        }),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let value = engine
        .until(&id, "the later conversation is stored", |value| {
            value.session.provider_session_id.as_deref() == Some("after")
        })
        .await;
    assert_eq!(said(&value), "one");
    assert!(notices(&value).is_empty(), "{:?}", notices(&value));
    assert_eq!(value.status, SessionStatus::Idle);
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("settled")
    );
    engine.stop().await;
}

#[tokio::test]
async fn keeps_the_harness_warm_after_a_cancel() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Interrupt,
        settle(TurnOutcome::Cancelled),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    let params = json!({ "sessionId": id, "runId": running.run_id.unwrap() });
    engine
        .command(SessionsCancel::NAME, "stop", params)
        .await
        .unwrap();
    let stopped_turn = engine.until(&id, "the turn stops", idle).await;
    assert!(notices(&stopped_turn).is_empty());
    assert_eq!(
        turn_state(&engine.fixture, &id).await.as_deref(),
        Some("stopped")
    );
    engine.send(&id, "next", "Correction").await.unwrap();
    engine
        .until(&id, "the next turn settles", |value| {
            idle(value) && user_ids(value).len() == 2
        })
        .await;
    let calls = engine.harness.calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    assert_eq!((opens(&calls).len(), stopped(&calls)), (1, 0));
    engine.stop().await;
}

#[tokio::test]
async fn parks_a_harness_whose_turn_failed() {
    let thrown = vec![
        submit(),
        settle(TurnOutcome::Failed {
            message: "provider exited".to_owned(),
            auth_required: false,
            unavailable: None,
        }),
    ];
    let event = vec![
        submit(),
        emit(HarnessEvent::Error {
            message: "stream died".to_owned(),
            continues: false,
            auth_required: false,
            unavailable: None,
        }),
        completed(),
    ];
    for (script, line) in [(thrown, "provider exited"), (event, "stream died")] {
        let engine = Engine::start(ScriptedHarness::new(script)).await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        let failed = engine.until(&id, "the turn fails", idle).await;
        assert_eq!(
            notices(&failed),
            vec![(line.to_owned(), Some(NoticeKind::Error))]
        );
        assert_eq!(
            turn_state(&engine.fixture, &id).await.as_deref(),
            Some("failed")
        );
        engine
            .calls_until("the failed process is parked", parked)
            .await;
        engine.stop().await;
    }
}

fn bound_then_failed() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Emit(HarnessSignal::Bound {
            resume: ResumeRef("conv-1".into()),
            model: None,
            transcript: None,
        }),
        submit(),
        settle(TurnOutcome::Failed {
            message: "no answer".to_owned(),
            auth_required: false,
            unavailable: None,
        }),
    ]
}

#[tokio::test]
async fn the_next_open_says_whether_the_parked_conversation_was_written() {
    for empty in [true, false] {
        let harness = ScriptedHarness::new(vec![submit(), completed()])
            .with_park_ref(ResumeRef("conv-1".into()), empty)
            .then(bound_then_failed());
        let engine = Engine::start(harness).await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        engine.until(&id, "the turn fails", idle).await;
        engine.calls_until("the process is parked", parked).await;
        engine.send(&id, "second", "Second").await.unwrap();
        let calls = engine
            .calls_until("the second turn ran", |calls| submits(calls).len() == 2)
            .await;
        let again = opens(&calls)[1];
        assert_eq!(
            (again.resume.clone(), again.resume_empty),
            (Some(ResumeRef("conv-1".into())), empty),
            "empty {empty}"
        );
        let stored = engine.fixture.find(&id).await.unwrap();
        assert_eq!(
            stored.session.provider_session_id.as_deref(),
            Some("conv-1")
        );
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_refused_interrupt_parks_through_the_core() {
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .with_park_ref(ResumeRef("conv-1".into()), true)
        .with_refused_interrupts()
        .then(vec![submit()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let params = json!({ "sessionId": id, "runId": running.run_id });
    engine
        .command(SessionsCancel::NAME, "cancel", params)
        .await
        .unwrap();
    engine.until(&id, "the stopped turn ends", idle).await;
    engine.calls_until("the process is parked", parked).await;
    engine.send(&id, "second", "Second").await.unwrap();
    let calls = engine
        .calls_until("the second turn ran", |calls| submits(calls).len() == 2)
        .await;
    let again = opens(&calls)[1];
    assert_eq!(
        (again.resume.clone(), again.resume_empty),
        (Some(ResumeRef("conv-1".into())), true)
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_restart_forgets_that_the_parked_conversation_was_unwritten() {
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .with_park_ref(ResumeRef("conv-1".into()), true)
        .then(bound_then_failed());
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the turn fails", idle).await;
    engine.calls_until("the process is parked", parked).await;
    let fixture = engine.stop().await;

    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::boot(fixture, harness, minicode_kernel::Clock::system()).await;
    engine.send(&id, "second", "Second").await.unwrap();
    let calls = engine
        .calls_until("the turn after the restart ran", |calls| {
            submits(calls).len() == 1
        })
        .await;
    let open = opens(&calls)[0];
    assert_eq!(
        (open.resume.clone(), open.resume_empty),
        (Some(ResumeRef("conv-1".into())), false)
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_signed_out_harness_fails_the_turn_asking_for_sign_in() {
    let harness =
        ScriptedHarness::new(Vec::new()).with_open_error(HarnessError::NotAuthenticated {
            hint: "Run `claude login`".into(),
        });
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let failed = engine.until(&id, "the turn fails", idle).await;
    let notices: Vec<_> = failed
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) => Some((system.text.clone(), system.auth_required)),
            _ => None,
        })
        .collect();
    assert_eq!(notices, [("Run `claude login`".to_owned(), true)]);
    engine.stop().await;
}
