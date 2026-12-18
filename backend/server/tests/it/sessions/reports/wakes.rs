use super::*;
use crate::flow::{Flow, Follower, command, idle, send, texts};
use crate::support::fake::{Fake, stdin};
use minicode_protocol::sessions::{SessionsCreate, WakeReason};

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_test_result_wakes_while_the_dev_server_keeps_running() {
    const TEST_RUNNING: &str = "reports.codex_background_test_running";
    let mut flow = Flow::with_fake(
        Fake::new(
            "codex",
            &["codex/background-test-finishes-with-server-running.jsonl"],
        ),
        &[("MINICODE_TEST_PAUSE", TEST_RUNNING)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = command::<SessionsCreate>(
        &client,
        "create",
        json!({"projectId": project.id, "harness": "codex",
            "model": "codex:gpt-5.6", "runtimeMode": "supervised"}),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "start", &session, "Run the server and tests")
        .await
        .unwrap();
    follower
        .until(
            "the turn yielded with both commands in the background",
            |v| idle(v) && v.session.background_tasks == ["npm run dev", "npm test"],
        )
        .await;
    crate::flow::agents::release(&flow, TEST_RUNNING);
    follower
        .until("the test finished and the dev server remains", |v| {
            v.session.background_tasks == ["npm run dev"]
        })
        .await;
    let woken = follower
        .until("the test result woke Codex while the server remains", |v| {
            idle(v)
                && texts(v, "assistant")
                    .iter()
                    .any(|t| t == "The tests failed.")
        })
        .await;
    assert_eq!(woken.session.background_tasks, ["npm run dev"]);
    let wakes = woken
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => user.wake.as_ref(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [wake] = &wakes[..] else {
        panic!("one wake for the completed test: {wakes:?}");
    };
    assert_eq!(wake.reason, WakeReason::Background);
    let summary = wake.summary.as_deref().unwrap();
    assert!(summary.contains("npm test") && summary.contains("Tests: 1 failed"));
    let turns = stdin(&flow.fake.log())
        .into_iter()
        .filter(|frame| frame["method"] == "turn/start")
        .collect::<Vec<_>>();
    assert_eq!(turns.len(), 2);
    let wake_input = turns[1]["params"]["input"][0]["text"].as_str().unwrap();
    assert!(wake_input.contains(summary));
    flow.daemon.stop();
}

#[tokio::test]
async fn two_daemon_background_outcomes_wait_for_one_independent_parent_turn() {
    let begin = Gate::default();
    let milestone = |summary: &str| {
        ScriptStep::Emit(HarnessSignal::BackgroundFinished {
            summary: summary.to_owned(),
        })
    };
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            delta("Started checks"),
            completed(),
            ScriptStep::Wait(begin.clone()),
            milestone("First check ended"),
            submit(),
            delta("First result"),
            completed(),
            milestone("Second check ended"),
            submit(),
            delta("Second result"),
            completed(),
        ])
        .then(vec![
            submit(),
            delta("Initial report received"),
            completed(),
            submit(),
            delta("Both updates received"),
            completed(),
        ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine
        .send(&child, "foreground", "Run the checks")
        .await
        .unwrap();
    engine
        .until(&parent, "initial outcome reaches the parent", |v| {
            !v.session.busy && !messages(v).is_empty()
        })
        .await;
    begin.release();
    engine
        .until(&child, "both daemon wakes settled", |v| {
            !v.session.busy
                && v.session
                    .blocks
                    .iter()
                    .any(|b| matches!(&**b,Block::Assistant(a) if a.text=="Second result"))
        })
        .await;
    let rows = engine
        .fixture
        .rows("SELECT policy,state FROM agent_batches WHERE kind='outcome' ORDER BY rowid")
        .await;
    let passive = vec![Some("passive".to_owned()), Some("pending".to_owned())];
    assert_eq!(&rows[1..], &[passive.clone(), passive]);
    engine
        .send(&parent, "independent", "Review the checks")
        .await
        .unwrap();
    let received = engine
        .until(&parent, "two outcomes in the independent turn", |v| {
            !v.session.busy && messages(v).len() == 3
        })
        .await;
    let group = received
        .session
        .blocks
        .iter()
        .find_map(|b| match &**b {
            Block::User(u)
                if u.agent_messages.len() == 2
                    && u.agent_messages
                        .iter()
                        .all(|m| m.kind == AgentMessageKind::Outcome) =>
            {
                Some(&u.agent_messages)
            }
            _ => None,
        })
        .unwrap();
    assert!(group[0].body.contains("First result") && group[1].body.contains("Second result"));
    assert_ne!(group[0].delivery_id, group[1].delivery_id);
    engine.stop().await;
}

fn users_turn_outcome(child: &str, reply: &str) -> String {
    format!(
        "Session {child} finished a turn the user started there. This is the user's exchange \
         with it, not the result of a task of yours.\n\n{reply}"
    )
}

fn native_work(running: &[&str], agents: &[&str]) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::ExecutionState {
        running: running.iter().map(|id| (*id).to_owned()).collect(),
        agents: agents.iter().map(|id| (*id).to_owned()).collect(),
        known: true,
    })
}

fn child_over_subagent(done: &Gate) -> Vec<ScriptStep> {
    vec![
        submit(),
        native_work(&["sub-1"], &["sub-1"]),
        delta("Started a reviewer"),
        completed(),
        ScriptStep::Wait(done.clone()),
    ]
}

async fn outcome_rows(engine: &Engine) -> Vec<Vec<Option<String>>> {
    engine
        .fixture
        .rows(
            "SELECT state, CAST(wake AS TEXT) FROM agent_batches WHERE kind = 'outcome' \
             ORDER BY rowid",
        )
        .await
}

fn held_for_wake() -> Vec<Vec<Option<String>>> {
    vec![vec![Some("held".to_owned()), Some("1".to_owned())]]
}

async fn delegate_over_subagent(engine: &Engine, parent: &str, child: &str) {
    engine
        .send(parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(parent, "parent settled", |value| !value.session.busy)
        .await;
    engine.send(child, "child-turn", "Review").await.unwrap();
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while outcome_rows(engine).await != held_for_wake() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the outcome doesn't wait for the wake turn: {:?}",
            outcome_rows(engine).await
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_outcome_waiting_for_a_wake_turn_goes_after_the_grace() {
    const MINUTE: Duration = Duration::from_secs(60);
    parking_clock(async {
        let done = Gate::default();
        let mut child_script = child_over_subagent(&done);
        child_script.push(native_work(&["dev"], &[]));
        let harness = ScriptedHarness::new(Vec::new())
            .then(vec![submit(), completed()])
            .then(child_script)
            .then(vec![submit(), completed()]);
        let engine = engine(Fixture::with_agents().await, harness).await;
        let parent = engine.create("create-parent").await;
        let child = child(&engine, &parent).await;
        delegate_over_subagent(&engine, &parent, &child).await;
        let mut events = engine.events();
        done.release();
        events.recv().await.unwrap();
        engine.core().rotation_pending().await.unwrap();
        let start = tokio::time::Instant::now();
        parking_tick(&engine, start, minicode_sessions::park::WAKE_GRACE - MINUTE).await;
        assert!(messages(&engine.fixture.find(&parent).await.unwrap()).is_empty());
        assert_eq!(outcome_rows(&engine).await, held_for_wake());
        parking_tick(&engine, start, minicode_sessions::park::WAKE_GRACE).await;
        let reported = engine
            .until(&parent, "the outcome after the grace", |value| {
                messages(value).len() == 1 && !value.session.busy
            })
            .await;
        assert_eq!(
            messages(&reported)[0].body,
            users_turn_outcome(&child, "Started a reviewer")
        );
        assert!(
            !closed(&engine.harness.calls(), 1),
            "the grace ended the child's process"
        );
        engine.stop().await;
    })
    .await;
}

#[tokio::test]
async fn an_outcome_waiting_for_a_wake_turn_goes_when_the_process_exits() {
    let done = Gate::default();
    let mut child_script = child_over_subagent(&done);
    child_script.push(ScriptStep::Exit {
        code: Some(0),
        signal: None,
    });
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), submit(), completed()])
        .then(child_script);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
    delegate_over_subagent(&engine, &parent, &child).await;
    assert!(messages(&engine.fixture.find(&parent).await.unwrap()).is_empty());
    done.release();
    let reported = engine
        .until(&parent, "the outcome after the exit", |value| {
            messages(value).len() == 1 && !value.session.busy
        })
        .await;
    assert_eq!(
        messages(&reported)[0].body,
        users_turn_outcome(&child, "Started a reviewer")
    );
    let stamped = engine
        .fixture
        .rows(
            "SELECT CAST(created_at IS NOT NULL AND updated_at >= created_at AS TEXT) \
             FROM agent_batches",
        )
        .await;
    assert_eq!(stamped, vec![vec![Some("1".to_owned())]; 2]);
    engine.stop().await;
}

