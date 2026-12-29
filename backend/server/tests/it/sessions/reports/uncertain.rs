use super::bounds::publish_findings;
use super::*;

#[tokio::test]
async fn a_context_claim_is_not_a_pointer_handoff_while_preparation_waits() {
    context_claim(&["started", "declined"]).await;
}

#[tokio::test]
async fn pause_late_lifecycle_refusal_withdraws_an_unoffered_pointer() {
    context_claim(&["refused"]).await;
}

async fn context_claim(states: &[&str]) {
    for &late_state in states {
        let late = Gate::default();
        let prep = super::team_revocation::HoldMixedPreparation::new("Independent");
        let harness = ScriptedHarness::new(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::SafeInputLifecycle {
                first: "completed".into(),
                gate: Some(late.clone()),
                then: Some(late_state.into()),
            },
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
            submit(),
            ScriptStep::SafeInput,
        ])
        .with_safe_input();
        let engine = Engine::wired(
            Fixture::with_agents().await,
            harness,
            Clock::system(),
            Wiring {
                agents: Some(Arc::new(Ledger::new())),
                preparer: Some(prep.clone()),
                ..Wiring::default()
            },
        )
        .await;
        let parent = engine.create("parent").await;
        let worker = attached(&engine, &parent, 1, "child").await;
        engine.send(&parent, "first", "Coordinate").await.unwrap();
        engine.until(&parent, "running", |s| s.session.busy).await;
        publish_findings(&engine, &parent, &[(&worker, "run", "finding")]).await;
        engine
            .until(&parent, "uncertain before stop", |s| {
                !s.session.uncertain_queue_ids.is_empty()
            })
            .await;
        engine
            .command("sessions.cancel", "stop", json!({"sessionId":parent}))
            .await
            .unwrap();
        engine
            .until(&parent, "moved before user input", |s| {
                !s.session.busy
                    && s.session
                        .blocks
                        .iter()
                        .any(|b| b.id().starts_with("uncertain-input:"))
            })
            .await;
        engine.send(&parent, "next", "Independent").await.unwrap();
        tokio::time::timeout(super::super::WAIT, prep.started.released())
            .await
            .unwrap();
        let pointer = "SELECT state FROM agent_batches WHERE delivery_id='uncertain:finding'";
        assert_eq!(
            engine.fixture.rows(pointer).await,
            [vec![Some("claimed".into())]]
        );
        late.release();
        engine
            .until(&parent, "the late receipt committed", |s| {
                let original = s.session.blocks.iter().find_map(|block| match &**block {
                    Block::User(user) if user.id.starts_with("uncertain-input:") => Some(user),
                    _ => None,
                });
                if late_state == "started" {
                    original.is_some_and(|user| user.accepted_at.is_some())
                } else {
                    original.is_none()
                }
            })
            .await;
        assert!(
            engine.fixture.rows(pointer).await.is_empty(),
            "stale context claim after {late_state}"
        );
        prep.finish.release();
        let calls = engine
            .calls_until("user input without a withdrawn pointer", |calls| {
                submits(calls).len() == 2
            })
            .await;
        assert!(
            !submits(&calls)[1]
                .text
                .contains("minicode-cli sessions read")
        );
        if late_state != "started" {
            engine
                .calls_until(
                    "the original finding gets a single fresh handoff",
                    |calls| super::backlog::taken(calls).len() == 2,
                )
                .await;
        }
        let calls = engine.harness.calls();
        let offers = super::backlog::taken(&calls);
        assert_eq!(offers.len(), if late_state == "started" { 1 } else { 2 });
        assert!(
            offers
                .iter()
                .all(|text| text.contains("deliveryId=\"finding\""))
        );
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_queued_pointer_is_rechecked_before_primary_dispatch_when_delivery_is_confirmed_late() {
    let late = Gate::default();
    let prep = super::team_revocation::HoldMixedPreparation::new("minicode-cli sessions read");
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: Some(late.clone()),
            then: Some("started".into()),
        },
        completed(),
        submit(),
        completed(),
    ])
    .with_safe_input();
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            preparer: Some(prep.clone()),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    let worker = attached(&engine, &parent, 1, "child").await;
    engine.send(&parent, "first", "Coordinate").await.unwrap();
    engine.until(&parent, "running", |s| s.session.busy).await;
    publish_findings(&engine, &parent, &[(&worker, "run", "finding")]).await;
    tokio::time::timeout(super::super::WAIT, prep.started.released())
        .await
        .unwrap();
    let pointer = "SELECT state FROM agent_batches WHERE delivery_id='uncertain:finding'";
    assert_eq!(
        engine.fixture.rows(pointer).await,
        [vec![Some("accepted".into())]]
    );
    late.release();
    engine
        .until(&parent, "late confirmation", |s| {
            s.session.blocks.iter().any(|b| {
                matches!(&**b,Block::User(u)
        if u.id.starts_with("uncertain-input:") && u.accepted_at.is_some())
            })
        })
        .await;
    prep.finish.release();
    engine
        .until(&parent, "the stale pointer was removed", |s| {
            !s.session.busy && s.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    assert!(engine.fixture.rows(pointer).await.is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn an_operator_unwatch_during_a_report_write_prevents_a_new_readable_block_and_wake() {
    let finish = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::Wait(finish.clone()),
            ScriptStep::SafeInputLifecycle {
                first: "completed".into(),
                gate: None,
                then: None,
            },
            completed(),
        ])
        .then(vec![submit()]);
    let e = engine(Fixture::with_agents().await, harness).await;
    let watcher = e
        .command(
            "sessions.create",
            "watcher",
            json!({
                "projectId":e.fixture.project.id,"harness":"claude","model":"claude:sonnet-5",
                "runtimeMode":"supervised","agentMode":"operator"
            }),
        )
        .await
        .unwrap()
        .session_id;
    let target = e.create("target").await;
    let set_watch = |watch: bool| {
        let (w, t) = (watcher.clone(), target.clone());
        e.fixture.store.write(move |tx| {
            let ledger = Ledger::new();
            if watch {
                ledger.watch(tx, &w, &t, false)?;
            } else {
                ledger.unwatch(tx, &w, &t)?;
            }
            Ok(())
        })
    };
    set_watch(true).await.unwrap();
    e.send(&watcher, "first", "Observe").await.unwrap();
    e.until(&watcher, "operator running", |s| s.session.busy)
        .await;
    e.send(&target, "subject-turn", "Withdraw this notice")
        .await
        .unwrap();
    e.calls_until("the user notice was offered", |calls| {
        calls
            .iter()
            .any(|c| matches!(c, Call::SafeInput { session: 0, .. }))
    })
    .await;
    assert_eq!(
        e.fixture
            .rows("SELECT state FROM agent_batches WHERE route='watch' AND kind='notice'")
            .await,
        [vec![Some("accepted".into())]]
    );
    set_watch(false).await.unwrap();
    finish.release();
    let idle = e
        .until(&watcher, "operator stopped waiting", |s| !s.session.busy)
        .await;
    assert!(idle.session.queued_messages.is_empty());
    assert!(
        !idle
            .session
            .blocks
            .iter()
            .any(|b| matches!(&**b,Block::User(u)
        if u.agent_messages.iter().any(|m|m.from==target)))
    );
    assert!(
        e.fixture
            .rows("SELECT 1 FROM agent_batches WHERE delivery_id LIKE 'uncertain:%'")
            .await
            .is_empty()
    );
    e.stop().await;
}

#[tokio::test]
async fn an_uncertain_waking_report_wakes_once_and_a_decline_after_handoff_cannot_repeat_it() {
    let late = Gate::default();
    let end = Gate::default();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: Some(late.clone()),
            then: Some("declined".into()),
        },
        completed(),
        submit(),
        ScriptStep::Wait(end.clone()),
        completed(),
    ])
    .with_safe_input();
    let e = engine(Fixture::with_agents().await, harness).await;
    let parent = e.create("parent").await;
    let child = attached(&e, &parent, 1, "child").await;
    e.send(&parent, "first", "Coordinate").await.unwrap();
    e.until(&parent, "running", |s| s.session.busy).await;
    publish_findings(&e, &parent, &[(&child, "attempt", "finding")]).await;
    let calls = e
        .calls_until("the pointer woke the idle parent", |calls| {
            submits(calls).len() == 2
        })
        .await;
    let input = &submits(&calls)[1].text;
    assert_eq!(
        input.matches("minicode-cli sessions read").count(),
        1,
        "{input}"
    );
    assert!(
        input.contains("--deliveryId 'finding'") && !input.contains("deliveryId=\"finding\""),
        "{input}"
    );
    e.until(&parent,"pointer accepted",|s|s.session.blocks.iter().any(|b|matches!(&**b,Block::User(u)
        if u.agent_messages.iter().any(|m|m.delivery_id.as_deref()==Some("uncertain:finding")) && u.turn.as_ref().is_some_and(|t| t.accepted_at.is_some())))).await;
    late.release();
    barrier(&e).await;
    end.release();
    e.until(&parent, "pointer settled", |s| !s.session.busy)
        .await;
    barrier(&e).await;
    let calls = e.harness.calls();
    assert_eq!(submits(&calls).len(), 2);
    assert_eq!(
        calls
            .iter()
            .filter(|c| matches!(c, Call::SafeInput { .. }))
            .count(),
        1
    );
    let rows = e
        .fixture
        .rows("SELECT state FROM agent_batches WHERE delivery_id='finding'")
        .await;
    assert_eq!(rows, [vec![Some("uncertain".into())]]);
    e.stop().await;
}

