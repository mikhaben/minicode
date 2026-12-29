use super::*;

#[tokio::test]
async fn a_group_decline_preserves_only_the_pointer_that_fit_the_dispatched_context() {
    let late = Gate::default();
    let preparation = HoldMixedPreparation::new("Claim second");
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: Some(late.clone()),
            then: Some("declined".into()),
        },
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: false }),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        submit(),
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ])
    .with_safe_input();
    let e = preparing_engine(Fixture::with_agents().await, preparation.clone(), harness).await;
    let parent = e.create("parent").await;
    seed_children(&e.fixture, &parent, 2).await;
    e.send(&parent, "first", "Coordinate").await.unwrap();
    e.until(&parent, "running", |s| s.session.busy).await;
    let one = AgentMessage {
        to: parent.clone(),
        ..question(0, "first body")
    };
    let two = passive_update(1, &parent, "second body");
    record_reports(&e.fixture, vec![one, two], "pending").await;
    e.module.api().reports_ready().await;
    e.until(&parent, "unconfirmed steer", |s| {
        !s.session.uncertain_queue_ids.is_empty()
    })
    .await;
    e.command("sessions.cancel", "stop", json!({"sessionId":parent}))
        .await
        .unwrap();
    e.until(&parent, "stopped", |s| !s.session.busy).await;
    let rows=e.fixture.rows("SELECT messages FROM agent_batches WHERE delivery_id LIKE 'uncertain:%' ORDER BY rowid").await;
    assert_eq!(rows.len(), 2);
    let first: Vec<AgentMessage> = serde_json::from_str(rows[0][0].as_deref().unwrap()).unwrap();
    let envelope = minicode_transcript::agent_app::agent_batch_text(
        &first,
        minicode_transcript::agent_app::BatchPart::Later,
    );
    let room = envelope.chars().count() + "[prepared]\n".len() + 2;
    let limit = minicode_sessions::command::PROMPT_CHARS as usize;
    e.send(&parent, "large", &"x".repeat(limit - room))
        .await
        .unwrap();
    let calls = e
        .calls_until("only one pointer fit the turn", |calls| {
            submits(calls).len() == 2
        })
        .await;
    let text = &submits(&calls)[1].text;
    assert!(
        text.starts_with(&envelope),
        "{}",
        text.chars().take(900).collect::<String>()
    );
    e.until(&parent, "the context was delivered", |s| {
        !s.session.busy && s.session.blocks.iter().any(|b| {
            matches!(&**b, Block::User(u) if u.id.ends_with(":context") && u.accepted_at.is_some())
        })
    })
    .await;
    e.send(&parent, "claim", "Claim second").await.unwrap();
    tokio::time::timeout(WAIT, preparation.started.released())
        .await
        .unwrap();
    let states = e
        .fixture
        .rows("SELECT state FROM agent_batches WHERE delivery_id LIKE 'uncertain:%' ORDER BY rowid")
        .await;
    assert_eq!(
        states,
        [vec![Some("accepted".into())], vec![Some("claimed".into())]]
    );
    late.release();
    e.until(&parent, "only one body remains uncertain", |s| {
        s.session.blocks.iter().any(|b| {
            matches!(&**b, Block::User(u)
            if u.id.starts_with("uncertain-input:") && u.agent_messages.len() == 1
            && u.agent_messages[0].delivery_id.as_deref() == Some("s-0000"))
        })
    })
    .await;
    preparation.finish.release();
    e.until(&parent, "the third turn settled", |s| !s.session.busy)
        .await;
    e.send(&parent, "last", "Continue").await.unwrap();
    let calls = e
        .calls_until("the second finding was restored", |calls| {
            submits(calls).len() == 4
        })
        .await;
    assert!(
        !submits(&calls)[2]
            .text
            .contains("minicode-cli sessions read")
    );
    let text = &submits(&calls)[3].text;
    assert!(
        text.contains("second body")
            && !text.contains("first body")
            && !text.contains("minicode-cli sessions read"),
        "{text}"
    );
    e.stop().await;
}