#[tokio::test]
async fn an_outcome_waiting_for_a_wake_turn_goes_after_a_restart() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(child_over_subagent(&done));
    let first = engine(Fixture::with_agents().await, harness).await;
    let parent = first.create("create-parent").await;
    let child = child(&first, &parent).await;
    delegate_over_subagent(&first, &parent, &child).await;
    let fixture = first.stop().await;
    let second = engine(
        fixture,
        ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]),
    )
    .await;
    let reported = second
        .until(&parent, "the outcome after the restart", |value| {
            messages(value).len() == 1 && !value.session.busy
        })
        .await;
    assert_eq!(
        messages(&reported)[0].body,
        users_turn_outcome(&child, "Started a reviewer")
    );
    second.stop().await;
}

#[tokio::test]
async fn the_user_discards_another_sessions_message_from_a_paused_queue() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let first = engine(Fixture::with_agents().await, harness).await;
    let parent = first.create("create-parent").await;
    first.send(&parent, "parent-turn", "Working").await.unwrap();
    first
        .until(&parent, "approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    for (id, from) in [("report", "worker"), ("other", "reviewer")] {
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: from.to_owned(),
            to: parent.clone(),
            generation: None,
            request_id: None,
            delivery_id: Some(format!("{id}:{parent}")),
            status: Some(AgentMessageStatus::Settled),
            truncated: false,
            body: "Done".to_owned(),
            ..AgentMessage::default()
        };
        first
            .core()
            .command(
                "sessions.queue",
                json!({ "sessionId": parent, "text": "Done", "followUp": "queue" }),
                CommandContext {
                    messages: vec![message],
                    ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
                },
            )
            .await
            .unwrap();
    }
    let running = first.fixture.find(&parent).await.unwrap();
    first
        .command(
            "sessions.cancel",
            "stop",
            json!({ "sessionId": parent, "runId": running.run_id }),
        )
        .await
        .unwrap();
    first
        .until(&parent, "the paused queue", |value| {
            !value.session.busy && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    let entry = |id: &str| json!({ "sessionId": parent, "queueId": id });
    let by_agent = first
        .core()
        .command(
            SessionsQueueRemove::NAME,
            entry("report"),
            CommandContext::system(CommandId("agent-remove".to_owned()), AppId::MINICODE),
        )
        .await;
    assert_eq!(
        refusal(by_agent),
        (ErrorCode::Unsupported, Some("agent_message".to_owned()))
    );
    for method in [
        SessionsQueueUpdate::NAME,
        SessionsQueueSteer::NAME,
        SessionsQueueHold::NAME,
    ] {
        let params = json!({ "sessionId": parent, "queueId": "other", "text": "Edited",
            "attachments": [] });
        let refused = first
            .core()
            .command(method, params, from_desktop(&format!("{method}-other")))
            .await;
        assert_eq!(
            refusal(refused),
            (ErrorCode::Unsupported, Some("agent_message".to_owned())),
            "{method}"
        );
    }
    first
        .core()
        .command(
            SessionsQueueRemove::NAME,
            entry("report"),
            from_desktop("discard"),
        )
        .await
        .unwrap();
    let queued = |value: &HostSession| -> Vec<String> {
        value
            .session
            .queued_messages
            .iter()
            .map(|item| item.id.clone())
            .collect()
    };
    assert_eq!(
        queued(&first.fixture.find(&parent).await.unwrap()),
        ["other"]
    );
    let second = engine(first.stop().await, ScriptedHarness::new(Vec::new())).await;
    second.core().rotation_pending().await.unwrap();
    assert_eq!(
        queued(&second.fixture.find(&parent).await.unwrap()),
        ["other"]
    );
    second.stop().await;
}

#[tokio::test]
async fn a_leaf_child_launches_without_its_harness_subagents() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent settled", |value| !value.session.busy)
        .await;
    engine.send(&child, "child-turn", "Work").await.unwrap();
    engine
        .until(&child, "child settled", |value| !value.session.busy)
        .await;
    let calls = engine.harness.calls();
    let launched: Vec<(String, bool)> = super::super::opens(&calls)
        .into_iter()
        .map(|open| (open.session_id.0.clone(), open.disable_builtin_subagents))
        .collect();
    assert_eq!(launched, [(parent.clone(), false), (child.clone(), true)]);
    engine.stop().await;
}
