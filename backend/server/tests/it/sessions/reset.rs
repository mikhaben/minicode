use minicode_harness::api::Admission;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Block, HostSession, NoticeKind, SessionStatus, SessionsEditLastTurn, SessionsReset,
    SessionsSend,
};
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, completed, opens, submits};

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn idle_with(turns: usize) -> impl Fn(&HostSession) -> bool {
    move |value| {
        value.status == SessionStatus::Idle
            && value
                .session
                .blocks
                .iter()
                .filter(|block| matches!(&***block, Block::User(user) if user.started_at.is_some()))
                .count()
                == turns
            && !value.session.busy
    }
}

async fn reset(engine: &Engine, id: &str, session: &str) -> Result<(), BackendError> {
    engine
        .command(SessionsReset::NAME, id, json!({ "sessionId": session }))
        .await
        .map(|_| ())
}

fn resets(value: &HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| {
            matches!(&***block, Block::System(system) if system.notice == Some(NoticeKind::Reset))
        })
        .count()
}

#[tokio::test]
async fn a_reset_forgets_for_continuation_and_keeps_the_transcript() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle_with(1)).await;
    engine.send(&id, "second", "Second").await.unwrap();
    let before = engine.until(&id, "the second turn", idle_with(2)).await;
    assert!(before.session.provider_session_id.is_some());

    reset(&engine, "reset", &id).await.unwrap();
    let after = engine.fixture.find(&id).await.unwrap();
    assert_eq!(after.session.provider_session_id, None);
    assert_eq!(after.session.provider_transcript, None);
    assert_eq!(after.session.handoff, None);
    assert_eq!(resets(&after), 1);
    assert_eq!(after.session.blocks.len(), before.session.blocks.len() + 1);
    assert!(after.revision > before.revision);

    engine.send(&id, "third", "Third").await.unwrap();
    let done = engine
        .until(&id, "the turn after the reset", idle_with(3))
        .await;
    let calls = engine.harness.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1].resume, None);
    assert_eq!(
        submits(&calls).last().map(|input| input.text.as_str()),
        Some("Third")
    );
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

#[tokio::test]
async fn a_reset_right_after_a_turn_retires_the_warm_process() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle_with(1)).await;
    reset(&engine, "reset", &id).await.unwrap();
    engine
        .calls_until("the old process closes", |calls| {
            calls
                .iter()
                .any(|call| matches!(call, Call::Close { session: 0 }))
        })
        .await;
    let calls = engine.harness.calls();
    assert!(
        !calls.iter().any(|call| matches!(call, Call::Park { .. })),
        "the reset parked the process, whose receipt would bind its conversation again"
    );
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .provider_session_id,
        None
    );
    engine.send(&id, "second", "Second").await.unwrap();
    engine.until(&id, "the next turn", idle_with(2)).await;
    let calls = engine.harness.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1].resume, None);
    engine.stop().await;
}

fn busy_with(error: BackendError, what: &str) {
    assert_eq!(error.code, ErrorCode::Busy, "{error:?}");
    assert_eq!(error.reason.as_deref(), Some("session_busy"));
    assert!(error.message.contains(what), "{}", error.message);
}

#[tokio::test]
async fn a_busy_session_refuses_naming_what_it_waits_for() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Wait(gate.clone()),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    busy_with(
        reset(&engine, "reset-running", &id).await.unwrap_err(),
        "a running turn",
    );
    gate.release();
    engine.until(&id, "the first turn", idle_with(1)).await;

    engine
        .command(
            SessionsSend::NAME,
            "held",
            json!({ "sessionId": id, "text": "Later", "undoMs": 10_000 }),
        )
        .await
        .unwrap();
    busy_with(
        reset(&engine, "reset-sending", &id).await.unwrap_err(),
        "a send in its undo window",
    );
    assert_eq!(resets(&engine.fixture.find(&id).await.unwrap()), 0);
    engine.stop().await;
}

#[tokio::test]
async fn a_reset_replays_its_receipt() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle_with(1)).await;
    let first = engine
        .command(SessionsReset::NAME, "reset", json!({ "sessionId": id }))
        .await
        .unwrap();
    let again = engine
        .command(SessionsReset::NAME, "reset", json!({ "sessionId": id }))
        .await
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(resets(&engine.fixture.find(&id).await.unwrap()), 1);
    engine.stop().await;
}

#[tokio::test]
async fn edit_last_turn_never_crosses_the_boundary() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle_with(1)).await;
    reset(&engine, "reset", &id).await.unwrap();
    let refused = engine
        .command(
            SessionsEditLastTurn::NAME,
            "edit",
            json!({ "sessionId": id, "text": "First, edited" }),
        )
        .await
        .unwrap_err();
    assert_ne!(refused.code, ErrorCode::Internal, "{refused:?}");
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(resets(&value), 1);
    assert!(
        value
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.text == "First"))
    );
    engine.stop().await;
}
