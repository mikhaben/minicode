use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal};
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{
    Block, HostSession, SessionsUsageLimitUpdate, UsageLimit, Wake, WakeReason,
};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::UsageResets;
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Wiring, completed, run, submits};
use crate::flow::idle;

const CONTINUE: &str = "Continue from where you left off.";

const START: i64 = 1_800_000_000_000;
const RESETS: i64 = START + 600_000;
const DUE: i64 = RESETS + 60_000;
const LATER: i64 = RESETS + 5 * 60 * 60_000;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn limited(resets_at: Option<i64>) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
        resets_at,
        window: None,
    }))
}

fn harness(resets_at: Option<i64>) -> ScriptedHarness {
    ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(resets_at),
        completed(),
        submit(),
        completed(),
    ])
}

async fn boot(harness: ScriptedHarness, clock: &ManualClock, wiring: Wiring) -> Engine {
    Engine::wired(Fixture::new().await, harness, clock.clock(), wiring).await
}

async fn limited_session(engine: &Engine) -> String {
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    id
}

async fn update(engine: &Engine, command: &str, id: &str, params: serde_json::Value) {
    run::<SessionsUsageLimitUpdate>(engine, command, id, params)
        .await
        .unwrap();
}

async fn through_the_core(engine: &Engine) {
    let params = json!({ "sessionId": "no-such-session", "resumeAtReset": true });
    let refused = engine
        .command(SessionsUsageLimitUpdate::NAME, "barrier", params)
        .await;
    assert!(refused.is_err());
}

async fn freeze(engine: &Engine) {
    through_the_core(engine).await;
    tokio::time::pause();
}

async fn fire_at(engine: &Engine, clock: &ManualClock, now: i64) {
    clock.set_ms(now);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    through_the_core(engine).await;
}

fn users(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.draft => Some(user.text.clone()),
            _ => None,
        })
        .collect()
}

async fn sent(engine: &Engine, id: &str) -> Vec<String> {
    users(&engine.fixture.find(id).await.unwrap())
}

fn submitted(engine: &Engine) -> Vec<String> {
    submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect()
}

async fn continued(engine: &Engine, id: &str) {
    let mut events = engine.events();
    let done = async || {
        let value = engine.fixture.find(id).await.unwrap();
        idle(&value) && submitted(engine).iter().any(|text| text == CONTINUE)
    };
    if done().await {
        return;
    }
    let revision = engine.fixture.find(id).await.unwrap().revision;
    super::saved_at(&mut events, id, revision, done).await;
}