#[tokio::test]
async fn an_uncertain_read_pointer_leaves_dispatch_without_a_second_pointer() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: None,
            then: None,
        },
        completed(),
    ])
    .with_safe_input();
    let e = engine(Fixture::with_agents().await, harness).await;
    let parent = e.create("parent").await;
    e.send(&parent, "first", "Coordinate").await.unwrap();
    e.until(&parent, "running", |s| s.session.busy).await;
    let watcher = parent.clone();
    e.fixture.store.write(move|tx|{
        let message=json!({"version":1,"kind":"notice","from":watcher,"to":watcher,"deliveryId":"uncertain:work","policy":"wake","body":"Read report work"});
        tx.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route)
            VALUES ('uncertain:work',?1,?1,'notice',?2,'pending','wake','native')",rusqlite::params![watcher,json!([message]).to_string()])?;
        Ok(())
    }).await.unwrap();
    e.module.api().reports_ready().await;
    let settled = e
        .until(&parent, "the uncertain pointer settled", |s| {
            !s.session.busy
        })
        .await;
    barrier(&e).await;
    assert!(settled.session.queued_messages.is_empty());
    assert!(settled.session.uncertain_queue_ids.is_empty());
    assert_eq!(settled.session.queue_status, None);
    assert_eq!(submits(&e.harness.calls()).len(), 1);
    let rows = e
        .fixture
        .rows("SELECT delivery_id,state FROM agent_batches WHERE delivery_id LIKE 'uncertain:%'")
        .await;
    assert_eq!(
        rows,
        [vec![
            Some("uncertain:work".into()),
            Some("uncertain".into())
        ]]
    );
    e.stop().await;
}

