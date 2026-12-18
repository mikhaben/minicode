use std::time::Duration;

use minicode_harness::admission::{RotationOutcome, RotationRequest};
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::{Clock, ManualClock};
use minicode_protocol::sessions::{Block, SessionStatus, SessionsUsageLimitUpdate};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_testkit::{Call, Gate, ScriptStep};

use crate::sessions::scripts::{claude_fake, prepared, rotation_request, text};
use crate::sessions::{Engine, Fixture, Wiring, completed, opens, run, submits};

const CONTINUE: &str = "Continue from where you left off.";
const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn stoppable() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        text("streaming"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}

fn continued() -> Vec<ScriptStep> {
    vec![ScriptStep::Submit(Admission::Accepted), completed()]
}

async fn streaming(engine: &Engine, id: &str, command: &str) {
    engine.send(id, command, "Original").await.unwrap();
    engine
        .until(id, "streaming", |value| {
            value
                .session
                .blocks
                .iter()
                .any(|block| matches!(&**block, Block::Assistant(a) if a.text == "streaming"))
        })
        .await;
}

fn sent(engine: &Engine) -> Vec<String> {
    submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect()
}

async fn stopped(engine: &Engine) -> (String, RotationRequest) {
    let id = engine.create("create").await;
    streaming(engine, &id, "original").await;
    let req = rotation_request(vec![id.clone()]);
    prepared(engine, &req).await;
    (id, req)
}

#[tokio::test]
async fn no_switch_resumes_a_stopped_turn_once_on_the_same_conversation() {
    let engine = Engine::start(claude_fake(continued()).then(stoppable())).await;
    let (id, req) = stopped(&engine).await;
    let native = engine
        .fixture
        .find(&id)
        .await
        .unwrap()
        .session
        .provider_session_id
        .unwrap();
    let progress = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(progress.blockers.is_empty(), "{:?}", progress.blockers);
    engine
        .until(&id, "the continue ran", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user) if user.text == CONTINUE
                        && user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some()))
                })
        })
        .await;
    let done = engine
        .core()
        .finish_rotation(req, RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(done.ready);
    assert!(done.blockers.is_empty(), "{:?}", done.blockers);
    assert_eq!(sent(&engine), ["Original", CONTINUE]);
    let calls = engine.harness.calls();
    let resumed = opens(&calls)[1].resume.as_ref().expect("resumes").0.clone();
    assert_eq!(resumed, native);
    engine.stop().await;
}

#[tokio::test]
async fn a_no_switch_while_the_process_closes_resumes_once_it_is_gone() {
    let settle = Gate::default();
    let engine = Engine::start(claude_fake(continued()).then(vec![
        ScriptStep::Submit(Admission::Accepted),
        text("streaming"),
        ScriptStep::Interrupt,
        ScriptStep::Wait(settle.clone()),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]))
    .await;
    let id = engine.create("create").await;
    streaming(&engine, &id, "original").await;
    let req = rotation_request(vec![id.clone()]);
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    engine
        .calls_until("the stop reached the harness", |calls| {
            calls
                .iter()
                .any(|call| matches!(call, Call::Interrupt { .. }))
        })
        .await;
    let early = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(!early.ready, "the turn is still stopping");
    assert_eq!(sent(&engine), ["Original"]);
    settle.release();
    engine
        .until(&id, "the stop settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let resume = async {
        let mut changes = engine.core().rotation_changes();
        while sent(&engine).len() < 2 {
            engine
                .core()
                .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
                .await
                .unwrap();
            if sent(&engine).len() < 2 {
                changes.changed().await.unwrap();
            }
        }
    };
    tokio::time::timeout(crate::support::test_module::WAIT, resume)
        .await
        .expect("the turn never resumed once its process was gone");
    assert_eq!(sent(&engine), ["Original", CONTINUE]);
    engine.stop().await;
}

#[tokio::test]
async fn no_switch_spaces_two_members_and_holds_no_admission_after() {
    let harness = claude_fake(continued()).then(stoppable()).then(stoppable());
    let clock = ManualClock::new(1_800_000_000_000);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let a = engine.create("create-a").await;
    let b = engine.create("create-b").await;
    streaming(&engine, &a, "send-a").await;
    streaming(&engine, &b, "send-b").await;
    let mut req = rotation_request(vec![a.clone(), b.clone()]);
    req.session_ids.sort();
    prepared(&engine, &req).await;
    tokio::time::pause();
    let keep = tokio_util::sync::CancellationToken::new();
    let running = keep.clone();
    let keeper = tokio::spawn(async move {
        while !running.is_cancelled() {
            tokio::task::yield_now().await;
        }
    });
    let first = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(!first.ready);
    assert!(first.next_resume_at.is_some(), "the second member waits");
    tokio::time::advance(Duration::from_secs(9)).await;
    clock.set_ms(1_800_000_009_000);
    let early = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(early.next_resume_at.is_some());
    tokio::time::advance(Duration::from_secs(1)).await;
    clock.set_ms(1_800_000_010_000);
    engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    keep.cancel();
    keeper.await.unwrap();
    tokio::time::resume();
    for id in [&a, &b] {
        engine
            .until(id, "its continue ran", |value| {
                value.status == SessionStatus::Idle
                    && value.session.blocks.iter().any(|block| {
                        matches!(&**block, Block::User(user) if user.text == CONTINUE
                            && user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some()))
                    })
            })
            .await;
    }
    let done = engine
        .core()
        .finish_rotation(req, RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(done.ready);
    assert_eq!(sent(&engine), ["Original", "Original", CONTINUE, CONTINUE]);
    let fresh = engine.create("create-fresh").await;
    engine
        .send(&fresh, "send-fresh", "After the rotation")
        .await
        .expect("no admission stays held");
    engine.stop().await;
}

