use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{CommandId, ManualClock};
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Block, HostSession, QueueStatus, SessionDeleteParams,
    SessionStatus, SessionsDelete, SessionsListParams, SessionsListTopic, SessionsSend, TurnState,
    UserBlock, Wake, WakeReason,
};
use minicode_runtime::ReserveOutcome;
use minicode_sessions::agents::CreationKind;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::children::{agents_host, create, start, until};
use super::{Engine, completed, ctx, refused, said, upserts_until, user_ids};
use crate::client::SchemaCheck;
use crate::support::logs::Captured;

const SUMMARY: &str = "Background command \"npm test\" completed (exit code 0)";

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn delta(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

fn woke(summary: Option<&str>) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnStarted {
        wake: Wake {
            reason: WakeReason::Background,
            summary: summary.map(str::to_owned),
        },
    })
}

fn wakes(value: &HostSession) -> Vec<UserBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if user.wake.is_some() => Some(user.clone()),
            _ => None,
        })
        .collect()
}

fn outcomes(value: &HostSession) -> Vec<AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.agent_messages.clone()),
            _ => None,
        })
        .flatten()
        .filter(|message| message.kind == AgentMessageKind::Outcome)
        .collect()
}

fn idle(value: &HostSession) -> bool {
    value.status == SessionStatus::Idle && value.run_id.is_some()
}

async fn ignored(captured: &Captured, reason: &str) {
    captured
        .wait_for("sessions.wake.ignored", |record| record["reason"] == reason)
        .await;
}

#[tokio::test]
async fn a_turn_the_harness_starts_runs_settles_lists_and_reports() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            delta("Started the tests."),
            completed(),
            ScriptStep::Wait(gate.clone()),
            woke(Some(SUMMARY)),
            delta("The tests passed."),
            completed(),
        ])
        .then(vec![submit(), completed(), submit(), completed()]);
    let host = agents_host(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let parent = create(&host, "create-parent", None).await;
    let child = start(&host, "start-child", &parent, CreationKind::Attached, 1).await;
    let params = json!({ "sessionId": child, "text": "Run the tests in the background" });
    host.module
        .core()
        .command(SessionsSend::NAME, params, ctx("send-child"))
        .await
        .unwrap();
    until(
        &host,
        &parent,
        "the first outcome reaches the parent",
        |value| idle(value) && outcomes(value).len() == 1,
    )
    .await;
    let mut list = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                app: None,
                project_id: host.fixture.project.id.clone(),
                accept_unchanged: None,
                filter: None,
                known: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        list.next().await.unwrap().unwrap(),
        minicode_client::Step::Snapshot { .. }
    ));

    gate.release();
    let rows = upserts_until(&mut list, "the wake run settles in the list", |row| {
        row.id == child
            && row.status == SessionStatus::Idle
            && row.latest_turn.as_ref().is_some_and(|turn| {
                turn.state == TurnState::Settled && row.run_id.as_ref() == Some(&turn.run_id)
            })
            && row.run_id.is_some()
    })
    .await;
    let child_rows: Vec<_> = rows.iter().filter(|row| row.id == child).collect();
    let running = child_rows
        .iter()
        .position(|row| row.status == SessionStatus::Running)
        .unwrap_or_else(|| panic!("no running row in {child_rows:#?}"));
    assert!(running < child_rows.len() - 1);
    let value = host.fixture.find(&child).await.unwrap();
    let [wake] = &wakes(&value)[..] else {
        panic!("one wake block in {:#?}", value.session.blocks);
    };
    assert_eq!(wake.text, "");
    assert_eq!(
        wake.wake,
        Some(Wake {
            reason: WakeReason::Background,
            summary: Some(SUMMARY.to_owned()),
        })
    );
    let turn = wake.turn.as_ref().unwrap();
    assert_eq!(turn.state, TurnState::Settled);
    assert_eq!(value.run_id.as_ref(), Some(&turn.run_id));
    assert_eq!(
        rows.last().unwrap().latest_turn.as_ref().unwrap().run_id,
        turn.run_id
    );
    assert_eq!(said(&value), "Started the tests.The tests passed.");
    let at = value
        .session
        .blocks
        .iter()
        .position(|block| block.id() == wake.id)
        .unwrap();
    assert!(
        matches!(&*value.session.blocks[at + 1], Block::Assistant(reply) if reply.text == "The tests passed.")
    );

    until(
        &host,
        &parent,
        "the wake's outcome reaches the parent",
        |value| idle(value) && outcomes(value).len() == 2,
    )
    .await;
    let parent_value = host.fixture.find(&parent).await.unwrap();
    let outcome = &outcomes(&parent_value)[1];
    assert_eq!(outcome.from, child);
    assert!(
        outcome.body.contains("The tests passed."),
        "{}",
        outcome.body
    );
}

