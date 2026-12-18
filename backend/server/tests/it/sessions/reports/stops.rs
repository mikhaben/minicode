use super::*;

#[tokio::test]
async fn restarting_a_stopped_parent_delivers_ledger_findings_before_the_outcome() {
    stopped_parent_delivers_in_order(FindingStage::Pending).await;
}

#[tokio::test]
async fn accepting_a_context_finding_releases_its_waiting_outcome_in_the_same_turn() {
    stopped_parent_delivers_in_order(FindingStage::ClaimedContext).await;
}

#[tokio::test]
async fn a_finding_waiting_for_direct_handoff_holds_its_outcome() {
    stopped_parent_delivers_in_order(FindingStage::DirectInFlight).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindingStage {
    Pending,
    ClaimedContext,
    DirectInFlight,
}

async fn stopped_parent_delivers_in_order(stage: FindingStage) {
    let mut script = stopped_turn();
    script.extend([submit(), ScriptStep::Steer(Admission::Accepted)]);
    if stage == FindingStage::DirectInFlight {
        script.push(ScriptStep::Steer(Admission::Accepted));
    }
    script.push(completed());
    let parent_harness = codex(script);
    let engine = engine_with(
        Fixture::with_agents().await,
        ScriptedHarness::new(stopped_turn()),
        vec![parent_harness.clone()],
    )
    .await;
    let parent = engine.create("parent").await;
    let worker = child(&engine, &parent).await;
    engine.command("sessions.configure","codex",json!({
        "sessionId":parent,"harness":"codex","model":"codex:gpt-5","runtimeMode":"supervised"
    })).await.unwrap();
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    delegate(&engine, &parent, &worker, "job", "Review").await;
    let active = engine
        .until(&worker, "worker is running", |s| s.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-parent",
            json!({"sessionId":parent}),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "only the parent stopped", |s| !s.session.busy)
        .await;
    assert!(engine.fixture.find(&worker).await.unwrap().session.busy);
    super::bounds::publish_findings(
        &engine,
        &parent,
        &[(&worker, active.run_id.as_deref().unwrap(), "ledger-finding")],
    )
    .await;
    let waiting = engine
        .until(&parent, "finding remains in the ledger", |s| {
            s.session
                .pending_agent_messages
                .iter()
                .any(|message| message.delivery_id.as_deref() == Some("ledger-finding"))
        })
        .await;
    assert!(waiting.session.queued_messages.is_empty());
    let gate = if stage != FindingStage::Pending {
        if stage == FindingStage::ClaimedContext {
            engine.fixture.sql("UPDATE agent_batches SET policy='passive',
                messages=json_set(messages,'$[0].policy','passive') WHERE delivery_id='ledger-finding'").await;
        }
        let accept = parent_harness.gate_submits();
        engine
            .send(&parent, "resume-parent", "Resume coordination")
            .await
            .unwrap();
        if stage == FindingStage::ClaimedContext {
            assert_eq!(
                engine
                    .fixture
                    .rows("SELECT state FROM agent_batches WHERE delivery_id='ledger-finding'")
                    .await,
                [[Some("claimed".to_owned())]]
            );
        } else {
            engine
                .until(
                    &parent,
                    "finding transfers to the direct steer awaiting submit acceptance",
                    |s| {
                        messages(s)
                            .iter()
                            .any(|message| message.delivery_id.as_deref() == Some("ledger-finding"))
                    },
                )
                .await;
            assert!(
                parent_harness
                    .calls()
                    .iter()
                    .all(|call| !matches!(call, Call::Steer { .. }))
            );
        }
        Some(accept)
    } else {
        None
    };
    engine
        .command(
            "sessions.cancel",
            "stop-worker",
            json!({"sessionId":worker}),
        )
        .await
        .unwrap();
    until_outcomes(
        &engine,
        "the later passive outcome stays in the ledger",
        |rows| rows.contains(&waiting_passive(&parent, &worker)),
    )
    .await;
    if let Some(accept) = gate {
        barrier(&engine).await;
        accept.release();
    } else {
        engine
            .send(&parent, "resume-parent", "Resume coordination")
            .await
            .unwrap();
    }
    let done = engine
        .until(&parent, "both reports reach the restarted parent", |s| {
            !s.session.busy && messages(s).len() == 2
        })
        .await;
    let calls = parent_harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 2);
    if stage == FindingStage::ClaimedContext {
        assert!(inputs[1].text.contains("deliveryId=\"ledger-finding\""));
        assert!(!inputs[1].text.contains("kind=\"outcome\""));
    } else {
        assert_eq!(inputs[1].text, "Resume coordination");
    }
    let steers: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Steer { input, .. } => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    if stage == FindingStage::DirectInFlight {
        assert_eq!(steers.len(), 2);
    } else {
        assert_eq!(steers.len(), 1);
    }
    let text = steers.join("\n\n");
    let (progress, outcome) = text.split_once("kind=\"outcome\"").unwrap();
    assert_eq!(
        progress.contains("deliveryId=\"ledger-finding\""),
        stage != FindingStage::ClaimedContext
    );
    let reports = messages(&done);
    assert_eq!(reports[0].delivery_id.as_deref(), Some("ledger-finding"));
    assert_eq!(reports[1].kind, AgentMessageKind::Outcome);
    assert!(outcome.contains(reports[1].delivery_id.as_deref().unwrap()));
    assert_eq!(reports[0].attempt_id, reports[1].attempt_id);
    engine.stop().await;
}

#[tokio::test]
async fn stopping_all_stops_the_agents_below_and_holds_their_reports() {
    let lead_turn = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
                tasks: vec!["Reviewer".to_owned()],
                agents: 1,
            })),
            completed(),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
                tasks: Vec::new(),
                agents: 0,
            })),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then(vec![submit(), ScriptStep::Wait(lead_turn.clone())]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = attached(&engine, &parent, 1, "create-child").await;
    let lead = attached(&engine, &parent, 1, "create-lead").await;
    let grandchild = attached(&engine, &lead, 2, "create-grandchild").await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent idle over its background agent", |value| {
            !value.session.busy && value.session.background_tasks == ["Reviewer"]
        })
        .await;
    engine.send(&child, "child-turn", "Build").await.unwrap();
    engine
        .send(&grandchild, "grandchild-turn", "Test")
        .await
        .unwrap();
    engine
        .until(&grandchild, "grandchild running", |value| {
            value.session.busy
        })
        .await;

    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": parent, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "the stopped reports wait", |rows| {
        rows.contains(&waiting_passive(&parent, &child))
            && rows.contains(&waiting_passive(&lead, &grandchild))
    })
    .await;
    engine
        .until(&parent, "the parent's background work stopped", |value| {
            value.session.background_tasks.is_empty()
        })
        .await;
    for id in [&parent, &lead] {
        let value = engine.fixture.find(id).await.unwrap();
        assert!(value.session.queued_messages.is_empty(), "{id}");
        assert!(!value.session.busy, "{id}");
    }
    let calls = engine.harness.calls();
    for session in 0..3 {
        assert!(
            calls
                .iter()
                .any(|call| matches!(call, Call::Interrupt { session: s } if *s == session)),
            "process {session} wasn't stopped"
        );
    }
    assert_eq!(submits(&calls).len(), 3, "a report woke a session");
    assert_eq!(
        refusal(
            engine
                .command(
                    "sessions.cancel",
                    "stop-all-again",
                    json!({ "sessionId": parent, "agents": true }),
                )
                .await
        ),
        (ErrorCode::Conflict, Some("stale_run".to_owned()))
    );
    assert_eq!(
        refusal(
            engine
                .command(
                    "sessions.cancel",
                    "stop-all-unknown",
                    json!({ "sessionId": "nobody", "agents": true }),
                )
                .await
        )
        .0,
        ErrorCode::NotFound
    );

    engine.send(&parent, "parent-again", "Go on").await.unwrap();
    engine
        .until(
            &parent,
            "the stopped child's report rode the root's turn",
            |value| messages(value).len() == 1 && !value.session.busy,
        )
        .await;
    engine
        .send(&grandchild, "grandchild-again", "Test again")
        .await
        .unwrap();
    engine
        .until(
            &lead,
            "the lead took both of the grandchild's reports",
            |value| value.session.busy && messages(value).len() == 2,
        )
        .await;
    engine
        .send(&child, "child-again", "Build again")
        .await
        .unwrap();
    let woke = engine
        .until(&parent, "the child's next report went", |value| {
            messages(value).len() == 2 && !value.session.busy
        })
        .await;
    assert!(woke.session.queued_messages.is_empty());
    assert_ne!(woke.session.queue_status, Some(QueueStatus::Paused));
    lead_turn.release();
    engine.stop().await;
}