#[tokio::test]
async fn no_switch_leaves_an_idle_limited_member_to_its_reset_resume() {
    let start = 1_800_000_000_000;
    let resets_at = start + 60_000;
    let clock = ManualClock::new(start);
    let engine = Engine::wired(
        Fixture::new().await,
        claude_fake(continued()).then(vec![
            ScriptStep::Submit(Admission::Accepted),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
                resets_at: Some(resets_at),
                window: None,
            })),
            completed(),
        ]),
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Original").await.unwrap();
    engine
        .until(&id, "the limit", |value| {
            value.status == SessionStatus::Idle && value.session.usage_limit.is_some()
        })
        .await;
    run::<SessionsUsageLimitUpdate>(
        &engine,
        "arm",
        &id,
        serde_json::json!({"resumeAtReset": true}),
    )
    .await
    .unwrap();
    let req = rotation_request(vec![id.clone()]);
    prepared(&engine, &req).await;
    let progress = engine
        .core()
        .finish_rotation(req, RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(progress.ready);
    assert!(progress.blockers.is_empty(), "{:?}", progress.blockers);
    assert_eq!(sent(&engine), ["Original"], "no send before the reset");
    assert!(engine.core().rotation_pending().await.unwrap().is_empty());
    tokio::time::pause();
    clock.set_ms(resets_at + 60_000);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    engine.core().rotation_pending().await.unwrap();
    tokio::time::resume();
    engine
        .until(&id, "the reset resume ran", |value| {
            value.status == SessionStatus::Idle && value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(sent(&engine), ["Original", CONTINUE]);
    engine.stop().await;
}

#[tokio::test]
async fn superseded_and_unknown_send_nothing_and_stay_refused() {
    for outcome in [RotationOutcome::Superseded, RotationOutcome::Unknown] {
        let engine = Engine::start(claude_fake(continued()).then(stoppable())).await;
        let (_, req) = stopped(&engine).await;
        engine
            .core()
            .finish_rotation(req.clone(), outcome)
            .await
            .unwrap();
        assert_eq!(sent(&engine), ["Original"], "{outcome:?}");
        let refused = engine.core().prepare_rotation(req).await.unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("rotation_superseded"));
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_refused_continue_is_retried_by_the_next_finish() {
    let engine = Engine::start(claude_fake(continued()).then(stoppable())).await;
    let (id, req) = stopped(&engine).await;
    engine.fence.reserve(BUILD).await.unwrap();
    let refused = engine
        .core()
        .finish_rotation(req.clone(), RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(!refused.ready, "the wait owns the retry");
    assert!(refused.blockers.is_empty(), "{:?}", refused.blockers);
    assert_eq!(sent(&engine), ["Original"]);
    engine.fence.release().await.unwrap();
    engine
        .core()
        .finish_rotation(req, RotationOutcome::NotSwitched)
        .await
        .unwrap();
    engine
        .until(&id, "the continue ran", |value| {
            value.status == SessionStatus::Idle
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::User(user) if user.text == CONTINUE))
        })
        .await;
    assert_eq!(sent(&engine), ["Original", CONTINUE]);
    engine.stop().await;
}

#[tokio::test]
async fn no_switch_at_boot_sends_nothing_for_a_member_never_stopped() {
    let gate = Gate::default();
    let engine = Engine::start(claude_fake(vec![
        ScriptStep::Submit(Admission::Accepted),
        text("streaming"),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolStarted {
            call_id: "running".into(),
            title: "running".into(),
            kind: Some("execute".into()),
            status: Some("in_progress".into()),
            background: false,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        })),
        ScriptStep::Wait(gate.clone()),
    ]))
    .await;
    let id = engine.create("create").await;
    streaming(&engine, &id, "original").await;
    engine
        .until(&id, "tool", |value| {
            value
                .session
                .blocks
                .iter()
                .any(|block| matches!(&**block, Block::Tool(_)))
        })
        .await;
    let req = rotation_request(vec![id]);
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    let fixture = engine.stop().await;
    gate.release();
    let recovered = Engine::boot(fixture, claude_fake(continued()), Clock::system()).await;
    recovered
        .core()
        .finish_rotation(req, RotationOutcome::NotSwitched)
        .await
        .unwrap();
    assert!(sent(&recovered).is_empty());
    assert!(
        recovered
            .core()
            .rotation_pending()
            .await
            .unwrap()
            .is_empty()
    );
    recovered.stop().await;
}