#[tokio::test]
async fn a_wake_keeps_the_draft_and_the_usage_limit_and_cannot_be_edited() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        })),
        completed(),
        ScriptStep::Wait(gate.clone()),
        woke(None),
        delta("Back at it."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Go").await.unwrap();
    engine
        .until(&id, "the first turn settles", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let draft = json!({ "sessionId": id, "text": "For later" });
    engine
        .command("sessions.draft", "draft-1", draft)
        .await
        .unwrap();

    gate.release();
    let value = engine
        .until(&id, "the wake settles", |value| {
            idle(value) && wakes(value).len() == 1 && said(value) == "Back at it."
        })
        .await;
    assert!(value.session.usage_limit.is_some());
    assert!(
        value.session.blocks.iter().any(
            |block| matches!(&**block, Block::User(user) if user.draft && user.text == "For later")
        ),
        "{:#?}",
        value.session.blocks
    );
    assert_eq!(wakes(&value)[0].wake.as_ref().unwrap().summary, None);

    let edit = json!({ "sessionId": id, "text": "Instead" });
    assert_eq!(
        refused(
            engine
                .command("sessions.editLastTurn", "edit-1", edit)
                .await
        ),
        (ErrorCode::Conflict, Some("wake_not_editable".to_owned()))
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_wake_while_a_run_is_open_joins_that_run() {
    let captured = Captured::install();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        woke(None),
        delta("Working."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Go").await.unwrap();
    let value = engine
        .until(&id, "the turn settles", |value| {
            idle(value) && said(value) == "Working."
        })
        .await;
    ignored(&captured, "run_open").await;
    assert!(wakes(&value).is_empty());
    assert_eq!(user_ids(&value), ["send-1"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_wake_from_a_process_being_stopped_is_ignored() {
    let captured = Captured::install();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed {
                message: "the model refused".to_owned(),
                auth_required: false,
                unavailable: None,
            },
        }),
        woke(None),
        delta("Too late."),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Go").await.unwrap();
    ignored(&captured, "not_open").await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert!(wakes(&value).is_empty());
    assert!(!said(&value).contains("Too late."));
    assert_ne!(value.status, SessionStatus::Running);
    engine.stop().await;
}

#[tokio::test]
async fn a_wake_of_a_session_being_deleted_is_ignored() {
    let captured = Captured::install();
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        completed(),
        ScriptStep::Wait(gate.clone()),
        woke(None),
    ]);
    let host = super::Host::with(harness.clone()).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let parks = harness.gate_parks();
    let params = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    let id = host
        .module
        .core()
        .command("sessions.create", params, ctx("create"))
        .await
        .unwrap()
        .session_id;
    let send = json!({ "sessionId": id, "text": "Go" });
    host.module
        .core()
        .command(SessionsSend::NAME, send, ctx("send-1"))
        .await
        .unwrap();
    until(&host, &id, "the turn settles", idle).await;
    let params = SessionDeleteParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        session_id: id.clone(),
    };
    let deleting = tokio::spawn(async move {
        client
            .command::<SessionsDelete>(CommandId("delete".to_owned()), params)
            .await
    });
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while !harness
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Park { .. }))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the deletion never stopped the process"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    gate.release();
    ignored(&captured, "retiring").await;
    parks.release();
    deleting.await.unwrap().unwrap();
    assert!(host.fixture.find(&id).await.is_none());
}

#[tokio::test]
async fn a_wake_while_an_update_is_reserved_is_ignored() {
    let captured = Captured::install();
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        completed(),
        ScriptStep::Wait(gate.clone()),
        woke(None),
        delta("Not now."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Go").await.unwrap();
    engine.until(&id, "the turn settles", idle).await;
    assert_eq!(
        engine.fence.reserve("build-2").await.unwrap(),
        ReserveOutcome::Reserved
    );
    gate.release();
    ignored(&captured, "fenced").await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert!(wakes(&value).is_empty());
    assert_eq!(value.status, SessionStatus::Idle);
    engine.fence.release().await.unwrap();
    engine.stop().await;
}

fn running_in_background(tasks: &[&str]) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
        tasks: tasks.iter().map(|task| (*task).to_owned()).collect(),
        agents: 0,
    }))
}

async fn left_running(later: Vec<ScriptStep>) -> (Engine, String) {
    let mut script = vec![submit(), running_in_background(&["npm test"]), completed()];
    script.extend(later);
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(script)).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    engine
        .until(&id, "the turn settles with its work running", |value| {
            idle(value) && value.session.background_tasks == ["npm test"]
        })
        .await;
    (engine, id)
}

