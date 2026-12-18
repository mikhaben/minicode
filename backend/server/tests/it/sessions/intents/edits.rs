use super::*;

#[tokio::test]
async fn an_edit_rewinds_then_resends_the_replacement() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::TurnStarted {
            provider_turn_id: "t1".to_owned(),
        }),
        emit(HarnessEvent::Context {
            used: Some(10_471),
            window: Some(272_000),
        }),
        ask_approval("a1"),
        ScriptStep::Respond,
        emit(HarnessEvent::MessageDelta {
            text: "Old answer".to_owned(),
        }),
        completed(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "original", "Original").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let replacement = json!({ "text": "Replacement" });
    assert_eq!(
        refused(run::<SessionsEditLastTurn>(&engine, "busy-edit", &id, replacement.clone()).await),
        (ErrorCode::Busy, Some("session_running".to_owned()))
    );
    approve(&engine, &id, "a1").await;
    let first = engine.until(&id, "the first turn", idle).await;
    assert_eq!(
        first.session.context.as_ref().map(|context| context.used),
        Some(10_471)
    );

    let receipt = run::<SessionsEditLastTurn>(&engine, "edit", &id, replacement.clone())
        .await
        .unwrap();
    assert_eq!(
        run::<SessionsEditLastTurn>(&engine, "edit", &id, replacement)
            .await
            .unwrap(),
        receipt
    );
    let edited = engine
        .until(&id, "the replacement settles", |value| {
            idle(value) && value.revision > receipt.revision
        })
        .await;
    assert_eq!(texts(&edited), ["Replacement"]);
    assert_eq!(edited.session.context, None);
    let calls = engine.harness.calls();
    let rewind = calls
        .iter()
        .position(|call| {
            matches!(call, Call::Control { op: SessionControl::Rewind { provider_turn_id }, .. }
                if provider_turn_id.as_deref() == Some("t1"))
        })
        .expect("a rewind of turn t1");
    let resend = calls
        .iter()
        .position(|call| matches!(call, Call::Submit { input, .. } if input.text == "Replacement"))
        .expect("the replacement");
    assert!(rewind < resend, "{calls:#?}");
    assert_eq!(submits(&calls).len(), 2);
    engine.stop().await;
}

#[tokio::test]
async fn a_refused_rewind_restores_the_transcript() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::MessageDelta {
            text: "Original answer".to_owned(),
        }),
        completed(),
        ScriptStep::Control(Err(HarnessError::Protocol {
            message: "Rewind refused".to_owned(),
        })),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn", idle).await;
    let receipt =
        run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({ "text": "Replacement" }))
            .await
            .unwrap();
    let restored = engine
        .until(&id, "the edit fails", |value| {
            idle(value) && value.revision > receipt.revision
        })
        .await;
    let texts = texts(&restored);
    assert_eq!(texts[..2], ["Original", "Original answer"]);
    assert!(texts[2].contains("Rewind refused"), "{texts:?}");
    assert_eq!(texts.len(), 3);
    let Block::System(notice) = &*restored.session.blocks[2] else {
        panic!("the failure is a notice");
    };
    assert_eq!(notice.notice, Some(NoticeKind::Error));
    let stored = engine
        .fixture
        .rows(&format!(
            "SELECT block_id FROM session_blocks WHERE session_id = '{id}' ORDER BY ord"
        ))
        .await;
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[0][0].as_deref(), Some("initial"));
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn stopping_an_edit_before_rewind_refusal_keeps_the_original_blocks() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::MessageDelta {
            text: "Original answer".into(),
        }),
        completed(),
        ScriptStep::Control(Err(HarnessError::Protocol {
            message: "Rewind refused".into(),
        })),
    ]);
    let gate = harness.gate_controls();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "original settled", idle).await;
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .calls_until("rewind held", |calls| {
            calls.iter().any(|call| {
                matches!(
                    call,
                    Call::Control {
                        op: SessionControl::Rewind { .. },
                        ..
                    }
                )
            })
        })
        .await;
    let editing = engine.fixture.find(&id).await.unwrap();
    run::<SessionsCancel>(&engine, "stop-edit", &id, json!({"runId":editing.run_id}))
        .await
        .unwrap();
    gate.release();
    let stopped = engine.until(&id, "cancelled edit settled", idle).await;
    assert_eq!(
        texts(&stopped).into_iter().take(2).collect::<Vec<_>>(),
        ["Original", "Original answer"]
    );
    let stored = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        texts(&stored).into_iter().take(2).collect::<Vec<_>>(),
        ["Original", "Original answer"]
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}