#[tokio::test]
async fn continues_once_at_the_reset_plus_the_grace() {
    let clock = ManualClock::new(START);
    let engine = boot(harness(Some(RESETS)), &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    freeze(&engine).await;

    fire_at(&engine, &clock, DUE - 1).await;
    assert_eq!(sent(&engine, &id).await, ["First"], "continued early");
    fire_at(&engine, &clock, DUE).await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(users(&value), ["First", CONTINUE]);
    assert_eq!(value.session.usage_limit, None);
    continued(&engine, &id).await;

    fire_at(&engine, &clock, DUE + 10 * 60_000).await;
    fire_at(&engine, &clock, DUE + 20 * 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First", CONTINUE]);
    assert_eq!(submitted(&engine), ["First", CONTINUE]);
    engine.stop().await;
}

enum Cancel {
    FlagOff,
    Dismiss,
    Archive,
    NewTurn,
    Delete,
}

async fn cancelled(cancel: Cancel) {
    let clock = ManualClock::new(START);
    let engine = boot(harness(Some(RESETS)), &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    let session = SessionId(id.clone());
    let mut expected = vec!["First"];
    match cancel {
        Cancel::FlagOff => update(&engine, "off", &id, json!({ "resumeAtReset": false })).await,
        Cancel::Dismiss => update(&engine, "dismiss", &id, json!({ "dismiss": true })).await,
        Cancel::Archive => {
            let patch = SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            };
            engine
                .core()
                .update_session(AppId::MINICODE, &session, patch)
                .await
                .unwrap();
        }
        Cancel::NewTurn => {
            engine.send(&id, "next", "Next").await.unwrap();
            engine
                .until(&id, "the next turn", |value| {
                    idle(value) && users(value).len() == 2
                })
                .await;
            expected.push("Next");
        }
        Cancel::Delete => engine.core().delete_session(&session).await.unwrap(),
    }
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE).await;
    fire_at(&engine, &clock, DUE + 60_000).await;
    match engine.fixture.find(&id).await {
        Some(value) => assert_eq!(users(&value), expected),
        None => assert!(matches!(cancel, Cancel::Delete)),
    }
    assert_eq!(submitted(&engine), expected);
    engine.stop().await;
}

#[tokio::test]
async fn turning_the_flag_off_cancels_it() {
    cancelled(Cancel::FlagOff).await;
}

#[tokio::test]
async fn dismissing_the_limit_cancels_it() {
    cancelled(Cancel::Dismiss).await;
}

#[tokio::test]
async fn archiving_the_session_cancels_it() {
    cancelled(Cancel::Archive).await;
}

#[tokio::test]
async fn a_new_turn_cancels_it() {
    cancelled(Cancel::NewTurn).await;
}

#[tokio::test]
async fn deleting_the_session_cancels_it() {
    cancelled(Cancel::Delete).await;
}

async fn armed_again_by_a_turn_that_hits(next_resets: i64) {
    let clock = ManualClock::new(START);
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(Some(next_resets)),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = boot(scripted, &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    engine.send(&id, "next", "Next").await.unwrap();
    let value = engine
        .until(&id, "the second limit", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(next_resets),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    freeze(&engine).await;
    let next_due = next_resets + 60_000;
    fire_at(&engine, &clock, next_due - 1).await;
    assert_eq!(
        sent(&engine, &id).await,
        ["First", "Next"],
        "continued early"
    );
    fire_at(&engine, &clock, next_due).await;
    continued(&engine, &id).await;
    fire_at(&engine, &clock, next_due + 10 * 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First", "Next", CONTINUE]);
    assert_eq!(submitted(&engine), ["First", "Next", CONTINUE]);
    engine.stop().await;
}

#[tokio::test]
async fn a_turn_that_hits_the_same_limit_again_stays_armed() {
    armed_again_by_a_turn_that_hits(RESETS).await;
}

#[tokio::test]
async fn a_turn_that_hits_a_later_limit_is_armed_for_its_reset() {
    armed_again_by_a_turn_that_hits(RESETS + 5 * 60 * 60_000).await;
}

#[tokio::test]
async fn turning_it_off_while_the_next_turn_runs_leaves_its_limit_unarmed() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        ScriptStep::Wait(gate.clone()),
        limited(Some(RESETS + 60_000)),
        completed(),
    ]);
    let engine = boot(scripted, &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    engine.send(&id, "next", "Next").await.unwrap();
    engine
        .until(&id, "the next turn runs", |value| {
            !idle(value) && users(value).len() == 2
        })
        .await;
    update(&engine, "off", &id, json!({ "resumeAtReset": false })).await;
    gate.release();
    let value = engine
        .until(&id, "the second limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(!value.session.usage_limit.unwrap().resume_at_reset);
    engine.stop().await;
}

#[tokio::test]
async fn a_restart_before_the_reset_still_continues() {
    let clock = ManualClock::new(START);
    let engine = boot(harness(Some(RESETS)), &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    let fixture = engine.stop().await;

    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::wired(fixture, harness, clock.clock(), Wiring::default()).await;
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE - 1).await;
    assert_eq!(sent(&engine, &id).await, ["First"], "continued early");
    fire_at(&engine, &clock, DUE).await;
    assert_eq!(sent(&engine, &id).await, ["First", CONTINUE]);
    continued(&engine, &id).await;
    assert_eq!(submitted(&engine), [CONTINUE]);
    engine.stop().await;
}

#[tokio::test]
async fn a_turn_without_quota_reopens_beside_a_later_quota() {
    let clock = ManualClock::new(START);
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        completed(),
        submit(),
        limited(Some(RESETS)),
        completed(),
    ]);
    let engine = boot(scripted, &clock, Wiring::default()).await;
    let id = engine.create("create").await;
    engine.send(&id, "old", "Old turn").await.unwrap();
    let before = engine.until(&id, "old turn settled", idle).await;
    let old_run = before.run_id.unwrap();
    engine.send(&id, "limited", "Later turn").await.unwrap();
    let before = engine
        .until(&id, "later turn settled with a limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let limited_run = before.run_id.unwrap();
    let fixture = engine.stop().await;
    let engine = Engine::wired(
        fixture,
        ScriptedHarness::new(Vec::new()),
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let value = engine.fixture.find(&id).await.unwrap();
    let turns = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [old, later] = turns.as_slice() else {
        panic!("expected both turns after reopening");
    };
    assert_eq!(old.run_id, old_run);
    assert_eq!(old.quota, None);
    assert_eq!(later.run_id, limited_run);
    assert_eq!(
        later.quota.as_ref().and_then(|quota| quota.resets_at),
        Some(RESETS)
    );
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            ..UsageLimit::default()
        })
    );
    engine.stop().await;
}

