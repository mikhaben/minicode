use super::*;

const START: i64 = 1_800_000_000_000;
const WINDOW: u64 = 2_500;

async fn advance(engine: &Engine, clock: &ManualClock, ms: u64) {
    clock.set_ms(clock.clock().now_ms() + i64::try_from(ms).unwrap());
    tokio::time::sleep(Duration::from_millis(ms + 1)).await;
    let barrier = json!({ "sessionId": "no-such-session", "messageId": "none" });
    assert!(
        engine
            .command(SessionsUndoSend::NAME, "barrier", barrier)
            .await
            .is_err()
    );
}

fn users_turn_outcome(child: &str, reply: &str) -> String {
    format!(
        "Session {child} finished a turn the user started there. This is the user's exchange \
         with it, not the result of a task of yours.\n\n{reply}"
    )
}

#[tokio::test]
async fn the_users_message_to_a_finished_child_wakes_its_idle_parent_once_with_both() {
    let answer = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            delta("Built"),
            completed(),
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Checked the edge case"),
            completed(),
        ])
        .then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    let reported = engine
        .until(&parent, "the task's outcome", |value| {
            !value.session.busy && kinds(value) == [AgentMessageKind::Outcome]
        })
        .await;
    assert_eq!(received(&reported)[0].request_id.as_deref(), Some("build"));

    engine
        .send(&child, "check", "Check the edge case")
        .await
        .unwrap();
    engine
        .until(&child, "the user's turn in the child", |value| {
            value.session.busy
        })
        .await;
    assert_eq!(
        engine
            .fixture
            .rows("SELECT kind, state FROM agent_batches WHERE kind = 'notice'")
            .await,
        vec![vec![Some("notice".to_owned()), Some("pending".to_owned())]],
        "the notice waits for the parent's next turn"
    );
    let parent_now = engine.fixture.find(&parent).await.unwrap();
    assert!(!parent_now.session.busy && parent_now.session.queued_messages.is_empty());
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        3,
        "the notice woke the parent"
    );

    answer.release();
    let woke = engine
        .until(
            &parent,
            "the parent's turn over the user's exchange",
            |value| !value.session.busy && received(value).len() == 3,
        )
        .await;
    let last = woke
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(user),
            _ => None,
        })
        .unwrap();
    let [notice, outcome] = &last.agent_messages[..] else {
        panic!("{:?}", last.agent_messages)
    };
    assert_eq!(notice.kind, AgentMessageKind::Notice);
    assert!(
        notice
            .body
            .ends_with("The user wrote:\nCheck the edge case"),
        "{}",
        notice.body
    );
    assert_eq!(outcome.kind, AgentMessageKind::Outcome);
    assert_eq!(
        (outcome.request_id.as_deref(), outcome.generation),
        (None, None)
    );
    assert_eq!(
        outcome.body,
        users_turn_outcome(&child, "Checked the edge case")
    );
    assert!(last.text.contains("origin=\"user\""), "{}", last.text);
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        4,
        "the parent woke twice"
    );
    engine.stop().await;
}