#[tokio::test]
async fn a_failed_turn_keeps_the_process_its_background_work_runs_on() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        running_in_background(&["npm test"]),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed {
                message: "overloaded".to_owned(),
                auth_required: false,
                unavailable: None,
            },
        }),
        ScriptStep::Wait(gate.clone()),
        woke(Some(SUMMARY)),
        delta("The tests passed."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    engine
        .until(&id, "the turn fails with its work running", |value| {
            idle(value) && value.session.background_tasks == ["npm test"]
        })
        .await;
    gate.release();
    engine
        .until(&id, "the wake settles", |value| {
            idle(value) && wakes(value).len() == 1 && said(value) == "The tests passed."
        })
        .await;
    let calls = engine.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Park { .. } | Call::Close { .. })),
        "{calls:#?}"
    );
    engine.stop().await;
}

#[tokio::test]
async fn background_work_ends_with_the_process() {
    let gate = Gate::default();
    let clock = ManualClock::new(1_000_000);
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        running_in_background(&["npm test"]),
        completed(),
        ScriptStep::Wait(gate.clone()),
        ScriptStep::Exit {
            code: Some(0),
            signal: None,
        },
    ]);
    let engine = Engine::boot(super::Fixture::new().await, harness, clock.clock()).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    let settled = engine
        .until(&id, "the turn settles with its work running", |value| {
            idle(value) && value.session.background_tasks == ["npm test"]
        })
        .await;
    clock.set_ms(2_000_000);
    gate.release();
    let gone = engine
        .until(&id, "the work goes with the process", |value| {
            value.session.background_tasks.is_empty()
        })
        .await;
    assert_eq!(gone.updated_at, settled.updated_at);
    engine.stop().await;
}

#[tokio::test]
async fn background_work_is_forgotten_at_boot() {
    let fixture = super::Fixture::new().await;
    let mut value = fixture.session("left", Vec::new());
    value.session.background_tasks = vec!["npm run dev".to_owned()];
    fixture
        .save(
            &value,
            None,
            super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let clock = ManualClock::new(value.updated_at + 60_000);
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    let booted = engine.fixture.find("left").await.unwrap();
    assert!(booted.session.background_tasks.is_empty());
    assert_eq!(booted.revision, value.revision + 1);
    assert_eq!(booted.updated_at, value.updated_at);
    engine.stop().await;
}

#[tokio::test]
async fn a_send_that_would_restart_the_agent_over_its_background_work_is_refused() {
    let (engine, id) = left_running(vec![submit(), completed()]).await;
    let configure =
        |model: &str| json!({ "sessionId": id, "model": model, "runtimeMode": "supervised" });
    engine
        .command(
            "sessions.configure",
            "configure-1",
            configure("claude:opus-5"),
        )
        .await
        .unwrap();
    let error = engine
        .send(&id, "send-2", "Go on")
        .await
        .expect_err("the send was admitted");
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Busy, Some("background_work_running"))
    );
    assert_eq!(
        error.message,
        "1 background task is running; this change restarts the agent. Stop them or wait."
    );
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(user_ids(&value), ["send-1"]);
    assert_eq!(value.session.background_tasks, ["npm test"]);
    let calls = engine.harness.calls();
    assert_eq!(super::opens(&calls).len(), 1);
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Park { .. } | Call::Close { .. })),
        "{calls:#?}"
    );
    assert!(
        engine
            .fixture
            .rows("SELECT command_id FROM receipts WHERE command_id = 'send-2'")
            .await
            .is_empty()
    );

    engine
        .command(
            "sessions.configure",
            "configure-2",
            configure("claude:sonnet-5"),
        )
        .await
        .unwrap();
    engine.send(&id, "send-3", "Go on").await.unwrap();
    engine
        .until(&id, "the turn on the same process settles", |value| {
            idle(value) && user_ids(value) == ["send-1", "send-3"]
        })
        .await;
    assert_eq!(super::opens(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

const NEWS: &str =
    "Background command completed (exit 1): npm test\n\nOutput tail:\nTests: 1 failed";

fn news() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::BackgroundFinished {
        summary: NEWS.to_owned(),
    })
}

