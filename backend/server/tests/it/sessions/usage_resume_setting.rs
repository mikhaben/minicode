use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::{CommandId, ManualClock, SessionId};
use minicode_protocol::accounts::{AccountProvider, UsageFailureReason};
use minicode_protocol::sessions::{
    Block, HostSession, SessionsCancel, SessionsSend, SessionsUsageLimitUpdate, UsageLimit,
};
use minicode_protocol::settings::{FallbackModel, SettingChange};
use minicode_protocol::{AppId, HarnessId, Method};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::decide::CommandContext;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::{ActiveCapacity, UsageResets};
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::{Notify, watch};

use super::{Engine, Fixture, Wiring, completed, fields, run, submits};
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

fn blocked(reason: UsageFailureReason) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::AccountBlocked {
        reason,
    }))
}

async fn create_titled(engine: &Engine, id: &str, title: &str, app: AppId) -> String {
    let mut value = engine.fixture.session(id, vec![]);
    value.app = app;
    value.session.title = title.to_owned();
    engine
        .fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
    id.to_owned()
}

async fn set_auto_resume(engine: &Engine, on: bool) {
    engine
        .fixture
        .settings()
        .set(SettingChange::SessionsAutoResumeAtReset(on))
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

async fn fire_at(engine: &Engine, clock: &ManualClock, now: i64) {
    through_the_core(engine).await;
    tokio::time::pause();
    clock.set_ms(now);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    through_the_core(engine).await;
    tokio::time::resume();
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

async fn update(engine: &Engine, command: &str, id: &str, params: serde_json::Value) {
    run::<SessionsUsageLimitUpdate>(engine, command, id, params)
        .await
        .unwrap();
}

async fn continued(engine: &Engine, id: &str, expected_turns: usize) {
    let mut events = engine.events();
    let done = async || {
        let value = engine.fixture.find(id).await.unwrap();
        idle(&value) && users(&value).len() == expected_turns
    };
    if !done().await {
        let revision = engine.fixture.find(id).await.unwrap().revision;
        super::saved_at(&mut events, id, revision, done).await;
    }
}

struct LookupUsage {
    resets_at: Mutex<Option<i64>>,
    capacity: Mutex<Option<ActiveCapacity>>,
    asks: Mutex<usize>,
    asked: Notify,
    changes: watch::Sender<()>,
}

impl LookupUsage {
    fn new(resets_at: Option<i64>) -> Arc<Self> {
        let (changes, _) = watch::channel(());
        Arc::new(Self {
            resets_at: Mutex::new(resets_at),
            capacity: Mutex::default(),
            asks: Mutex::new(0),
            asked: Notify::new(),
            changes,
        })
    }

    fn pulse_refresh(&self) {
        self.changes.send_replace(());
    }

    async fn wait_asks(&self, at_least: usize) {
        loop {
            let notified = self.asked.notified();
            if *self.asks.lock().unwrap_or_else(PoisonError::into_inner) >= at_least {
                return;
            }
            notified.await;
        }
    }
}

impl UsageResets for LookupUsage {
    fn exhausted_reset(
        &self,
        _provider: AccountProvider,
        _place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        let resets_at = *self
            .resets_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Box::pin(async move { resets_at })
    }

    fn active_capacity(
        &self,
        _provider: AccountProvider,
        _place: String,
        _model: String,
    ) -> BoxFuture<'_, Option<ActiveCapacity>> {
        *self.asks.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.asked.notify_waiters();
        let capacity = self
            .capacity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move { capacity })
    }

    fn recovery_changes(&self) -> Option<watch::Receiver<()>> {
        Some(self.changes.subscribe())
    }
}

#[tokio::test]
async fn default_off_leaves_new_usage_limits_unarmed() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![submit(), limited(Some(RESETS)), completed()]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let id = create_titled(&engine, "create", "Default off", AppId::MINICODE).await;
    engine.send(&id, "send", "First").await.unwrap();
    let value = engine
        .until(&id, "limit settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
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
    fire_at(&engine, &clock, DUE + 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["First"]);
    engine.stop().await;
}

