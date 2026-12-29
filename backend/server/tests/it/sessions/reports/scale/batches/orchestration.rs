use super::*;

#[tokio::test]
async fn mandatory_question_advances_past_oversized_self_stops() {
    let engine = engine(Fixture::with_agents().await, turns(2)).await;
    let parent = engine.create("parent").await;
    seed_children(&engine.fixture, &parent, 3).await;
    for at in 0..2 {
        let stopped = AgentMessage {
            to: parent.clone(),
            kind: AgentMessageKind::Outcome,
            coordination: None,
            stopped_by: Some(minicode_protocol::sessions::Actor::agent(&parent)),
            status: Some(AgentMessageStatus::Stopped),
            policy: Some(DeliveryPolicy::Passive),
            ..child_report(at, &"s".repeat(16_000))
        };
        record_report(&engine.fixture, &stopped, "pending").await;
    }
    let ask = AgentMessage {
        to: parent.clone(),
        ..question(2, &"q".repeat(230_000))
    };
    record_report(&engine.fixture, &ask, "pending").await;
    engine.module.api().reports_ready().await;
    barrier(&engine).await;
    let pending = engine
        .fixture
        .rows("SELECT delivery_id FROM agent_batches WHERE state='pending' ORDER BY rowid")
        .await;
    assert!(
        !pending.iter().any(|r| r[0].as_deref() == Some("s-0002")),
        "mandatory question was left behind"
    );
    let heard = until_delivered(&engine, &parent, 1, settled).await;
    let first = delivered_ids(&heard);
    assert_eq!(first.last().unwrap(), "s-0002");
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.send(&parent, "next", "Next").await.unwrap();
    let done = until_delivered(&engine, &parent, 3, settled).await;
    assert_eq!(
        delivered_ids(&done)
            .into_iter()
            .filter(|id| id != "s-0002")
            .collect::<Vec<_>>(),
        ["s-0000", "s-0001"]
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}

#[tokio::test]
async fn withdrawing_a_question_during_preparation_cannot_spend_a_third_routine_steer() {
    for native in [false, true] {
        let done = Gate::default();
        let prep = HoldMixedPreparation::new("DECIDE");
        let mut script = Vec::new();
        if native {
            script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
                supported: true,
            }));
        }
        script.push(submit());
        script.extend((0..2).map(|_| {
            if native {
                ScriptStep::SafeInput
            } else {
                ScriptStep::Steer(Admission::Accepted)
            }
        }));
        script.extend([
            ScriptStep::Wait(done.clone()),
            completed(),
            submit(),
            completed(),
        ]);
        let harness = ScriptedHarness::new(script);
        let engine = preparing_engine(
            Fixture::with_agents().await,
            prep.clone(),
            if native {
                harness.with_safe_input()
            } else {
                harness
            },
        )
        .await;
        let parent = engine.create("parent").await;
        seed_children(&engine.fixture, &parent, 4).await;
        engine.send(&parent, "start", "Work").await.unwrap();
        engine
            .calls_until("started", |calls| !submits(calls).is_empty())
            .await;
        for at in 0..3 {
            let report = AgentMessage {
                to: parent.clone(),
                kind: AgentMessageKind::Outcome,
                status: Some(AgentMessageStatus::Settled),
                coordination: None,
                ..child_report(at, "ok")
            };
            record_report(&engine.fixture, &report, "pending").await;
            engine.module.api().reports_ready().await;
            if at < 2 {
                until_delivered(&engine, &parent, at + 1, |_| true).await;
            }
        }
        let asked = AgentMessage {
            to: parent.clone(),
            ..question(3, "DECIDE")
        };
        record_report(&engine.fixture, &asked, "pending").await;
        engine.module.api().reports_ready().await;
        tokio::time::timeout(WAIT, prep.started.released())
            .await
            .unwrap();
        close_question(&engine, "s-0003").await;
        prep.finish.release();
        tokio::time::timeout(WAIT, async {
            while engine
                .fixture
                .rows("SELECT state FROM agent_batches WHERE delivery_id='s-0002'")
                .await
                != [vec![Some("pending".to_owned())]]
            {
                assert_eq!(taken(&engine.harness.calls()).len(), 2);
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        done.release();
        let heard = until_delivered(&engine, &parent, 3, settled).await;
        assert_eq!(delivered_ids(&heard), ["s-0000", "s-0001", "s-0002"]);
        assert_eq!(taken(&engine.harness.calls()).len(), 2);
        engine.stop().await;
    }
}

#[tokio::test]
async fn staggered_outcomes_cost_two_steers_and_one_turn() {
    for delayed in [false, true] {
        let done = Gate::default();
        let harness = ScriptedHarness::new(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
            submit(),
            completed(),
        ]);
        let gate = delayed.then(|| harness.gate_controls());
        let preparation = HoldMixedPreparation::new("s-0033");
        let engine = if delayed {
            preparing_engine(Fixture::with_agents().await, preparation.clone(), harness).await
        } else {
            engine(Fixture::with_agents().await, harness).await
        };
        let parent = engine.create("parent").await;
        seed_children(&engine.fixture, &parent, 34).await;
        engine.send(&parent, "start", "Coordinate").await.unwrap();
        engine
            .calls_until("parent started", |calls| !submits(calls).is_empty())
            .await;
        for at in 0..34 {
            let report = AgentMessage {
                to: parent.clone(),
                kind: AgentMessageKind::Outcome,
                coordination: None,
                status: Some(AgentMessageStatus::Settled),
                ..child_report(at, "ok")
            };
            record_report(&engine.fixture, &report, "pending").await;
            engine.module.api().reports_ready().await;
            if !delayed && at < 2 {
                until_delivered(&engine, &parent, at + 1, |_| true).await;
            } else if at == 0 {
                engine
                    .calls_until("first offer", |calls| taken(calls).len() == 1)
                    .await;
            }
            barrier(&engine).await;
        }
        if let Some(gate) = gate {
            gate.release();
            until_delivered(&engine, &parent, 34, |_| true).await;
            tokio::time::timeout(WAIT, preparation.started.released())
                .await
                .unwrap();
            assert_eq!(
                taken(&engine.harness.calls()).len(),
                1,
                "second steer still preparing"
            );
            preparation.finish.release();
        }
        engine
            .calls_until("second steer at harness", |calls| taken(calls).len() >= 2)
            .await;
        barrier(&engine).await;
        assert_eq!(taken(&engine.harness.calls()).len(), 2, "delayed={delayed}");
        done.release();
        let ended = until_delivered(&engine, &parent, 34, settled).await;
        assert_eq!(
            delivered_ids(&ended),
            (0..34).map(|i| format!("s-{i:04}")).collect::<Vec<_>>()
        );
        let calls = engine.harness.calls();
        assert_eq!(taken(&calls).len(), 2);
        assert_eq!(submits(&calls).len(), if delayed { 1 } else { 2 });
        engine.stop().await;
    }
}

