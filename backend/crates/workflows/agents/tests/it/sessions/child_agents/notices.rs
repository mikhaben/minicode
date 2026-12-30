use super::*;

async fn idle_parent_with_notices(engine: &Engine) -> (String, String) {
    let parent = engine.create("create-parent").await;
    let a = child(engine, &parent, "create-a").await;
    let b = child(engine, &parent, "create-b").await;
    configure(engine, &a, "configure-a", "claude:opus-5", json!({})).await;
    task(engine, &parent, &a, "build", "Build it").await;
    engine
        .until(&a, "a's task turn", |value| value.session.busy)
        .await;
    engine
        .command(SessionsCancel::NAME, "stop-a", json!({ "sessionId": a }))
        .await
        .unwrap();
    engine
        .until(&a, "a stopped", |value| !value.session.busy)
        .await;
    engine
        .core()
        .delete_session(&SessionId(b.clone()))
        .await
        .unwrap();
    (parent, a)
}

async fn rode_once(engine: &Engine, parent: &str, process: usize, waiting: &[(String, String)]) {
    let calls = engine.harness.calls();
    let inputs: Vec<&str> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { session, input } if *session == process => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    let first = inputs.first().expect("the parent's turn");
    for (delivery, _) in waiting {
        let attribute = format!("deliveryId=\"{delivery}\"");
        let total: usize = inputs
            .iter()
            .map(|text| text.matches(&attribute).count())
            .sum();
        assert_eq!(total, 1, "{delivery} in {inputs:#?}");
        assert!(
            first.contains(&attribute),
            "{delivery} missed the first turn"
        );
    }
    assert!(first.ends_with("Go on"), "{first}");
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Steer { session, .. } if *session == process)),
        "the notices went as a steer too"
    );
    let states = report_states(engine, parent).await;
    assert!(
        states.iter().all(|(_, state)| state == "accepted"),
        "{states:?}"
    );
}

#[tokio::test]
async fn an_idle_parents_waiting_notices_ride_its_next_instant_turn_once() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    assert!(waiting.len() >= 3, "{waiting:?}");
    assert!(waiting.iter().all(|(_, state)| state == "pending"));
    assert_eq!(
        turns_of(&engine.harness.calls(), 1),
        0,
        "a notice woke the parent"
    );
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    let heard = engine
        .until(&parent, "the parent's instant turn ended", |value| {
            !value.session.busy && value.status == SessionStatus::Idle
        })
        .await;
    assert_eq!(received(&heard).len(), waiting.len());
    rode_once(&engine, &parent, 1, &waiting).await;
    engine.send(&parent, "parent-again", "Again").await.unwrap();
    engine
        .until(&parent, "the parent's second turn ended", |value| {
            !value.session.busy && turns_of(&engine.harness.calls(), 1) == 2
        })
        .await;
    rode_once(&engine, &parent, 1, &waiting).await;
    engine.stop().await;
}

#[tokio::test]
async fn notices_waiting_at_a_restart_ride_the_parents_next_instant_turn_once() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let first = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&first).await;
    let waiting = report_states(&first, &parent).await;
    let fixture = first.stop().await;
    let again = engine_on(
        fixture,
        ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]),
    )
    .await;
    again.send(&parent, "parent-turn", "Go on").await.unwrap();
    again
        .until(&parent, "the parent's instant turn ended", |value| {
            !value.session.busy && value.status == SessionStatus::Idle
        })
        .await;
    rode_once(&again, &parent, 0, &waiting).await;
    again.stop().await;
}

#[tokio::test]
async fn a_parent_without_native_input_gets_its_waiting_notices_with_its_next_turn() {
    let no_input = || ScriptStep::Emit(HarnessSignal::InputCapability { supported: false });
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            no_input(),
            submit(),
            ScriptStep::Interrupt,
            cancelled(),
        ])
        .then(vec![no_input(), submit(), completed()]);
    let engine = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the parent's turn ended", |value| {
            !value.session.busy && value.status == SessionStatus::Idle
        })
        .await;
    rode_once(&engine, &parent, 1, &waiting).await;
    engine.stop().await;
}

#[tokio::test]
async fn notices_a_refused_turn_carried_ride_the_next_one() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![ScriptStep::Submit(Admission::rejected(
            "the harness is busy",
        ))])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    engine.send(&parent, "refused-turn", "Try").await.unwrap();
    engine
        .until(&parent, "the refused turn settled", |value| {
            !value.session.busy && value.status != SessionStatus::Running
        })
        .await;
    assert_eq!(report_states(&engine, &parent).await, waiting);
    let refused = engine.fixture.find(&parent).await.unwrap();
    assert!(
        received(&refused).is_empty(),
        "{:?}",
        report_blocks(&refused)
    );
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the next turn ended", |value| {
            !value.session.busy && turns_of(&engine.harness.calls(), 2) == 1
        })
        .await;
    let calls = engine.harness.calls();
    let inputs: Vec<&str> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { session, input } if *session > 0 => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    for (delivery, _) in &waiting {
        let attribute = format!("deliveryId=\"{delivery}\"");
        assert!(inputs[1].contains(&attribute), "{delivery}");
    }
    let states = report_states(&engine, &parent).await;
    assert!(
        states.iter().all(|(_, state)| state == "accepted"),
        "{states:?}"
    );
    engine.stop().await;
}