#[tokio::test]
async fn the_users_message_to_a_child_reaches_its_running_parent_at_once() {
    let answer = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Steer(Admission::Accepted),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(answer.clone()),
            delta("Looked"),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "the parent's turn", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    engine.send(&child, "look", "Look at it").await.unwrap();
    let told = engine
        .until(
            &parent,
            "the notice steered into the parent's turn",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    assert!(told.session.busy);
    assert!(engine.fixture.find(&child).await.unwrap().session.busy);
    assert!(received(&told)[0].body.contains(
        "It started a turn of the user's there. This is the user's exchange with it, not a \
         reply to a task of yours; its outcome follows."
    ));
    answer.release();
    let heard = engine
        .until(&parent, "the outcome steered too", |value| {
            !value.session.busy
                && kinds(value) == [AgentMessageKind::Notice, AgentMessageKind::Outcome]
        })
        .await;
    assert_eq!(
        received(&heard)[1].body,
        users_turn_outcome(&child, "Looked")
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}

#[tokio::test]
async fn the_users_steer_into_a_parents_task_dates_the_childs_row() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    let before = summary(&engine, &child).await.latest_turn.unwrap();
    assert_eq!(before.last_user_input_at, None, "{before:?}");
    engine
        .command(
            "sessions.steer",
            "user-steer",
            json!({ "sessionId": child, "text": "Also check the docs" }),
        )
        .await
        .unwrap();
    let steered = engine
        .until(&child, "the harness took the user's steer", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.text == "Also check the docs" && user.accepted_at.is_some())
            })
        })
        .await;
    let accepted = steered
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.text == "Also check the docs" => user.accepted_at,
            _ => None,
        });
    let row = WatchedRow::from(&summary(&engine, &child).await);
    let latest = row.latest_turn.unwrap();
    assert_eq!(latest.last_user_input_at, accepted);
    assert_eq!(
        latest.provenance.map(|provenance| provenance.initiated_by),
        Some(minicode_protocol::sessions::Actor::agent(&parent))
    );
    done.release();
    engine
        .until(&parent, "the parent heard the result", |value| {
            !value.session.busy && kinds(value).contains(&AgentMessageKind::Outcome)
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn the_users_safe_input_steer_into_a_parents_task_tells_the_parent_at_once() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::SafeInput,
            ScriptStep::SafeInput,
            completed(),
        ])
        .then(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::SafeInput,
            ScriptStep::Wait(done.clone()),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "the parent's turn", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.steer",
            "user-steer",
            json!({ "sessionId": child, "text": "Also check the docs" }),
        )
        .await
        .unwrap();
    let told = engine
        .until(
            &parent,
            "the notice steered into the parent's turn",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    assert!(received(&told)[0].body.contains("Also check the docs"));
    let steered = engine
        .until(&child, "the harness took the user's steer", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.text == "Also check the docs" && user.accepted_at.is_some())
            })
        })
        .await;
    let block = steered
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.text == "Also check the docs" => Some(user.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        block.actor.as_deref(),
        Some(&minicode_protocol::sessions::Actor::user())
    );
    let latest = summary(&engine, &child).await.latest_turn.unwrap();
    assert_eq!(latest.last_user_input_at, block.accepted_at);
    assert!(
        engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::SafeInput { .. }))
    );
    done.release();
    engine
        .until(&parent, "the outcome follows the notice", |value| {
            !value.session.busy
                && kinds(value) == [AgentMessageKind::Notice, AgentMessageKind::Outcome]
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn the_users_queued_steer_through_safe_input_tells_the_running_parent_once() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::SafeInput,
            ScriptStep::SafeInput,
            completed(),
        ])
        .then(vec![
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            submit(),
            ScriptStep::SafeInput,
            ScriptStep::Wait(done.clone()),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "the parent's turn", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "user-queue",
            json!({ "sessionId": child, "text": "Queued user steer", "followUp": "steer" }),
        )
        .await
        .unwrap();
    let steered = engine
        .until(&child, "the harness took the queued steer", |value| {
            user_block(value, "Queued user steer").is_some_and(|user| user.accepted_at.is_some())
        })
        .await;
    assert_eq!(
        user_block(&steered, "Queued user steer")
            .unwrap()
            .actor
            .as_deref(),
        Some(&minicode_protocol::sessions::Actor::user())
    );
    let told = engine
        .until(
            &parent,
            "the notice steered into the parent's turn",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    assert!(received(&told)[0].body.contains("Queued user steer"));
    done.release();
    engine
        .until(&parent, "the outcome follows the notice", |value| {
            !value.session.busy
                && kinds(value) == [AgentMessageKind::Notice, AgentMessageKind::Outcome]
        })
        .await;
    engine.stop().await;
}

fn user_block(value: &HostSession, text: &str) -> Option<minicode_protocol::sessions::UserBlock> {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.text == text => Some(user.clone()),
            _ => None,
        })
}