#[derive(Default)]
struct Usage {
    resets_at: Option<i64>,
    asked: Mutex<Vec<(AccountProvider, String)>>,
    answers_after: Option<Gate>,
}

impl UsageResets for Usage {
    fn exhausted_reset(
        &self,
        provider: AccountProvider,
        place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((provider, place));
        Box::pin(async move {
            if let Some(gate) = &self.answers_after {
                gate.released().await;
            }
            self.resets_at
        })
    }
}

#[tokio::test]
async fn a_missing_reset_time_is_read_from_the_account_usage() {
    let clock = ManualClock::new(START);
    let usage = Arc::new(Usage {
        resets_at: Some(RESETS),
        ..Usage::default()
    });
    let scripted = harness(None);
    let wiring = Wiring {
        usage: Some(Arc::clone(&usage) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = boot(scripted.with_account_provider("claude"), &clock, wiring).await;
    let id = limited_session(&engine).await;
    let value = engine
        .until(&id, "the looked-up reset", |value| {
            value
                .session
                .usage_limit
                .as_ref()
                .is_some_and(|limit| limit.resets_at.is_some())
        })
        .await;
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            resume_at_reset: false,
            rotation_error: None,
            account_block: None,
        })
    );
    let first = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref(),
            _ => None,
        });
    let quota = first
        .and_then(|turn| turn.quota.clone())
        .expect("recorded quota");
    assert_eq!(quota.resets_at, None);
    assert_eq!(quota.resume_at_reset, Some(false));
    let asked = usage
        .asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(asked, [(AccountProvider::Claude, "default".to_owned())]);
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE).await;
    assert_eq!(sent(&engine, &id).await, ["First", CONTINUE]);
    continued(&engine, &id).await;
    engine.stop().await;
}