#[tokio::test]
async fn ten_self_stops_neither_steer_nor_wake_the_parent() {
    let fixture = Fixture::with_agents().await;
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    let done = Gate::default();
    let mut harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Wait(done.clone()),
        completed(),
    ]);
    for _ in 0..10 {
        harness = harness.then(stopped_turn());
    }
    let engine = Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            agent_endpoint: Some(endpoint),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    engine.send(&parent, "start", "Coordinate").await.unwrap();
    let calls = engine
        .calls_until("parent started", |calls| !submits(calls).is_empty())
        .await;
    let token = calls
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => request.grant.as_ref().map(|grant| grant.token.clone()),
            _ => None,
        })
        .unwrap();
    let grant = engine.core().grants().resolve(&token).unwrap();
    for at in 0..10 {
        let id = attached(&engine, &parent, 1, &format!("create-{at}")).await;
        delegate(&engine, &parent, &id, &format!("work-{at}"), "Work").await;
        engine
            .calls_until("worker started", |calls| submits(calls).len() == at + 2)
            .await;
        assert!(
            engine
                .module
                .api()
                .stop_session_as(&minicode_kernel::SessionId(id), grant.clone())
                .await
                .unwrap()
        );
        until_outcomes(&engine, "worker stopped", |rows| rows.len() == at + 1).await;
    }
    barrier(&engine).await;
    assert_eq!(taken(&engine.harness.calls()), Vec::<&str>::new());
    done.release();
    engine.until(&parent, "parent ended", settled).await;
    barrier(&engine).await;
    assert_eq!(submits(&engine.harness.calls()).len(), 11);
    assert_eq!(
        outcome_policies(&engine)
            .await
            .iter()
            .filter(|row| row[3].as_deref() == Some("pending"))
            .count(),
        10
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_failure_carries_the_waiting_outcomes_in_order() {
    let gate = Gate::default();
    let mut script = vec![submit()];
    script.extend((0..3).map(|_| ScriptStep::Steer(Admission::Accepted)));
    script.extend([ScriptStep::Wait(gate.clone()), completed()]);
    let engine = engine(Fixture::with_agents().await, ScriptedHarness::new(script)).await;
    let parent = engine.create("parent").await;
    seed_children(&engine.fixture, &parent, 5).await;
    engine.send(&parent, "start", "Work").await.unwrap();
    engine
        .calls_until("parent started", |calls| !submits(calls).is_empty())
        .await;
    for at in 0..5 {
        let report = AgentMessage {
            kind: AgentMessageKind::Outcome,
            coordination: None,
            to: parent.clone(),
            status: Some(if at == 4 {
                AgentMessageStatus::Failed
            } else {
                AgentMessageStatus::Settled
            }),
            ..child_report(at, "result")
        };
        record_report(&engine.fixture, &report, "pending").await;
        engine.module.api().reports_ready().await;
        if at < 2 {
            until_delivered(&engine, &parent, at + 1, |_| true).await;
        }
        barrier(&engine).await;
    }
    let heard = until_delivered(&engine, &parent, 5, |_| true).await;
    assert_eq!(
        delivered_ids(&heard),
        ["s-0000", "s-0001", "s-0002", "s-0003", "s-0004"]
    );
    let calls = engine.harness.calls();
    assert_eq!(taken(&calls).len(), 3);
    assert!(taken(&calls)[2].contains("s-0002") && taken(&calls)[2].contains("s-0004"));
    gate.release();
    engine.stop().await;
}