#[tokio::test]
async fn the_users_queued_message_drained_into_a_parents_task_tells_the_parent_at_once() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Steer(Admission::Accepted),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "the parent's turn", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "user-queue",
            json!({ "sessionId": child, "text": "Also check the docs", "followUp": "steer" }),
        )
        .await
        .unwrap();
    let told = engine
        .until(
            &parent,
            "the notice steered into the parent's turn",
            |value| kinds(value) == [AgentMessageKind::Notice],
        )
        .await;
    assert!(received(&told)[0].body.contains("Also check the docs"));
    let steered = engine
        .until(&child, "the harness took the drained message", |value| {
            user_block(value, "Also check the docs").is_some_and(|user| user.accepted_at.is_some())
        })
        .await;
    let block = user_block(&steered, "Also check the docs").unwrap();
    assert!(block.turn.is_none(), "{block:?}");
    assert_eq!(
        block.actor.as_deref(),
        Some(&minicode_protocol::sessions::Actor::user())
    );
    let latest = summary(&engine, &child).await.latest_turn.unwrap();
    assert_eq!(latest.last_user_input_at, block.accepted_at);
    done.release();
    engine
        .until(&parent, "the outcome follows the notice", |value| {
            !value.session.busy
                && kinds(value) == [AgentMessageKind::Notice, AgentMessageKind::Outcome]
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn the_users_queued_message_after_a_parents_task_starts_the_users_turn() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Wait(done.clone()),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "user-queue",
            json!({ "sessionId": child, "text": "Then tidy up", "followUp": "queue" }),
        )
        .await
        .unwrap();
    let queued = engine.fixture.find(&child).await.unwrap();
    assert_eq!(
        queued.session.queued_messages[0].actor.as_deref(),
        Some(&minicode_protocol::sessions::Actor::user())
    );
    done.release();
    let value = engine
        .until(&child, "the queued message's turn settles", |value| {
            !value.session.busy
                && user_block(value, "Then tidy up").is_some_and(|user| {
                    user.turn
                        .as_ref()
                        .is_some_and(|turn| turn.provenance.is_some())
                })
        })
        .await;
    let block = user_block(&value, "Then tidy up").unwrap();
    let provenance = block.turn.unwrap().provenance.unwrap();
    assert_eq!(
        provenance.initiated_by,
        minicode_protocol::sessions::Actor::user()
    );
    assert_eq!(provenance.task, None);
    assert_eq!(
        block.actor.as_deref(),
        Some(&minicode_protocol::sessions::Actor::user())
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_undone_message_to_a_child_tells_its_parent_nothing() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        clock.clock(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let held = json!({ "sessionId": child, "text": "Never mind", "undoMs": WINDOW });
    engine
        .command(SessionsSend::NAME, "held", held)
        .await
        .unwrap();
    let notices = "SELECT count(*) FROM agent_batches WHERE kind = 'notice'";
    assert_eq!(engine.fixture.rows(notices).await, [[Some("0".to_owned())]]);
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": child, "messageId": "held" }),
        )
        .await
        .unwrap();
    advance(&engine, &clock, WINDOW + 1).await;
    assert_eq!(engine.fixture.rows(notices).await, [[Some("0".to_owned())]]);
    let kept = json!({ "sessionId": child, "text": "Do it", "undoMs": WINDOW });
    engine
        .command(SessionsSend::NAME, "kept", kept)
        .await
        .unwrap();
    advance(&engine, &clock, WINDOW + 1).await;
    let went = engine.fixture.find(&child).await.unwrap();
    assert!(went.session.blocks.iter().any(|block| block.id() == "kept"));
    assert_eq!(
        engine
            .fixture
            .rows("SELECT delivery_id FROM agent_batches WHERE kind = 'notice'")
            .await,
        [[Some(format!("{child}:notice:kept:message:{parent}"))]]
    );
    engine.stop().await;
}

async fn steer_message(engine: &Engine, parent: &str, child: &str, request: &str, body: &str) {
    engine
        .module
        .core()
        .command(
            "sessions.steer",
            json!({ "sessionId": child, "text": body }),
            CommandContext {
                messages: vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Message,
                    from: parent.to_owned(),
                    to: child.to_owned(),
                    generation: Some(1),
                    request_id: Some(request.to_owned()),
                    body: body.to_owned(),
                    ..AgentMessage::default()
                }],
                ..CommandContext::system(CommandId(format!("message-{request}")), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn editing_the_users_turn_in_a_child_tells_the_parent_its_message_was_dropped() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(gate.clone()),
            delta("First"),
            completed(),
            ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let grandchild = attached(&engine, &child, 2, "create-grandchild").await;
    engine.send(&child, "look", "Look").await.unwrap();
    engine
        .until(&child, "the user's turn in the child", |value| {
            value.session.busy
        })
        .await;
    steer_message(&engine, &parent, &child, "hint", "Check the logs").await;
    configure(
        &engine,
        &grandchild,
        "configure-grandchild",
        "claude:opus-5",
        json!({}),
    )
    .await;
    engine
        .until(&child, "the notice steered into the user's turn", |value| {
            received(value)
                .iter()
                .any(|message| message.kind == AgentMessageKind::Notice)
        })
        .await;
    gate.release();
    engine
        .until(&child, "the user's turn ended", |value| !value.session.busy)
        .await;
    engine
        .command(
            "sessions.editLastTurn",
            "edit",
            json!({ "sessionId": child, "text": "Look again" }),
        )
        .await
        .unwrap();
    let edited = engine
        .until(&child, "the edited turn ended", |value| {
            !value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| block.id() == "edit")
        })
        .await;
    let kinds: Vec<_> = received(&edited)
        .iter()
        .map(|message| (message.kind, message.from.clone()))
        .collect();
    assert_eq!(
        kinds,
        [(AgentMessageKind::Notice, grandchild.clone())],
        "the parent's message stayed, or the notice went"
    );
    let at = |id: &str| {
        edited
            .session
            .blocks
            .iter()
            .position(|block| block.id() == id)
    };
    let notice = edited
        .session
        .blocks
        .iter()
        .position(|block| matches!(&**block, Block::User(user) if !user.agent_messages.is_empty()))
        .unwrap();
    assert!(at("edit").unwrap() < notice);
    let calls = engine.harness.calls();
    let resent = submits(&calls)
        .into_iter()
        .find(|input| input.text.starts_with("Look again"))
        .unwrap();
    assert_eq!(
        resent.text.matches("changed session").count(),
        1,
        "{}",
        resent.text
    );
    let told = engine
        .fixture
        .rows(
            "SELECT watcher_id, json_extract(messages, '$[0].body') FROM agent_batches \
             WHERE kind = 'notice' AND json_extract(messages, '$[0].action') = 'discard'",
        )
        .await;
    assert_eq!(
        told,
        [[
            Some(parent.clone()),
            Some(format!(
                "The user edited their turn in session {child}; your message hint, which reached \
                 that turn, was removed with it and wasn't sent again."
            ))
        ]]
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_agents_turn_in_a_child_is_not_the_users_to_edit() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "the task's turn ended", |value| !value.session.busy)
        .await;
    let refused = engine
        .command(
            "sessions.editLastTurn",
            "edit",
            json!({ "sessionId": child, "text": "Instead" }),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.reason.as_deref(), Some("wake_not_editable"));
    engine.stop().await;
}
