use super::*;

async fn notice_waits_for_the_outcome(
    engine: &Engine,
    parent: &str,
    child: &str,
    turn_ends: &Gate,
    answer: &Gate,
) {
    turn_ends.release();
    engine
        .until(parent, "the parent idles with nothing queued", |value| {
            !value.session.busy
                && value.status == SessionStatus::Idle
                && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(waiting(engine, parent, "message").await, 1);
    answer.release();
    let woken = engine
        .until(parent, "the outcome woke the parent", |value| {
            !value.session.busy && kinds(value).contains(&AgentMessageKind::Outcome)
        })
        .await;
    assert_eq!(
        report_blocks(&woken),
        [[AgentMessageKind::Notice, AgentMessageKind::Outcome]],
        "the notice became a turn of its own, or was lost"
    );
    assert_eq!(turns_of(&engine.harness.calls(), 0), 2);
    let _ = child;
}

async fn users_message_while_the_parent_runs(engine: &Engine) -> (String, String) {
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "the parent's turn", |value| value.session.busy)
        .await;
    let child = child(engine, &parent, "create-child").await;
    (parent, child)
}

#[tokio::test]
async fn a_notice_the_parent_cant_take_natively_waits_for_the_outcome() {
    let (turn_ends, answer) = (Gate::default(), Gate::default());
    let no_input = || ScriptStep::Emit(HarnessSignal::InputCapability { supported: false });
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            no_input(),
            submit(),
            ScriptStep::Wait(turn_ends.clone()),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            no_input(),
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let engine = engine(harness).await;
    let (parent, child) = users_message_while_the_parent_runs(&engine).await;
    engine.send(&child, "look", "Look at it").await.unwrap();
    engine
        .until(&child, "the child's turn", |value| value.session.busy)
        .await;
    notice_waits_for_the_outcome(&engine, &parent, &child, &turn_ends, &answer).await;
    engine.stop().await;
}

#[tokio::test]
async fn a_notice_the_harness_refused_waits_for_the_outcome() {
    let (turn_ends, answer) = (Gate::default(), Gate::default());
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::rejected("the turn is busy")),
            ScriptStep::Wait(turn_ends.clone()),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let engine = engine(harness).await;
    let (parent, child) = users_message_while_the_parent_runs(&engine).await;
    engine.send(&child, "look", "Look at it").await.unwrap();
    engine
        .until(&parent, "the harness refused the notice", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if !user.agent_messages.is_empty() && user.dispatched_at.is_some())
            })
        })
        .await;
    notice_waits_for_the_outcome(&engine, &parent, &child, &turn_ends, &answer).await;
    engine.stop().await;
}

#[tokio::test]
async fn a_notice_its_turn_ended_before_taking_waits_for_the_outcome() {
    let (turn_ends, answer) = (Gate::default(), Gate::default());
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Wait(turn_ends.clone()),
            completed(),
            ScriptStep::Steer(Admission::Accepted),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let engine = engine(harness).await;
    let (parent, child) = users_message_while_the_parent_runs(&engine).await;
    engine
        .command(
            "sessions.steer",
            "user-steer-parent",
            json!({ "sessionId": parent, "text": "Also this" }),
        )
        .await
        .unwrap();
    engine.send(&child, "look", "Look at it").await.unwrap();
    engine
        .until(
            &parent,
            "the notice waits behind the user's steer",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    notice_waits_for_the_outcome(&engine, &parent, &child, &turn_ends, &answer).await;
    engine.stop().await;
}

#[tokio::test]
async fn a_failed_return_of_a_notice_reaches_the_parent_once() {
    if std::env::var_os(PROBE).is_none() {
        return crate::support::pause::run_alone_with(
            module_path!(),
            PROBE,
            "a_failed_return_of_a_notice_reaches_the_parent_once",
            &[("MINICODE_TEST_FAULT", "agents.return_passive")],
        );
    }
    let captured = crate::support::logs::Captured::install();
    let (turn_ends, answer) = (Gate::default(), Gate::default());
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Wait(turn_ends.clone()),
            completed(),
            ScriptStep::Steer(Admission::Accepted),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let engine = engine(harness).await;
    let (parent, child) = users_message_while_the_parent_runs(&engine).await;
    engine
        .command(
            "sessions.steer",
            "user-steer-parent",
            json!({ "sessionId": parent, "text": "Also this" }),
        )
        .await
        .unwrap();
    engine.send(&child, "look", "Look at it").await.unwrap();
    engine
        .until(
            &parent,
            "the notice waits behind the user's steer",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    turn_ends.release();
    captured
        .wait_for("agents.notice", |record| record["outcome"] == "error")
        .await;
    answer.release();
    let heard = engine
        .until(&parent, "the parent heard the outcome", |value| {
            !value.session.busy
                && value.session.queued_messages.is_empty()
                && kinds(value).contains(&AgentMessageKind::Outcome)
                && kinds(value).contains(&AgentMessageKind::Notice)
        })
        .await;
    assert_eq!(
        kinds(&heard)
            .iter()
            .filter(|kind| **kind == AgentMessageKind::Notice)
            .count(),
        1,
        "{:?}",
        report_blocks(&heard)
    );
    let calls = engine.harness.calls();
    let notice = "It started a turn of the user's there.";
    let sent: usize = calls
        .iter()
        .map(|call| match call {
            Call::Submit {
                session: 0, input, ..
            } => input.text.matches(notice).count(),
            Call::Steer { session: 0, input } => input.text.matches(notice).count(),
            _ => 0,
        })
        .sum();
    assert_eq!(
        sent, 1,
        "the parent's harness got the notice once: {calls:#?}"
    );
    let _ = child;
    assert!(
        engine
            .fixture
            .rows("SELECT delivery_id FROM agent_batches WHERE state IN ('pending', 'claimed')")
            .await
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_notice_for_a_switching_parent_waits_for_the_outcome() {
    let (turn_ends, answer) = (Gate::default(), Gate::default());
    let claude = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Wait(turn_ends.clone()),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let codex = {
        let harness = ScriptedHarness::new(vec![submit(), completed()]);
        let mut descriptor = minicode_harness::api::Harness::descriptor(&harness).clone();
        descriptor.id = minicode_protocol::HarnessId::new("codex");
        harness.with_descriptor(descriptor)
    };
    let engine = Engine::wired(
        Fixture::with_agents().await,
        claude,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            also: vec![codex.clone()],
            ..Wiring::default()
        },
    )
    .await;
    let (parent, child) = users_message_while_the_parent_runs(&engine).await;
    engine
        .command(
            "sessions.configure",
            "switch",
            json!({ "sessionId": parent, "harness": "codex", "model": "codex:test",
                "runtimeMode": "supervised" }),
        )
        .await
        .unwrap();
    engine.send(&child, "look", "Look at it").await.unwrap();
    engine
        .until(&child, "the child's turn", |value| value.session.busy)
        .await;
    turn_ends.release();
    engine
        .until(&parent, "the parent idles with nothing queued", |value| {
            !value.session.busy
                && value.status == SessionStatus::Idle
                && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(waiting(&engine, &parent, "message").await, 1);
    answer.release();
    let woken = engine
        .until(&parent, "the outcome woke the parent", |value| {
            !value.session.busy && kinds(value).contains(&AgentMessageKind::Outcome)
        })
        .await;
    assert_eq!(
        report_blocks(&woken),
        [[AgentMessageKind::Notice, AgentMessageKind::Outcome]],
        "the notice became a turn of its own, or was lost"
    );
    assert_eq!(turns_of(&codex.calls(), 0), 1);
    engine.stop().await;
}
