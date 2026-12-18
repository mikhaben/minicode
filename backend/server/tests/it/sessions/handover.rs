use std::sync::{Arc, Mutex};

use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::{ClientId, Clock};
use minicode_protocol::sessions::{
    QueueStatus, SessionsApprove, SessionsCancel, SessionsQueue, SessionsQueueHold,
    SessionsQueueRemove,
};
use minicode_protocol::settings::{FollowUpBehavior, SettingChange};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::{ClientInfo, Via};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Wiring, ask_approval, completed, run, submits};
use crate::flow::idle;

#[derive(Default, Clone)]
struct Settles(Arc<Mutex<Vec<bool>>>);

impl SettledTurns for Settles {
    fn settled(
        &self,
        _: &rusqlite::Transaction<'_>,
        turn: &SettledTurn<'_>,
        _: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        self.0.lock().unwrap().push(turn.wakes_again);
        Ok(None)
    }
}

impl Settles {
    fn seen(&self) -> Vec<bool> {
        self.0.lock().unwrap().clone()
    }
}

async fn engine(script: Vec<ScriptStep>) -> (Engine, Settles) {
    engine_with(ScriptedHarness::new(script)).await
}

async fn engine_with(harness: ScriptedHarness) -> (Engine, Settles) {
    let settles = Settles::default();
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        Clock::system(),
        Wiring {
            settled: vec![Arc::new(settles.clone())],
            ..Wiring::default()
        },
    )
    .await;
    engine
        .fixture
        .settings()
        .set(SettingChange::SessionsFollowUpBehavior(
            FollowUpBehavior::Queue,
        ))
        .await
        .unwrap();
    (engine, settles)
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn held_turn(then: Vec<ScriptStep>) -> Vec<ScriptStep> {
    let mut script = vec![submit(), ask_approval("hold"), ScriptStep::Respond];
    script.extend(then);
    script.push(completed());
    script
}

async fn first_with_one_queued(engine: &Engine) -> String {
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    run::<SessionsQueue>(
        engine,
        "one",
        &id,
        json!({ "text": "One", "followUp": "queue" }),
    )
    .await
    .unwrap();
    id
}

async fn approve(engine: &Engine, id: &str) {
    let run_id = engine.fixture.find(id).await.unwrap().run_id.unwrap();
    let params = json!({ "sessionId": id, "runId": run_id, "requestId": "hold",
        "decision": "allow" });
    engine
        .command(SessionsApprove::NAME, "approve", params)
        .await
        .unwrap();
}

fn submitted(engine: &Engine) -> Vec<String> {
    submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect()
}

fn from_desktop(id: &str) -> CommandContext {
    CommandContext {
        client: Some(ClientInfo {
            id: ClientId("desktop".into()),
            kind: ClientKind::Desktop,
            name: "Desktop".into(),
            app: Some(AppId::MINICODE),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        }),
        ..super::ctx(id)
    }
}

#[tokio::test]
async fn a_settle_whose_queue_sends_next_hands_the_banner_over() {
    let mut script = held_turn(Vec::new());
    script.extend([submit(), completed()]);
    let (engine, settles) = engine(script).await;
    let id = first_with_one_queued(&engine).await;
    approve(&engine, &id).await;
    engine
        .until(&id, "the queued turn settles", |value| {
            idle(value) && value.session.queued_messages.is_empty() && submitted(&engine).len() == 2
        })
        .await;
    assert_eq!(settles.seen(), [true, false]);
    engine.stop().await;
}

#[tokio::test]
async fn a_steer_left_undelivered_at_the_turn_end_hands_the_banner_over() {
    let mut script = held_turn(Vec::new());
    script.extend([submit(), completed()]);
    let (engine, settles) = engine_with(ScriptedHarness::new(script).with_safe_input()).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    run::<SessionsQueue>(
        &engine,
        "steer",
        &id,
        json!({ "text": "Steer", "followUp": "steer" }),
    )
    .await
    .unwrap();
    let phase = format!(
        "SELECT json_extract(body, '$.queuedDeliveries[0].phase') FROM sessions WHERE id='{id}'"
    );
    assert_eq!(
        engine.fixture.rows(&phase).await,
        [[Some("waiting".to_owned())]]
    );
    approve(&engine, &id).await;
    engine
        .until(&id, "the steer's turn settles", |value| {
            idle(value) && value.session.queued_messages.is_empty() && submitted(&engine).len() == 2
        })
        .await;
    assert_eq!(submitted(&engine), ["First", "Steer"]);
    assert_eq!(settles.seen(), [true, false]);
    engine.stop().await;
}

#[tokio::test]
async fn a_paused_queue_leaves_the_banner_to_the_settle() {
    let (engine, settles) = engine(vec![
        submit(),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        submit(),
        completed(),
    ])
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let running = engine
        .until(&id, "the turn runs", |value| value.run_id.is_some())
        .await;
    run::<SessionsQueue>(
        &engine,
        "one",
        &id,
        json!({ "text": "One", "followUp": "queue" }),
    )
    .await
    .unwrap();
    let cancel = json!({ "runId": running.run_id.unwrap() });
    run::<SessionsCancel>(&engine, "stop", &id, cancel)
        .await
        .unwrap();
    engine
        .until(&id, "the stop pauses the queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    engine.send(&id, "next", "Next").await.unwrap();
    let done = engine
        .until(&id, "the next turn settles", |value| {
            idle(value) && submitted(&engine).len() == 2
        })
        .await;
    assert_eq!(done.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(submitted(&engine), ["First", "Next"]);
    assert_eq!(settles.seen().last(), Some(&false));
    engine.stop().await;
}

#[tokio::test]
async fn a_usage_limit_leaves_the_banner_to_the_settle() {
    let limited = ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
        resets_at: None,
        window: None,
    }));
    let (engine, settles) = engine(held_turn(vec![limited])).await;
    let id = first_with_one_queued(&engine).await;
    approve(&engine, &id).await;
    let done = engine
        .until(&id, "the limited turn settles", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(done.session.queued_messages.len(), 1);
    assert_eq!(submitted(&engine), ["First"]);
    assert_eq!(settles.seen(), [false]);
    engine.stop().await;
}

#[tokio::test]
async fn a_held_head_deleted_before_it_goes_leaves_the_banner_to_the_settle() {
    let (engine, settles) = engine(held_turn(Vec::new())).await;
    let id = first_with_one_queued(&engine).await;
    let head = || json!({ "sessionId": id, "queueId": "one" });
    let core = engine.core();
    core.command(SessionsQueueHold::NAME, head(), from_desktop("hold"))
        .await
        .unwrap();
    approve(&engine, &id).await;
    engine.until(&id, "the turn settles", idle).await;
    core.command(SessionsQueueRemove::NAME, head(), from_desktop("remove"))
        .await
        .unwrap();
    let done = engine.fixture.find(&id).await.unwrap();
    assert!(done.session.queued_messages.is_empty());
    assert_eq!(submitted(&engine), ["First"]);
    assert_eq!(settles.seen(), [false]);
    engine.stop().await;
}