#[tokio::test]
async fn an_unconfirmed_group_leaves_one_block_and_only_pointers_on_the_next_input() {
    for (stopped, late) in [(false, false), (true, false), (false, true)] {
        let receipt = Gate::default();
        let settle = Gate::default();
        let mut steps = vec![
            submit(),
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            ScriptStep::Wait(settle.clone()),
            ScriptStep::SafeInputLifecycle {
                first: "completed".into(),
                gate: Some(receipt.clone()),
                then: late.then(|| "started".into()),
            },
        ];
        if stopped {
            steps.push(ScriptStep::Interrupt);
            steps.push(ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }));
        } else {
            steps.push(completed());
        }
        steps.extend([submit(), completed(), submit(), completed()]);
        let e = engine(
            Fixture::with_agents().await,
            ScriptedHarness::new(steps).with_safe_input(),
        )
        .await;
        let parent = e.create("parent").await;
        let one = attached(&e, &parent, 1, "first").await;
        let two = attached(&e, &parent, 1, "second").await;
        e.send(&parent, "initial", "Coordinate").await.unwrap();
        e.until(&parent, "running", |s| s.session.busy).await;
        publish_findings(&e, &parent, &[(&one, "run-a", "a1"), (&two, "run-b", "b1")]).await;
        e.calls_until("write", |calls| {
            calls.iter().any(|c| matches!(c, Call::SafeInput { .. }))
        })
        .await;
        if stopped {
            e.command("sessions.cancel", "stop", json!({"sessionId":parent}))
                .await
                .unwrap();
        } else {
            e.command(
                "sessions.queue",
                "next",
                json!({"sessionId":parent,"text":"Next","followUp":"queue"}),
            )
            .await
            .unwrap();
        }
        settle.release();
        if stopped {
            e.until(&parent, "stopped", |s| !s.session.busy).await;
            e.send(&parent, "next", "Next").await.unwrap();
        }
        let calls = e
            .calls_until("next user input", |calls| submits(calls).len() == 2)
            .await;
        let text = &submits(&calls)[1].text;
        assert!(text.contains("Next"), "{text}");
        assert_eq!(
            text.matches("minicode-cli sessions read").count(),
            2,
            "{text}"
        );
        for id in ["a1", "b1"] {
            assert!(text.contains(&format!("--deliveryId '{id}'")), "{text}");
            assert!(!text.contains(&format!("deliveryId=\"{id}\"")), "{text}");
        }
        let saved = e
            .until(&parent, "settled", |s| {
                !s.session.busy && s.session.queued_messages.is_empty()
            })
            .await;
        let rows = saved
            .session
            .blocks
            .iter()
            .filter_map(|b| match &**b {
                Block::User(u)
                    if u.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some("a1")) =>
                {
                    Some(u)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].turn.is_none()
                && rows[0].accepted_at.is_none()
                && rows[0].dispatched_at.is_some()
        );
        assert_eq!(rows[0].agent_messages.len(), 2);
        if late {
            receipt.release();
            e.until(&parent, "late receipt on original block", |s| {
                s.session.blocks.iter().any(
                    |b| matches!(&**b,Block::User(u) if u.id==rows[0].id&&u.accepted_at.is_some()),
                )
            })
            .await;
        }
        let fixture = e.stop().await;
        let e = engine(fixture, ScriptedHarness::new(vec![submit(), completed()])).await;
        let state=e.fixture.rows("SELECT state FROM agent_batches WHERE delivery_id IN ('a1','b1') ORDER BY delivery_id").await;
        let expected = if late { "accepted" } else { "uncertain" };
        assert_eq!(state, vec![vec![Some(expected.to_owned())]; 2]);
        e.until(&parent, "reopened after moving the reports", |s| {
            !s.session.busy && s.session.queued_messages.is_empty()
        })
        .await;
        publish_findings(&e, &parent, &[(&one, "run-a", "later")]).await;
        let calls = e
            .calls_until("later report", |calls| !submits(calls).is_empty())
            .await;
        let text = &submits(&calls)[0].text;
        assert!(
            text.contains("later") && !text.contains("minicode-cli sessions read"),
            "{text}"
        );
        e.stop().await;
    }
}