#[tokio::test]
async fn enabling_auto_resume_arms_new_minicode_main_and_child_limits_and_persists_across_restart()
{
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    set_auto_resume(&engine, true).await;

    let main_id = create_titled(&engine, "create-main", "Main", AppId::MINICODE).await;
    let mut child_session = engine.fixture.session("child-auto-resume", vec![]);
    child_session.session.title = "Child".to_owned();
    child_session.session.parent_session_id = Some(main_id.clone());
    engine
        .fixture
        .save(&child_session, None, fields(), SaveEvent::Changed)
        .await;

    engine
        .send(&main_id, "send-main", "Main work")
        .await
        .unwrap();
    engine
        .send("child-auto-resume", "send-child", "Child work")
        .await
        .unwrap();

    for id in [&main_id, &"child-auto-resume".to_owned()] {
        let value = engine
            .until(id, "auto-armed limit", |value| {
                idle(value)
                    && value
                        .session
                        .usage_limit
                        .as_ref()
                        .is_some_and(|limit| limit.resume_at_reset)
            })
            .await;
        assert_eq!(
            value.session.usage_limit,
            Some(UsageLimit {
                resets_at: Some(RESETS),
                resume_at_reset: true,
                rotation_error: None,
                account_block: None,
            })
        );
    }

    fire_at(&engine, &clock, DUE - 1).await;
    assert_eq!(sent(&engine, &main_id).await, ["Main work"]);
    assert_eq!(sent(&engine, "child-auto-resume").await, ["Child work"]);

    fire_at(&engine, &clock, DUE).await;
    continued(&engine, &main_id, 2).await;
    continued(&engine, "child-auto-resume", 2).await;
    assert_eq!(sent(&engine, &main_id).await, ["Main work", CONTINUE]);
    assert_eq!(
        sent(&engine, "child-auto-resume").await,
        ["Child work", CONTINUE]
    );

    let fixture = engine.stop().await;
    let restarted_harness = ScriptedHarness::new(vec![submit(), limited(Some(LATER)), completed()]);
    let restarted =
        Engine::wired(fixture, restarted_harness, clock.clock(), Wiring::default()).await;
    let after_restart = create_titled(
        &restarted,
        "create-after-restart",
        "Restarted",
        AppId::MINICODE,
    )
    .await;
    restarted
        .send(&after_restart, "send-after-restart", "After restart")
        .await
        .unwrap();
    let value = restarted
        .until(&after_restart, "persisted setting auto-arms", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(value.session.usage_limit.unwrap().resume_at_reset);
    restarted.stop().await;
}

#[tokio::test]
async fn enabling_mid_turn_arms_the_running_turns_next_usage_limit() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Wait(gate.clone()),
        limited(Some(RESETS)),
        completed(),
    ]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let id = create_titled(&engine, "create", "Mid turn", AppId::MINICODE).await;
    engine.send(&id, "send", "Mid turn").await.unwrap();
    engine
        .until(&id, "turn running", |value| !idle(value))
        .await;

    set_auto_resume(&engine, true).await;
    gate.release();

    let value = engine
        .until(&id, "limit armed after mid-turn toggle", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(value.session.usage_limit.unwrap().resume_at_reset);
    engine.stop().await;
}

#[tokio::test]
async fn toggling_auto_resume_does_not_edit_existing_holds_or_manual_schedules() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;

    let held_id = create_titled(&engine, "create-held", "Held", AppId::MINICODE).await;
    engine.send(&held_id, "send-held", "Held").await.unwrap();
    engine
        .until(&held_id, "held unarmed", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    let manual_id = create_titled(&engine, "create-manual", "Manual", AppId::MINICODE).await;
    engine
        .send(&manual_id, "send-manual", "Manual")
        .await
        .unwrap();
    engine
        .until(&manual_id, "manual limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    update(
        &engine,
        "arm-manual",
        &manual_id,
        json!({ "resumeAtReset": true }),
    )
    .await;

    set_auto_resume(&engine, true).await;
    through_the_core(&engine).await;
    assert!(
        !engine
            .fixture
            .find(&held_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .unwrap()
            .resume_at_reset
    );

    set_auto_resume(&engine, false).await;
    through_the_core(&engine).await;
    assert!(
        engine
            .fixture
            .find(&manual_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .unwrap()
            .resume_at_reset
    );

    fire_at(&engine, &clock, DUE).await;
    continued(&engine, &manual_id, 2).await;
    assert_eq!(sent(&engine, &manual_id).await, ["Manual", CONTINUE]);
    assert_eq!(sent(&engine, &held_id).await, ["Held"]);
    engine.stop().await;
}

#[tokio::test]
async fn owner_disarm_or_dismiss_sticks_across_refresh_and_restart_while_later_distinct_limit_arms()
{
    let clock = ManualClock::new(START);
    let usage = LookupUsage::new(None);
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&usage) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, harness, clock.clock(), wiring).await;
    set_auto_resume(&engine, true).await;

    let disarm_id = create_titled(&engine, "create-disarm", "Disarm", AppId::MINICODE).await;
    engine
        .send(&disarm_id, "send-1", "First turn")
        .await
        .unwrap();
    engine
        .until(&disarm_id, "auto-armed", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resume_at_reset)
        })
        .await;

    update(
        &engine,
        "owner-disarm",
        &disarm_id,
        json!({ "resumeAtReset": false }),
    )
    .await;
    usage.pulse_refresh();
    usage.wait_asks(1).await;
    through_the_core(&engine).await;
    assert!(
        !engine
            .fixture
            .find(&disarm_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .unwrap()
            .resume_at_reset
    );

    let dismiss_id = create_titled(&engine, "create-dismiss", "Dismiss", AppId::MINICODE).await;
    engine
        .send(&dismiss_id, "send-dismiss", "Dismissed turn")
        .await
        .unwrap();
    engine
        .until(&dismiss_id, "dismiss target auto-armed", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resume_at_reset)
        })
        .await;
    update(
        &engine,
        "owner-dismiss",
        &dismiss_id,
        json!({ "dismiss": true }),
    )
    .await;
    assert_eq!(
        engine
            .fixture
            .find(&dismiss_id)
            .await
            .unwrap()
            .session
            .usage_limit,
        None
    );

    let fixture = engine.stop().await;
    let restarted_harness = ScriptedHarness::new(vec![submit(), limited(Some(LATER)), completed()]);
    let restarted =
        Engine::wired(fixture, restarted_harness, clock.clock(), Wiring::default()).await;
    assert!(
        !restarted
            .fixture
            .find(&disarm_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .unwrap()
            .resume_at_reset
    );
    assert_eq!(
        restarted
            .fixture
            .find(&dismiss_id)
            .await
            .unwrap()
            .session
            .usage_limit,
        None
    );

    restarted
        .send(&disarm_id, "send-2", "Later distinct turn")
        .await
        .unwrap();
    let later = restarted
        .until(&disarm_id, "later distinct limit auto-arms", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resets_at == Some(LATER))
        })
        .await;
    assert!(later.session.usage_limit.unwrap().resume_at_reset);
    restarted.stop().await;
}