async fn carried_unknown_reset(answer: Option<i64>) -> (Engine, ManualClock, String) {
    let clock = ManualClock::new(START);
    let usage = Arc::new(Usage {
        resets_at: answer,
        ..Usage::default()
    });
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(None),
        completed(),
        submit(),
        completed(),
    ]);
    let wiring = Wiring {
        usage: Some(usage as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = boot(scripted.with_account_provider("claude"), &clock, wiring).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    engine.send(&id, "next", "Next").await.unwrap();
    (engine, clock, id)
}

fn second_limit(value: &HostSession, done: impl Fn(&UsageLimit) -> bool) -> bool {
    idle(value) && users(value).len() == 2 && value.session.usage_limit.as_ref().is_some_and(done)
}

#[tokio::test]
async fn a_carried_limit_without_a_reset_stays_armed_and_continues_at_the_looked_up_reset() {
    let (engine, clock, id) = carried_unknown_reset(Some(LATER)).await;
    let value = engine
        .until(&id, "the looked-up reset", |value| {
            second_limit(value, |limit| limit.resets_at.is_some())
        })
        .await;
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(LATER),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    freeze(&engine).await;
    fire_at(&engine, &clock, LATER + 60_000 - 1).await;
    assert_eq!(
        sent(&engine, &id).await,
        ["First", "Next"],
        "continued early"
    );
    fire_at(&engine, &clock, LATER + 60_000).await;
    continued(&engine, &id).await;
    fire_at(&engine, &clock, LATER + 20 * 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First", "Next", CONTINUE]);
    assert_eq!(submitted(&engine), ["First", "Next", CONTINUE]);
    engine.stop().await;
}

async fn ends_disarmed(answer: Option<i64>) {
    let (engine, clock, id) = carried_unknown_reset(answer).await;
    let value = engine
        .until(&id, "the carried arm ends", |value| {
            second_limit(value, |limit| !limit.resume_at_reset)
        })
        .await;
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: answer,
            resume_at_reset: false,
            rotation_error: None,
            account_block: None,
        })
    );
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE).await;
    fire_at(&engine, &clock, LATER + 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First", "Next"]);
    assert_eq!(submitted(&engine), ["First", "Next"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_carried_limit_whose_looked_up_reset_has_passed_ends_disarmed() {
    ends_disarmed(Some(START - 60_000)).await;
}

#[tokio::test]
async fn a_carried_limit_whose_reset_cannot_be_looked_up_ends_disarmed() {
    ends_disarmed(None).await;
}

#[tokio::test]
async fn a_fallback_continue_that_hits_a_limit_is_armed_for_its_reset() {
    use minicode_protocol::settings::FallbackModel;

    let clock = ManualClock::new(START);
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(Some(LATER)),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = boot(scripted, &clock, Wiring::default()).await;
    let id = engine.create("create").await;
    let models = ["claude:haiku-5-5", "claude:sonnet-5"]
        .into_iter()
        .map(|model| FallbackModel {
            harness: minicode_protocol::HarnessId::new("claude"),
            model: model.to_owned(),
            model_settings: Default::default(),
        })
        .collect();
    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(id.clone()),
            SessionPatch {
                fallback_models: Some(Some(models)),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the fallback's limit", |value| {
            idle(value) && users(value).len() == 2 && value.session.usage_limit.is_some()
        })
        .await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    engine.send(&id, "next", "Next").await.unwrap();
    let value = engine
        .until(&id, "the second fallback's limit", |value| {
            idle(value) && users(value).len() == 4 && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(value.session.model, "claude:sonnet-5");
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(LATER),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    let original = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.text == "Next" => user.turn.as_ref(),
            _ => None,
        })
        .unwrap();
    let quota = original
        .quota
        .clone()
        .expect("quota on the turn that switched models");
    assert_eq!(quota.resets_at, Some(RESETS));
    assert_eq!(quota.resume_at_reset, Some(true));
    assert!(original.fallback.is_some());
    freeze(&engine).await;
    fire_at(&engine, &clock, LATER + 60_000).await;
    let mut events = engine.events();
    let done = async || {
        let value = engine.fixture.find(&id).await.unwrap();
        idle(&value) && users(&value).len() == 5
    };
    if !done().await {
        let revision = engine.fixture.find(&id).await.unwrap().revision;
        super::saved_at(&mut events, &id, revision, done).await;
    }
    assert_eq!(
        sent(&engine, &id).await,
        ["First", CONTINUE, "Next", CONTINUE, CONTINUE]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_continuation_that_hits_a_later_limit_is_armed_for_that_reset() {
    let clock = ManualClock::new(START);
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(Some(LATER)),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = boot(scripted, &clock, Wiring::default()).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE).await;
    continued(&engine, &id).await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(LATER),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    fire_at(&engine, &clock, LATER + 60_000 - 1).await;
    assert_eq!(submitted(&engine), ["First", CONTINUE], "continued early");
    fire_at(&engine, &clock, LATER + 60_000).await;
    fire_at(&engine, &clock, LATER + 20 * 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First", CONTINUE, CONTINUE]);
    assert_eq!(submitted(&engine), ["First", CONTINUE, CONTINUE]);
    engine.stop().await;
}

fn claude_usage(scripted: ScriptedHarness, usage: &Arc<Usage>) -> (ScriptedHarness, Wiring) {
    let wiring = Wiring {
        usage: Some(Arc::clone(usage) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    (scripted.with_account_provider("claude"), wiring)
}

fn woke() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnStarted {
        wake: Wake {
            reason: WakeReason::Background,
            summary: None,
        },
    })
}

#[tokio::test]
async fn a_wake_before_the_lookup_still_disarms_a_carried_limit_whose_reset_has_passed() {
    let clock = ManualClock::new(START);
    let (wake_gate, answer_gate) = (Gate::default(), Gate::default());
    let usage = Arc::new(Usage {
        resets_at: Some(START - 60_000),
        answers_after: Some(answer_gate.clone()),
        ..Usage::default()
    });
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(None),
        completed(),
        ScriptStep::Wait(wake_gate.clone()),
        woke(),
        completed(),
        submit(),
        completed(),
    ]);
    let (scripted, wiring) = claude_usage(scripted, &usage);
    let engine = boot(scripted, &clock, wiring).await;
    let id = limited_session(&engine).await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    engine.send(&id, "next", "Next").await.unwrap();
    engine
        .until(&id, "the carried limit", |value| {
            second_limit(value, |limit| limit.resume_at_reset)
        })
        .await;
    wake_gate.release();
    engine
        .until(&id, "the wake settles", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    answer_gate.release();
    let value = engine
        .until(&id, "the looked-up reset", |value| {
            value
                .session
                .usage_limit
                .as_ref()
                .is_some_and(|limit| limit.resets_at.is_some())
        })
        .await;
    assert!(!value.session.usage_limit.unwrap().resume_at_reset);
    freeze(&engine).await;
    fire_at(&engine, &clock, DUE).await;
    assert_eq!(submitted(&engine), ["First", "Next"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_failed_carried_lookup_leaves_the_reset_to_a_lookup_after_a_restart() {
    let (engine, clock, id) = carried_unknown_reset(None).await;
    engine
        .until(&id, "the carried arm ends", |value| {
            second_limit(value, |limit| !limit.resume_at_reset)
        })
        .await;
    let fixture = engine.stop().await;

    let usage = Arc::new(Usage {
        resets_at: Some(LATER),
        ..Usage::default()
    });
    let (scripted, wiring) =
        claude_usage(ScriptedHarness::new(vec![submit(), completed()]), &usage);
    let engine = Engine::wired(fixture, scripted, clock.clock(), wiring).await;
    update(&engine, "arm-again", &id, json!({ "resumeAtReset": true })).await;
    let value = engine
        .until(&id, "the looked-up reset", |value| {
            value
                .session
                .usage_limit
                .as_ref()
                .is_some_and(|limit| limit.resets_at.is_some())
        })
        .await;
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(LATER),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_arm_set_while_the_turn_runs_survives_a_failed_lookup() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let usage = Arc::new(Usage::default());
    let scripted = ScriptedHarness::new(vec![submit(), completed()]).then(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        limited(None),
        ScriptStep::Wait(gate.clone()),
        limited(None),
        completed(),
    ]);
    let (scripted, wiring) = claude_usage(scripted, &usage);
    let engine = boot(scripted, &clock, wiring).await;
    let id = limited_session(&engine).await;
    engine.send(&id, "next", "Next").await.unwrap();
    engine
        .until(&id, "the running turn's limit", |value| {
            !idle(value)
                && users(value).len() == 2
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resets_at.is_none())
        })
        .await;
    update(&engine, "arm", &id, json!({ "resumeAtReset": true })).await;
    gate.release();
    engine
        .until(&id, "the turn settles", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    while usage
        .asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..20 {
        through_the_core(&engine).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        value.session.usage_limit,
        Some(UsageLimit {
            resets_at: None,
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    engine.stop().await;
}