#[tokio::test]
async fn a_stopped_report_never_steers_into_its_cancelled_parent() {
    let root_settle = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            submit(),
            ScriptStep::Interrupt,
            ScriptStep::Wait(root_settle.clone()),
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
            submit(),
            completed(),
        ])
        .then(stopped_turn());
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = attached(&engine, &parent, 1, "create-child").await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;
    delegate(&engine, &parent, &child, "build", "Build").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": parent, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "the stopped report waits", |rows| {
        rows.contains(&waiting_passive(&parent, &child))
    })
    .await;
    assert!(engine.fixture.find(&parent).await.unwrap().session.busy);
    root_settle.release();
    engine
        .until(&parent, "parent stopped", |value| !value.session.busy)
        .await;
    barrier(&engine).await;
    let calls = engine.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Steer { session: 0, .. })),
        "the stopped report steered into the cancelled turn"
    );
    assert_eq!(
        submits(&calls).len(),
        2,
        "the stopped report restarted the tree"
    );
    assert!(
        engine
            .fixture
            .find(&parent)
            .await
            .unwrap()
            .session
            .queued_messages
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn the_users_turn_at_the_stop_root_releases_the_pauses_its_stop_left_below() {
    let root_done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then(vec![
            submit(),
            ScriptStep::Wait(root_done.clone()),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let (engine, root, lead, leaf) = stopped_middle(harness).await;
    let waiting = report_held_at_lead(&engine, &lead, &leaf, "again").await;
    assert_eq!(waiting.session.queue_pause, Some(QueuePause::Stopped));
    let reports: Vec<_> = waiting.session.queued_messages[0]
        .agent_messages
        .iter()
        .map(|message| (message.request_id.as_deref(), message.status))
        .collect();
    assert_eq!(
        reports,
        [
            (Some("build"), Some(AgentMessageStatus::Stopped)),
            (Some("again"), Some(AgentMessageStatus::Settled))
        ],
        "the stopped report rides with the one that wakes"
    );
    engine
        .send(&root, "root-again", "Continue the delegated work")
        .await
        .unwrap();
    let went = engine
        .until(&lead, "the lead takes the leaf's reports", |value| {
            value.session.queued_messages.is_empty() && messages(value).len() == 2
        })
        .await;
    assert_ne!(went.session.queue_status, Some(QueueStatus::Paused));
    root_done.release();
    engine.stop().await;
}

#[tokio::test]
async fn a_users_turn_below_the_root_leaves_the_roots_hold() {
    let harness = ScriptedHarness::new(Vec::new())
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then(vec![submit(), completed(), submit(), completed()])
        .then(vec![submit(), completed(), submit(), completed()]);
    let (engine, root, lead, leaf) = stopped_middle(harness).await;
    engine.send(&lead, "lead-turn", "Look").await.unwrap();
    engine
        .until(&lead, "the user's turn in the lead ended", |value| {
            !value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| block.id() == "lead-turn")
        })
        .await;
    assert!(messages(&engine.fixture.find(&lead).await.unwrap()).is_empty());
    report_held_at_lead(&engine, &lead, &leaf, "again").await;
    engine.send(&root, "root-again", "Continue").await.unwrap();
    engine
        .until(&lead, "the root's turn releases the lead", |value| {
            !value.session.busy
                && value.session.queued_messages.is_empty()
                && messages(value).len() == 2
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn a_pause_the_user_made_below_outlives_the_stop_roots_next_turn() {
    let root_done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(stopped_turn())
        .then(stopped_turn())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(root_done.clone()),
            completed(),
        ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let root = engine.create("create-root").await;
    let lead = attached(&engine, &root, 1, "create-lead").await;
    let leaf = attached(&engine, &lead, 2, "create-leaf").await;
    engine.send(&lead, "lead-turn", "Plan").await.unwrap();
    engine
        .until(&lead, "lead running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "lead-follow-up",
            json!({ "sessionId": lead, "text": "Then this", "followUp": "queue" }),
        )
        .await
        .unwrap();
    engine
        .command("sessions.cancel", "lead-stop", json!({ "sessionId": lead }))
        .await
        .unwrap();
    engine
        .until(&lead, "the user's stop paused the lead", |value| {
            !value.session.busy && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    delegate(&engine, &lead, &leaf, "build", "Build").await;
    engine
        .until(&leaf, "leaf running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "the leaf's stopped report waits", |rows| {
        rows.contains(&waiting_passive(&lead, &leaf))
    })
    .await;
    engine.send(&root, "root-again", "Continue").await.unwrap();
    engine
        .until(
            &root,
            "the lead's stopped report rode the root's turn",
            |value| value.session.busy && messages(value).len() == 1,
        )
        .await;
    let lead_now = engine.fixture.find(&lead).await.unwrap();
    assert_eq!(lead_now.session.queue_status, Some(QueueStatus::Paused));
    let queued: Vec<&str> = lead_now
        .session
        .queued_messages
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert_eq!(queued, ["Then this"]);
    root_done.release();
    engine.stop().await;
}

#[tokio::test]
async fn an_operator_hears_no_report_about_another_apps_session() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let subject = engine.create("create-subject").await;
    let operator = engine
        .core()
        .command(
            "sessions.create",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "operator" }),
            CommandContext::system(
                CommandId("create-operator".to_owned()),
                AppId::new("minibot"),
            ),
        )
        .await
        .unwrap()
        .session_id;
    engine
        .fixture
        .sql(&format!(
            "INSERT INTO agent_watches (watcher_id, session_id, creation, revision) \
             VALUES ('{operator}', '{subject}', 0, 1)"
        ))
        .await;
    let before = engine.fixture.find(&operator).await.unwrap();
    engine.send(&subject, "subject-turn", "Work").await.unwrap();
    until_outcomes(&engine, "the subject's outcome is recorded", |rows| {
        rows.iter()
            .any(|row| row[0].as_deref() == Some(operator.as_str()))
    })
    .await;
    barrier(&engine).await;
    let after = engine.fixture.find(&operator).await.unwrap();
    assert!(messages(&after).is_empty(), "{after:?}");
    assert!(after.session.queued_messages.is_empty());
    assert_eq!(after.revision, before.revision);
}