#[tokio::test]
async fn unknown_reset_lookup_arms_future_reset_and_disarms_past_or_missing_reset() {
    let clock = ManualClock::new(START);
    let future_usage = LookupUsage::new(Some(RESETS));
    let future_harness = ScriptedHarness::new(vec![
        submit(),
        limited(None),
        completed(),
        submit(),
        completed(),
    ])
    .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        future_harness,
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&future_usage) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    set_auto_resume(&engine, true).await;
    let id = create_titled(
        &engine,
        "create-future-lookup",
        "Future lookup",
        AppId::MINICODE,
    )
    .await;
    engine
        .send(&id, "send-future", "Lookup future")
        .await
        .unwrap();
    let value = engine
        .until(&id, "future reset looked up", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resets_at == Some(RESETS))
        })
        .await;
    assert!(value.session.usage_limit.unwrap().resume_at_reset);
    fire_at(&engine, &clock, DUE).await;
    continued(&engine, &id, 2).await;
    assert_eq!(sent(&engine, &id).await, ["Lookup future", CONTINUE]);
    engine.stop().await;

    for (label, found) in [("missing", None), ("past", Some(START - 1_000))] {
        let clock = ManualClock::new(START);
        let usage = LookupUsage::new(found);
        let harness = ScriptedHarness::new(vec![submit(), limited(None), completed()])
            .with_account_provider("claude");
        let engine = Engine::wired(
            Fixture::new().await,
            harness,
            clock.clock(),
            Wiring {
                usage: Some(Arc::clone(&usage) as Arc<dyn UsageResets>),
                ..Wiring::default()
            },
        )
        .await;
        set_auto_resume(&engine, true).await;
        let id = create_titled(
            &engine,
            &format!("create-{label}"),
            &format!("Lookup {label}"),
            AppId::MINICODE,
        )
        .await;
        engine
            .send(&id, &format!("send-{label}"), "Lookup negative")
            .await
            .unwrap();
        let value = engine
            .until(&id, "disarmed after negative lookup", |value| {
                idle(value)
                    && value
                        .session
                        .usage_limit
                        .as_ref()
                        .is_some_and(|limit| !limit.resume_at_reset)
            })
            .await;
        assert!(!value.session.usage_limit.unwrap().resume_at_reset);
        fire_at(&engine, &clock, DUE).await;
        assert_eq!(sent(&engine, &id).await, ["Lookup negative"]);
        engine.stop().await;
    }
}

