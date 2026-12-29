use super::*;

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