#[tokio::test]
async fn finished_background_work_wakes_an_idle_agent_with_its_news() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        completed(),
        news(),
        submit(),
        delta("One test failed."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    let value = engine
        .until(&id, "the news wakes the agent", |value| {
            idle(value) && said(value) == "One test failed."
        })
        .await;
    let [wake] = &wakes(&value)[..] else {
        panic!("one wake in {:#?}", value.session.blocks);
    };
    assert_eq!(
        wake.wake,
        Some(Wake {
            reason: WakeReason::Background,
            summary: Some(NEWS.to_owned()),
        })
    );
    assert_eq!(
        wake.text,
        format!("<minicode kind=\"background\">\n{NEWS}\n</minicode>")
    );
    assert_eq!(wake.turn.as_ref().unwrap().state, TurnState::Settled);
    let calls = engine.harness.calls();
    let inputs = super::submits(&calls);
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1].text, wake.text);
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_drops_the_news_it_held() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        news(),
        delta("Working."),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    let running = engine
        .until(&id, "the turn works", |value| said(value) == "Working.")
        .await;
    let cancel = json!({ "sessionId": id, "runId": running.run_id });
    engine
        .command("sessions.cancel", "cancel-1", cancel)
        .await
        .unwrap();
    engine
        .until(&id, "the stop settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    engine.send(&id, "send-2", "Go on").await.unwrap();
    let value = engine
        .until(&id, "the user's next turn settles", |value| {
            idle(value) && user_ids(value).contains(&"send-2".to_owned())
        })
        .await;
    assert!(wakes(&value).is_empty());
    let calls = engine.harness.calls();
    let inputs = super::submits(&calls);
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1].text, "Go on");
    engine.stop().await;
}

#[tokio::test]
async fn news_held_for_a_deleted_session_is_dropped() {
    let captured = Captured::install();
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        completed(),
        ScriptStep::Wait(gate.clone()),
        news(),
        running_in_background(&["npm run dev"]),
    ]);
    let host = super::Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let params = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    let id = host
        .module
        .core()
        .command("sessions.create", params, ctx("create"))
        .await
        .unwrap()
        .session_id;
    let send = json!({ "sessionId": id, "text": "Run the tests" });
    host.module
        .core()
        .command(SessionsSend::NAME, send, ctx("send-1"))
        .await
        .unwrap();
    until(&host, &id, "the turn settles", idle).await;
    let draft = json!({ "sessionId": id, "text": "For later" });
    host.module
        .core()
        .command("sessions.draft", draft, ctx("draft-1"))
        .await
        .unwrap();
    gate.release();
    until(&host, &id, "the news is held", |value| {
        value.session.background_tasks == ["npm run dev"]
    })
    .await;
    let params = SessionDeleteParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        session_id: id.clone(),
    };
    client
        .command::<SessionsDelete>(CommandId("delete".to_owned()), params)
        .await
        .unwrap();
    captured
        .wait_for("sessions.background_news", |record| {
            record["outcome"] == "dropped" && record["session_id"] == id.as_str()
        })
        .await;
}

#[tokio::test]
async fn a_queued_message_waits_for_background_work_instead_of_pausing_the_queue() {
    let captured = Captured::install();
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        running_in_background(&["npm test"]),
        completed(),
        ScriptStep::Wait(gate.clone()),
        running_in_background(&[]),
        submit(),
        delta("On Opus."),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send-1", "Run the tests").await.unwrap();
    engine
        .until(&id, "the turn settles with its work running", |value| {
            idle(value) && value.session.background_tasks == ["npm test"]
        })
        .await;
    let configure =
        json!({ "sessionId": id, "model": "claude:opus-5", "runtimeMode": "supervised" });
    engine
        .command("sessions.configure", "configure-1", configure)
        .await
        .unwrap();
    let queue = json!({ "sessionId": id, "text": "Go on" });
    engine
        .command("sessions.queue", "queued", queue)
        .await
        .unwrap();
    captured.wait_for("sessions.drain", |_| true).await;
    let waiting = engine.fixture.find(&id).await.unwrap();
    assert_eq!(waiting.session.queue_status, Some(QueueStatus::Active));
    assert_eq!(waiting.session.queued_messages.len(), 1);

    gate.release();
    let value = engine
        .until(
            &id,
            "the queued message goes once the work ended",
            |value| idle(value) && user_ids(value).len() == 2,
        )
        .await;
    let texts: Vec<&str> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["Run the tests", "Go on"]);
    assert_eq!(said(&value), "On Opus.");
    assert!(value.session.queued_messages.is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_between_turns_ends_the_background_work() {
    let (engine, id) = left_running(vec![ScriptStep::Interrupt, running_in_background(&[])]).await;
    let stop = json!({ "sessionId": id });
    engine
        .command("sessions.cancel", "cancel-1", stop.clone())
        .await
        .unwrap();
    let value = engine
        .until(&id, "the work is stopped", |value| {
            value.session.background_tasks.is_empty()
        })
        .await;
    assert_eq!(value.status, SessionStatus::Idle);
    assert_eq!(user_ids(&value), ["send-1"]);
    assert!(
        engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    assert_eq!(
        refused(engine.command("sessions.cancel", "cancel-2", stop).await),
        (ErrorCode::Conflict, Some("stale_run".to_owned()))
    );
    engine.stop().await;
}
