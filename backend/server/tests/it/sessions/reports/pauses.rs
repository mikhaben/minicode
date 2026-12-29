use super::*;

mod tree;

#[tokio::test]
async fn a_stopped_lead_with_a_waiting_message_is_released_by_the_roots_turn() {
    let root_done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then(vec![submit(), completed()])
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
    delegate(&engine, &lead, &leaf, "build", "Build").await;
    engine
        .until(
            &lead,
            "the leaf's report waits to steer the lead",
            |value| {
                value.session.queued_messages.iter().any(|message| {
                    message
                        .agent_messages
                        .iter()
                        .any(|agent| agent.from == leaf)
                })
            },
        )
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    let stopped = engine
        .until(&lead, "the lead stopped", |value| !value.session.busy)
        .await;
    assert_eq!(stopped.session.queue_status, Some(QueueStatus::Paused));
    engine
        .send(&root, "root-again", "Continue the delegated work")
        .await
        .unwrap();
    let went = engine
        .until(&lead, "the lead takes the waiting report", |value| {
            value.session.queued_messages.is_empty()
        })
        .await;
    assert_ne!(went.session.queue_status, Some(QueueStatus::Paused));
    root_done.release();
    engine.stop().await;
}

async fn root_after_its_next_turn(params: serde_json::Value) -> HostSession {
    let harness = ScriptedHarness::new(Vec::new())
        .then([stopped_turn(), vec![submit(), completed()]].concat())
        .then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let root = engine.create("create-root").await;
    let child = attached(&engine, &root, 1, "create-child").await;
    delegate(&engine, &root, &child, "build", "Build").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "the child's stopped report waits", |rows| {
        rows.contains(&waiting_passive(&root, &child))
    })
    .await;
    delegate(&engine, &root, &child, "again", "Build again").await;
    engine
        .until(&root, "the child's next report paused the root", |value| {
            value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    let mut params = params;
    params["sessionId"] = json!(root);
    engine
        .command("sessions.send", "root-again", params)
        .await
        .unwrap();
    let went = engine
        .until(
            &root,
            "the held reports went after the user's turn",
            |value| !value.session.busy && value.session.queued_messages.is_empty(),
        )
        .await;
    engine.stop().await;
    went
}

#[tokio::test]
async fn the_users_next_turn_at_the_root_releases_its_own_pause() {
    for params in [
        json!({ "text": "Continue" }),
        json!({ "text": "Continue", "undoMs": 50 }),
    ] {
        let root = root_after_its_next_turn(params).await;
        assert_ne!(root.session.queue_status, Some(QueueStatus::Paused));
    }
}

#[tokio::test]
async fn the_roots_own_stop_pause_stays_the_users_when_a_report_arrives_first() {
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
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .then([stopped_turn(), vec![submit(), completed()]].concat());
    let engine = engine(Fixture::with_agents().await, harness).await;
    let root = engine.create("create-root").await;
    let child = attached(&engine, &root, 1, "create-child").await;
    engine.send(&root, "root-turn", "Delegate").await.unwrap();
    engine
        .until(&root, "root running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "root-follow-up",
            json!({ "sessionId": root, "text": "Then this", "followUp": "queue" }),
        )
        .await
        .unwrap();
    delegate(&engine, &root, &child, "build", "Build").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    engine
        .until(&child, "child stopped", |value| !value.session.busy)
        .await;
    delegate(&engine, &root, &child, "again", "Build again").await;
    engine
        .until(
            &root,
            "the child's next report reached the root first",
            |value| value.session.queued_messages.len() == 2,
        )
        .await;
    root_settle.release();
    engine
        .until(&root, "root stopped", |value| !value.session.busy)
        .await;
    engine.send(&root, "root-again", "Continue").await.unwrap();
    engine
        .calls_until("the user's next turn", |calls| {
            submits(calls).iter().any(|input| input.text == "Continue")
        })
        .await;
    engine
        .until(&root, "root idle after the user's turn", |value| {
            !value.session.busy
        })
        .await;
    barrier(&engine).await;
    let root_now = engine.fixture.find(&root).await.unwrap();
    assert_eq!(root_now.session.queue_status, Some(QueueStatus::Paused));
    assert!(
        root_now
            .session
            .queued_messages
            .iter()
            .any(|message| message.text == "Then this"),
        "the user's follow-up went without their Resume"
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_draft_at_a_held_lead_leaves_its_pause_to_the_root() {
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
    report_held_at_lead(&engine, &lead, &leaf, "again").await;
    engine
        .command(
            "sessions.draft",
            "lead-draft",
            json!({ "sessionId": lead, "text": "Later" }),
        )
        .await
        .unwrap();
    engine
        .send(&root, "root-again", "Continue the delegated work")
        .await
        .unwrap();
    engine
        .until(&lead, "the root's turn ends the lead's pause", |value| {
            value.session.queue_status == Some(QueueStatus::Active)
        })
        .await;
    root_done.release();
    engine.stop().await;
}

#[tokio::test]
async fn the_roots_turn_after_a_restart_releases_the_pause_left_below() {
    let harness = ScriptedHarness::new(Vec::new())
        .then([stopped_turn(), vec![submit(), completed()]].concat());
    let (engine, root, lead, leaf) = stopped_middle(harness).await;
    report_held_at_lead(&engine, &lead, &leaf, "again").await;
    let fixture = engine.stop().await;
    let root_done = Gate::default();
    let again = self::engine(
        fixture,
        ScriptedHarness::new(Vec::new())
            .then(vec![
                submit(),
                ScriptStep::Wait(root_done.clone()),
                completed(),
            ])
            .then(vec![submit(), completed()]),
    )
    .await;
    barrier(&again).await;
    assert_eq!(
        again
            .fixture
            .find(&lead)
            .await
            .unwrap()
            .session
            .queue_status,
        Some(QueueStatus::Paused),
        "the restart ended the pause"
    );
    again
        .send(&root, "root-again", "Continue the delegated work")
        .await
        .unwrap();
    again
        .until(&lead, "the lead takes the leaf's report", |value| {
            value.session.queued_messages.is_empty()
        })
        .await;
    root_done.release();
    again.stop().await;
}

#[tokio::test]
async fn stopping_all_under_a_grant_stops_the_agents_before_the_granted_session() {
    let fixture = Fixture::with_agents().await;
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    let harness = ScriptedHarness::new(Vec::new())
        .then(stopped_turn())
        .then(stopped_turn());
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
    let parent = engine.create("create-parent").await;
    let child = attached(&engine, &parent, 1, "create-child").await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;
    engine.send(&child, "child-turn", "Build").await.unwrap();
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    let token = engine
        .harness
        .calls()
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => request.grant.as_ref().map(|grant| grant.token.clone()),
            _ => None,
        })
        .expect("the parent's process got a grant");
    let grant = engine.module.core().grants().resolve(&token);
    assert_eq!(
        grant.as_ref().map(|grant| grant.session_id.as_str()),
        Some(parent.as_str())
    );
    let stop_all = |id: &str, grant| {
        engine.module.core().command(
            "sessions.cancel",
            json!({ "sessionId": parent, "agents": true }),
            CommandContext {
                grant,
                ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
            },
        )
    };

    let receipt = stop_all("granted-stop-all", grant.clone()).await.unwrap();
    assert_eq!(receipt.session_id, parent);
    for (id, what) in [
        (&parent, "the parent stopped"),
        (&child, "the child stopped"),
    ] {
        engine.until(id, what, |value| !value.session.busy).await;
    }
    assert!(
        engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { session: 1 }))
    );
    assert_eq!(
        refusal(stop_all("granted-stop-all-again", grant).await),
        (ErrorCode::Forbidden, Some("no_agent_turn".to_owned()))
    );
    engine.stop().await;
}