#[tokio::test]
async fn a_late_receipt_closes_the_uncertain_part_that_told_the_parent_to_wait() {
    for withdraw_first in [true, false] {
        let reply = Gate::default();
        let write = Gate::default();
        let harness = ScriptedHarness::new(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::Wait(write.clone()),
            ScriptStep::SafeInputLifecycle {
                first: "completed".into(),
                gate: Some(reply.clone()),
                then: Some("started".into()),
            },
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ])
        .with_safe_input();
        let engine = engine(Fixture::with_agents().await, harness).await;
        let parent = engine.create("parent").await;
        seed_children(&engine.fixture, &parent, 3).await;
        engine.send(&parent, "first", "Coordinate").await.unwrap();
        engine
            .until(&parent, "parent running", |s| s.session.busy)
            .await;
        let reports = (0..3)
            .map(|i| AgentMessage {
                to: parent.clone(),
                ..question(i, &"q".repeat(90_000))
            })
            .collect();
        record_reports(&engine.fixture, reports, "pending").await;
        engine.module.api().reports_ready().await;
        let calls = engine
            .calls_until("the first part entered the harness", |calls| {
                !taken(calls).is_empty()
            })
            .await;
        let offered = taken(&calls)[0];
        assert!(offered.ends_with(MORE_PENDING));
        engine
            .command("sessions.cancel", "stop", json!({"sessionId":parent}))
            .await
            .unwrap();
        if withdraw_first {
            close_question(&engine, "s-0001").await;
            close_question(&engine, "s-0002").await;
        }
        write.release();
        let moved = engine
            .until(&parent, "the part moved out of the stopped queue", |s| {
                !s.session.busy
                    && s.session
                        .blocks
                        .iter()
                        .any(|b| b.id().starts_with("uncertain-input:"))
            })
            .await;
        let part = moved
            .session
            .blocks
            .iter()
            .find_map(|b| match &**b {
                Block::User(u) if u.id.starts_with("uncertain-input:") => Some(u),
                _ => None,
            })
            .unwrap();
        assert!(
            part.text.ends_with(MORE_PENDING),
            "the move lost the instruction to wait"
        );
        if withdraw_first {
            assert_eq!(part.agent_messages.len(), 1);
            assert!(!part.text.contains("s-0001"));
        } else {
            assert_eq!(part.text, offered);
        }
        reply.release();
        engine
            .until(&parent, "the part was confirmed late", |s| {
                s.session.blocks.iter().any(
                    |b| matches!(&**b,Block::User(u) if u.id==part.id && u.accepted_at.is_some()),
                )
            })
            .await;
        if !withdraw_first {
            close_question(&engine, "s-0002").await;
            engine
                .fixture
                .store
                .write(|tx| {
                    Ledger::new().reevaluate(tx)?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        barrier(&engine).await;
        let rows=engine.fixture.rows("SELECT delivery_id FROM agent_batches WHERE delivery_id LIKE 'close:%' AND state IN ('pending','claimed','accepted')").await;
        assert_eq!(rows, [vec![Some("close:s-0000".to_owned())]]);
        engine.stop().await;
    }
}

#[tokio::test]
async fn withdrawing_the_last_question_closes_an_accepted_waiting_part() {
    let gate = Gate::default();
    let mut harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Wait(gate.clone()),
        completed(),
        submit(),
        completed(),
    ]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.steer = false;
    harness = harness.with_descriptor(descriptor);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    seed_children(&engine.fixture, &parent, 2).await;
    for at in 0..2 {
        let asked = AgentMessage {
            to: parent.clone(),
            ..question(at, &"q".repeat(130_000))
        };
        record_report(&engine.fixture, &asked, "pending").await;
    }
    engine.module.api().reports_ready().await;
    let calls = engine
        .calls_until("first part", |calls| !submits(calls).is_empty())
        .await;
    assert!(submits(&calls)[0].text.ends_with(MORE_PENDING));
    close_question(&engine, "s-0001").await;
    engine.module.api().reports_ready().await;
    gate.release();
    engine
        .until(&parent, "the withdrawal is processed", settled)
        .await;
    barrier(&engine).await;
    let rows = engine
        .fixture
        .rows("SELECT delivery_id FROM agent_batches WHERE delivery_id LIKE 'close:%'")
        .await;
    assert_eq!(rows, [vec![Some("close:s-0000".to_owned())]]);
    let ended = until_delivered(&engine, &parent, 2, settled).await;
    assert_eq!(delivered_ids(&ended), ["s-0000", "close:s-0000"]);
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}
