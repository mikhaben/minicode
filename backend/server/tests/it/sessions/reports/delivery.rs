use super::*;

async fn subtree_settled(engine: &Engine, parent: &str) -> bool {
    let parent = parent.to_owned();
    engine
        .fixture
        .store
        .read(move |conn| Ok(Ledger::new().subtree_settled(conn, &parent)?))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_report_waits_behind_the_parents_approval_and_queued_user_input() {
    let captured = crate::support::logs::Captured::install();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
                text: "Checked successfully".to_owned(),
            })),
            completed(),
        ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
    engine
        .send(&parent, "parent-turn", "Working")
        .await
        .unwrap();
    engine
        .until(&parent, "approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    engine
        .command(
            "sessions.queue",
            "owner-before",
            json!({
                "sessionId": parent, "text": "Owner first", "followUp": "queue"
            }),
        )
        .await
        .unwrap();
    engine
        .module
        .core()
        .command(
            "sessions.send",
            json!({ "sessionId": child, "text": "Check" }),
            CommandContext {
                messages: vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Task,
                    from: parent.clone(),
                    to: child.clone(),
                    generation: Some(7),
                    request_id: Some("check-task".to_owned()),
                    delivery_id: None,
                    status: None,
                    truncated: false,
                    body: "Check".to_owned(),
                    ..AgentMessage::default()
                }],
                ..CommandContext::system(CommandId("child-turn".to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    let waiting = engine
        .until(
            &parent,
            "report queued while approval is pending",
            |value| value.session.queued_messages.len() == 2,
        )
        .await;
    assert!(crate::support::pending_approval(&waiting).is_some());
    assert!(messages(&waiting).is_empty());
    assert_eq!(waiting.session.queued_messages[0].id, "owner-before");
    let [message] = waiting.session.queued_messages[1].agent_messages.as_slice() else {
        panic!("{waiting:?}")
    };
    let message = message.clone();
    assert_eq!(message.kind, AgentMessageKind::Outcome);
    assert_eq!((&*message.from, &*message.to), (&*child, &*parent));
    assert!(message.delivery_id.is_some());
    assert_eq!(message.generation, Some(7));
    assert_eq!(message.request_id.as_deref(), Some("check-task"));
    assert!(message.body.contains("Checked successfully"));
    let delivered = captured.wait_for("agents.report_delivered", |_| true).await;
    assert_eq!(
        (
            &delivered["kind"],
            &delivered["delivery"],
            &delivered["session_id"],
            &delivered["target"]
        ),
        (
            &json!("outcome"),
            &json!("queued"),
            &json!(parent),
            &json!(child)
        )
    );
    assert_eq!(captured.of("agents.report_delivered").len(), 1);
    assert!(!captured.text().contains("Checked successfully"));
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Respond { .. } | Call::Steer { .. }))
    );
    engine.command("sessions.approve", "approve", json!({
        "sessionId": parent, "runId": waiting.run_id, "requestId": "hold", "decision": "allow"
    })).await.unwrap();
    engine
        .until(
            &parent,
            "owner work and report delivered in order",
            |value| {
                value.session.queued_messages.is_empty()
                    && !value.session.busy
                    && messages(value).len() == 1
            },
        )
        .await;
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 4);
    assert_eq!(inputs[2].text, "Owner first");
    assert!(inputs[3].text.contains("Checked successfully"));
    assert_eq!(
        messages(&engine.fixture.find(&parent).await.unwrap()),
        vec![&message]
    );
    assert!(subtree_settled(&engine, &parent).await);
    engine.stop().await;
}