#[tokio::test]
async fn notices_a_turn_carried_ride_its_retry_after_a_lost_relaunch_once() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![ScriptStep::Submit(Admission::rejected_by(
            HarnessError::ConversationLost {
                message: "the conversation is gone".to_owned(),
            },
        ))])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the retried turn ended", |value| {
            !value.session.busy && turns_of(&engine.harness.calls(), 2) == 1
        })
        .await;
    rode_once(&engine, &parent, 2, &waiting).await;
    engine.stop().await;
}

#[tokio::test]
async fn resetting_a_child_tells_its_watcher() {
    let engine = engine(ScriptedHarness::new(Vec::new())).await;
    let parent = engine.create("create-parent").await;
    let a = child(&engine, &parent, "create-a").await;
    let before = report_states(&engine, &parent).await;
    engine
        .command(
            minicode_protocol::sessions::SessionsReset::NAME,
            "reset-a",
            json!({ "sessionId": a }),
        )
        .await
        .unwrap();
    let after = report_states(&engine, &parent).await;
    assert_eq!(after.len(), before.len() + 1, "{after:?}");
    assert!(
        after.iter().any(|(_, state)| state == "pending"),
        "{after:?}"
    );
    let rows = engine
        .fixture
        .rows(&format!(
            "SELECT messages FROM agent_batches WHERE watcher_id = '{parent}' AND state = 'pending'"
        ))
        .await;
    assert!(
        rows.iter()
            .flatten()
            .flatten()
            .any(|body| body.contains("reset")),
        "{rows:?}"
    );
    assert_eq!(
        turns_of(&engine.harness.calls(), 0),
        0,
        "the notice woke the parent"
    );
    engine.stop().await;
}

fn context_blocks(value: &HostSession) -> Vec<&UserBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if user.id.ends_with(":context") => Some(user),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn notices_a_turn_of_unknown_admission_carried_are_uncertain_and_never_sent_again() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![
            ScriptStep::Submit(Admission::Unknown {
                reason: "the harness didn't answer".to_owned(),
            }),
            submit(),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    engine.send(&parent, "unknown-turn", "Try").await.unwrap();
    let failed = engine
        .until(&parent, "the unknown turn settled", |value| {
            !value.session.busy && value.status != SessionStatus::Running
        })
        .await;
    let blocks = context_blocks(&failed);
    assert_eq!(blocks.len(), 1, "{:?}", report_blocks(&failed));
    assert!(blocks[0].dispatched_at.is_some());
    assert_eq!(
        blocks[0].accepted_at, None,
        "an uncertain delivery shows as taken"
    );
    assert_eq!(blocks[0].agent_messages.len(), waiting.len());
    let states = report_states(&engine, &parent).await;
    assert!(
        states.iter().all(|(_, state)| state == "accepted"),
        "{states:?}"
    );
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the next turn ended", |value| {
            !value.session.busy
                && engine
                    .harness
                    .calls()
                    .iter()
                    .filter(|call| matches!(call, Call::Submit { session, .. } if *session > 0))
                    .count()
                    == 2
        })
        .await;
    let calls = engine.harness.calls();
    let inputs: Vec<&str> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { session, input } if *session > 0 => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    for (delivery, _) in &waiting {
        let attribute = format!("deliveryId=\"{delivery}\"");
        assert!(inputs[0].contains(&attribute), "{delivery}");
        assert!(!inputs[1].contains(&attribute), "{delivery} went again");
    }
    assert_eq!(inputs[1], "Go on");
    let after = engine.fixture.find(&parent).await.unwrap();
    assert_eq!(context_blocks(&after).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn notices_never_ride_a_command_its_harness_runs_itself() {
    use minicode_harness::api::Harness as _;
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![submit(), completed(), submit(), completed()]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.raw_slash_commands = true;
    let engine = engine(harness.with_descriptor(descriptor)).await;
    let (parent, _) = idle_parent_with_notices(&engine).await;
    let waiting = report_states(&engine, &parent).await;
    engine
        .send(&parent, "command-turn", "/review now")
        .await
        .unwrap();
    let commanded = engine
        .until(&parent, "the command's turn ended", |value| {
            !value.session.busy && turns_of(&engine.harness.calls(), 1) == 1
        })
        .await;
    assert!(context_blocks(&commanded).is_empty());
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the next turn ended", |value| {
            !value.session.busy && turns_of(&engine.harness.calls(), 1) == 2
        })
        .await;
    let calls = engine.harness.calls();
    let inputs: Vec<&str> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { session: 1, input } => Some(input.text.as_str()),
            Call::Steer { session: 1, input } => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(inputs[0], "/review now");
    for (delivery, _) in &waiting {
        let attribute = format!("deliveryId=\"{delivery}\"");
        let total: usize = inputs
            .iter()
            .map(|text| text.matches(&attribute).count())
            .sum();
        assert_eq!(total, 1, "{delivery} in {inputs:#?}");
    }
    let states = report_states(&engine, &parent).await;
    assert!(
        states.iter().all(|(_, state)| state == "accepted"),
        "{states:?}"
    );
    engine.stop().await;
}