#[tokio::test]
async fn account_block_auth_failure_past_reset_cancel_archive_minibot_and_fallback_do_not_auto_resume()
 {
    let clock = ManualClock::new(START);
    let cancel_gate = Gate::default();
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            blocked(UsageFailureReason::CreditsExhausted),
            completed(),
        ])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "Sign in again".to_owned(),
                    auth_required: true,
                    unavailable: None,
                },
            }),
        ])
        .then(vec![submit(), limited(Some(START - 1)), completed()])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            ScriptStep::Wait(cancel_gate.clone()),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    set_auto_resume(&engine, true).await;

    let blocked_id = create_titled(&engine, "create-blocked", "Blocked", AppId::MINICODE).await;
    engine
        .send(&blocked_id, "send-blocked", "Blocked")
        .await
        .unwrap();
    let blocked_val = engine
        .until(&blocked_id, "blocked settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(!blocked_val.session.usage_limit.unwrap().resume_at_reset);

    let auth_id = create_titled(&engine, "create-auth", "Auth", AppId::MINICODE).await;
    engine
        .send(&auth_id, "send-auth", "Auth fail")
        .await
        .unwrap();
    let auth_val = engine
        .until(&auth_id, "auth settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(!auth_val.session.usage_limit.unwrap().resume_at_reset);

    let past_id = create_titled(&engine, "create-past", "Past", AppId::MINICODE).await;
    engine
        .send(&past_id, "send-past", "Past reset")
        .await
        .unwrap();
    let past_val = engine
        .until(&past_id, "past settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(!past_val.session.usage_limit.unwrap().resume_at_reset);

    let cancel_id = create_titled(&engine, "create-cancel", "Cancel", AppId::MINICODE).await;
    engine
        .send(&cancel_id, "send-cancel", "Cancelled")
        .await
        .unwrap();
    engine
        .until(&cancel_id, "cancel target hit limit", |value| {
            value.session.usage_limit.is_some()
        })
        .await;
    run::<SessionsCancel>(&engine, "cancel-turn", &cancel_id, json!({}))
        .await
        .unwrap();
    cancel_gate.release();
    let cancel_val = engine.until(&cancel_id, "cancel settled", idle).await;
    assert!(!cancel_val.session.usage_limit.unwrap().resume_at_reset);

    let minibot = AppId::new("minibot");
    let minibot_id = create_titled(&engine, "create-minibot", "MiniBot", minibot).await;
    engine
        .core()
        .command(
            SessionsSend::NAME,
            json!({ "sessionId": minibot_id, "text": "MiniBot work" }),
            CommandContext::system(CommandId("send-minibot".to_owned()), minibot),
        )
        .await
        .unwrap();
    let minibot_val = engine
        .until(&minibot_id, "minibot settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(!minibot_val.session.usage_limit.unwrap().resume_at_reset);

    let archived_id = create_titled(&engine, "create-archived", "Archive", AppId::MINICODE).await;
    engine
        .send(&archived_id, "send-archived", "Archive me")
        .await
        .unwrap();
    engine
        .until(&archived_id, "archived candidate armed", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resume_at_reset)
        })
        .await;
    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(archived_id.clone()),
            SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();

    fire_at(&engine, &clock, DUE + 60_000).await;
    assert_eq!(sent(&engine, &blocked_id).await, ["Blocked"]);
    assert_eq!(sent(&engine, &auth_id).await, ["Auth fail"]);
    assert_eq!(sent(&engine, &past_id).await, ["Past reset"]);
    assert_eq!(sent(&engine, &cancel_id).await, ["Cancelled"]);
    assert_eq!(sent(&engine, &minibot_id).await, ["MiniBot work"]);
    assert_eq!(sent(&engine, &archived_id).await, ["Archive me"]);
    engine.stop().await;

    let clock = ManualClock::new(START);
    let fallback_harness = ScriptedHarness::new(vec![
        submit(),
        limited(Some(RESETS)),
        completed(),
        submit(),
        completed(),
    ]);
    let fallback_engine = Engine::wired(
        Fixture::new().await,
        fallback_harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    set_auto_resume(&fallback_engine, true).await;
    fallback_engine
        .fixture
        .settings()
        .set(SettingChange::ModelsFallbacks(vec![FallbackModel {
            harness: HarnessId::new("claude"),
            model: "claude:haiku-5-5".to_owned(),
            model_settings: Default::default(),
        }]))
        .await
        .unwrap();
    let fb_id = create_titled(
        &fallback_engine,
        "create-fallback",
        "Fallback",
        AppId::MINICODE,
    )
    .await;
    fallback_engine
        .send(&fb_id, "send-fallback", "Fallback work")
        .await
        .unwrap();
    continued(&fallback_engine, &fb_id, 2).await;
    fire_at(&fallback_engine, &clock, DUE + 60_000).await;
    assert_eq!(
        submits(&fallback_engine.harness.calls()).len(),
        2,
        "fallback continuation must not also schedule a duplicate auto-resume"
    );
    fallback_engine.stop().await;
}