fn child_build(done: &Gate) -> Vec<ScriptStep> {
    vec![
        submit(),
        ScriptStep::Wait(done.clone()),
        delta("Build passed"),
        completed(),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_parked_parent_resumes_for_the_report_of_a_child_that_outlived_it() {
    const MINUTE: Duration = Duration::from_secs(60);
    parking_clock(async {
        for child_model in ["claude:sonnet-5", "codex:gpt-5"] {
            let child_done = Gate::default();
            let same = child_model.starts_with("claude");
            let parent = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
            let (parent_harness, child_harness) = if same {
                let parent = parent.then(child_build(&child_done));
                (parent.then(vec![submit(), completed()]), codex(Vec::new()))
            } else {
                let parent = parent.then(vec![submit(), completed()]);
                (parent, codex(Vec::new()).then(child_build(&child_done)))
            };
            let engine = engine_with(
                Fixture::with_agents().await,
                parent_harness,
                vec![child_harness.clone()],
            )
            .await;
            let parent = engine.create("create-parent").await;
            let child = child_on(&engine, &parent, child_model).await;
            engine
                .send(&parent, "parent-turn", "Delegate")
                .await
                .unwrap();
            engine
                .until(&parent, "parent settled", |value| !value.session.busy)
                .await;
            engine.send(&child, "child-turn", "Build").await.unwrap();
            engine
                .until(&child, "child running", |value| value.session.busy)
                .await;
            engine.core().rotation_pending().await.unwrap();
            let start = tokio::time::Instant::now();
            parking_tick(&engine, start, 30 * MINUTE).await;
            let mut changes = engine.module.api().rotation_changes();
            loop {
                changes.borrow_and_update();
                if closed(&engine.harness.calls(), 0) {
                    break;
                }
                changes.changed().await.unwrap();
            }
            parking_tick(&engine, start, 6 * 60 * MINUTE).await;
            let child_calls = if same {
                engine.harness.calls()
            } else {
                child_harness.calls()
            };
            let child_index = usize::from(same);
            assert!(
                !closed(&child_calls, child_index),
                "{child_model}: the parent's park or the idle window ended the child's turn"
            );
            child_done.release();
            let resumed = engine
                .until(&parent, "report turn settled", |value| {
                    messages(value).len() == 1 && !value.session.busy
                })
                .await;
            assert!(messages(&resumed)[0].body.contains("Build passed"));
            let calls = engine.harness.calls();
            let reopened: Vec<_> = super::super::opens(&calls)
                .into_iter()
                .filter(|open| open.session_id.0 == parent)
                .collect();
            assert_eq!(reopened.len(), 2, "{child_model}");
            assert_eq!(
                reopened[1].resume.as_ref().map(|resume| resume.0.as_str()),
                Some("scripted-0")
            );
            engine.stop().await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_child_report_reaches_the_parents_new_harness_after_a_switch() {
    let child_done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(child_build(&child_done));
    let codex = codex(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine_with(Fixture::with_agents().await, harness, vec![codex.clone()]).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent settled", |value| !value.session.busy)
        .await;
    engine.send(&child, "child-turn", "Build").await.unwrap();
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.configure",
            "switch",
            json!({ "sessionId": parent, "harness": "codex", "model": "codex:gpt-5",
                "runtimeMode": "supervised" }),
        )
        .await
        .unwrap();
    child_done.release();
    let resumed = engine
        .until(&parent, "report turn settled on codex", |value| {
            messages(value).len() == 1 && !value.session.busy
        })
        .await;
    assert!(messages(&resumed)[0].body.contains("Build passed"));
    let codex_calls = codex.calls();
    let opened = super::super::opens(&codex_calls);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].session_id.0, parent);
    assert!(submits(&codex_calls)[0].text.contains("Build passed"));
    let calls = engine.harness.calls();
    assert_eq!(
        super::super::opens(&calls).len(),
        2,
        "the report reopened the old harness"
    );
    assert!(!closed(&calls, 1), "the switch ended the child's process");
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { session: 1 })),
        "the switch interrupted the child"
    );
    engine.stop().await;
}

#[tokio::test]
async fn stopping_the_parent_leaves_its_child_running_and_keeps_the_report() {
    let child_done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ])
        .then(child_build(&child_done));
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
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
    let running = engine.fixture.find(&parent).await.unwrap();
    engine
        .command(
            "sessions.cancel",
            "stop",
            json!({ "sessionId": parent, "runId": running.run_id }),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "parent stopped", |value| !value.session.busy)
        .await;
    assert!(engine.fixture.find(&child).await.unwrap().session.busy);
    child_done.release();
    let waiting = engine
        .until(&parent, "report queued", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    assert!(
        waiting.session.queued_messages[0].agent_messages[0]
            .body
            .contains("Build passed")
    );
    let calls = engine.harness.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| matches!(call, Call::Interrupt { .. }))
            .count(),
        1
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { session: 1 }))
    );
    assert!(!closed(&calls, 1));
    engine.stop().await;
}