#[tokio::test]
async fn boot_moves_only_authorized_report_members_and_unblocks_queued_work() {
    use minicode_protocol::sessions::QueuedMessage;
    let e = engine(Fixture::with_agents().await, ScriptedHarness::new(vec![])).await;
    let parent = e.create("parent").await;
    let recipient = attached(&e, &parent, 1, "first").await;
    let peer = attached(&e, &parent, 1, "second").await;
    let live = attached(&e, &recipient, 2, "live").await;
    let fixture = e.stop().await;
    let make = |from: &str, id: &str| AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        from: from.to_owned(),
        to: recipient.clone(),
        attempt_id: Some("turn".into()),
        delivery_id: Some(id.to_owned()),
        body: format!("body-{id}"),
        ..Default::default()
    };
    let messages = vec![make(&peer, "revoked"), make(&live, "visible")];
    let row = QueuedMessage {
        id: "native".into(),
        text: minicode_sessions::agents::reports::delivery_text(&messages),
        agent_messages: messages.clone(),
        ..Default::default()
    };
    let queued = QueuedMessage {
        id: "owner".into(),
        text: "Next".into(),
        ..Default::default()
    };
    let watcher = recipient.clone();
    fixture.store.write(move|tx|{
        for id in [&watcher,&peer]{
            tx.execute("INSERT INTO session_attributes(session_id,namespace,key,kind,value) VALUES (?1,'module:agents','team','string','core')",[id])?;
        }
        tx.execute("UPDATE sessions SET archived=1 WHERE id=?1",[peer])?;
        for (msg,route) in messages.into_iter().zip(["team","linked"]) {
            tx.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route)
                VALUES (?1,?2,?3,'coordination',?4,'accepted','wake',?5)",rusqlite::params![msg.delivery_id,watcher,msg.from,json!([msg]).to_string(),route])?;
        }
        tx.execute("UPDATE sessions SET body=json_set(body,'$.session.queueStatus','active','$.session.queuedMessages',json(?2),'$.queuedDeliveries',json(?3)) WHERE id=?1",rusqlite::params![watcher,json!([row,queued]).to_string(),json!([{"id":"client","blockId":"input","queueId":"native","process":1,"runId":"run","explicit":true,"phase":"queued"}]).to_string()])?;
        Ok(())
    }).await.unwrap();
    let e = engine(fixture, ScriptedHarness::new(vec![submit(), completed()])).await;
    let calls = e
        .calls_until("queued user input after restart", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    let text = &submits(&calls)[0].text;
    assert!(
        text.contains("Next")
            && text.contains("--deliveryId 'visible'")
            && !text.contains("revoked")
            && !text.contains("body-visible"),
        "{text}"
    );
    let saved = e
        .until(&recipient, "queued input settled", |s| {
            !s.session.busy && s.session.queued_messages.is_empty()
        })
        .await;
    let history = serde_json::to_string(&saved.session.blocks).unwrap();
    assert!(
        history.contains("body-visible") && !history.contains("revoked"),
        "{history}"
    );
    e.stop().await;
}
