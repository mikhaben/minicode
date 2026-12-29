use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal};
use minicode_kernel::ManualClock;
use minicode_protocol::Method;
use minicode_protocol::accounts::{AccountProvider, UsageFailureReason};
use minicode_protocol::sessions::{
    Block, HostSession, QueueStatus, SessionsQueue, SessionsUsageLimitUpdate, UsageLimit,
};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::ports::{ActiveCapacity, UsageResets};
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::{Notify, watch};

use super::{Engine, Fixture, Wiring, completed, run, submits};
use crate::flow::idle;

#[path = "usage_limit_expiry.rs"]
mod expiry;

const CONTINUE: &str = "Continue from where you left off.";
const START: i64 = 1_800_000_000_000;
const RESETS: i64 = START + 600_000;
const DUE: i64 = RESETS + 60_000;

struct FakeRecovery {
    capacities: Mutex<HashMap<AccountProvider, ActiveCapacity>>,
    asks: Mutex<Vec<(AccountProvider, String, String)>>,
    asked: Notify,
    changes: watch::Sender<()>,
}

impl FakeRecovery {
    fn new() -> Arc<Self> {
        let (changes, _) = watch::channel(());
        Arc::new(Self {
            capacities: Mutex::default(),
            asks: Mutex::default(),
            asked: Notify::new(),
            changes,
        })
    }

    fn set(&self, provider: AccountProvider, capacity: Option<ActiveCapacity>) {
        let mut map = self
            .capacities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match capacity {
            Some(capacity) => {
                map.insert(provider, capacity);
            }
            None => {
                map.remove(&provider);
            }
        }
        drop(map);
        self.changes.send_replace(());
    }

    fn asks(&self) -> Vec<(AccountProvider, String, String)> {
        self.asks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn wait_asks(&self, at_least: usize) {
        loop {
            let notified = self.asked.notified();
            if self.asks().len() >= at_least {
                return;
            }
            notified.await;
        }
    }
}

impl UsageResets for FakeRecovery {
    fn exhausted_reset(
        &self,
        _provider: AccountProvider,
        _place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        Box::pin(async { None })
    }

    fn active_capacity(
        &self,
        provider: AccountProvider,
        place: String,
        model: String,
    ) -> BoxFuture<'_, Option<ActiveCapacity>> {
        self.asks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((provider, place, model));
        self.asked.notify_waiters();
        let found = self
            .capacities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&provider)
            .cloned();
        Box::pin(async move { found })
    }

    fn recovery_changes(&self) -> Option<watch::Receiver<()>> {
        Some(self.changes.subscribe())
    }
}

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

fn submitted(engine: &Engine) -> Vec<String> {
    submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect()
}

async fn through_core(engine: &Engine) {
    let params = json!({ "sessionId": "no-such-session", "resumeAtReset": true });
    assert!(
        engine
            .command(SessionsUsageLimitUpdate::NAME, "barrier", params)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn usage_limit_clears_on_recovery_tick_without_retrying_old_turn() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, scripted, clock.clock(), wiring).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    let asks_before = recovery.asks().len();
    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START,
        }),
    );
    recovery.wait_asks(asks_before + 1).await;
    through_core(&engine).await;
    assert!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some(),
        "pre-limit reading must not clear same-account hold"
    );

    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START + 1,
        }),
    );
    let cleared = engine
        .until(&id, "cleared", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(users(&cleared), ["First"]);
    assert_eq!(submitted(&engine), ["First"]);
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_preserves_scheduled_resume_and_skips_reloading_on_ticks() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, scripted, clock.clock(), wiring).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    run::<SessionsUsageLimitUpdate>(&engine, "arm", &id, json!({ "resumeAtReset": true }))
        .await
        .unwrap();

    let sentinel = engine.create("create-sentinel").await;
    engine.send(&sentinel, "s1", "Sentinel").await.unwrap();
    engine
        .until(&sentinel, "sentinel limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    let asks_before = recovery.asks().len();
    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-b".into(),
            fetched_at: START + 5_000,
        }),
    );
    engine
        .until(&sentinel, "sentinel cleared on recovery tick", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    through_core(&engine).await;
    assert_eq!(
        recovery.asks().len(),
        asks_before + 1,
        "scheduled session must not be queried on recovery ticks"
    );
    assert_eq!(
        engine.fixture.find(&id).await.unwrap().session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );

    through_core(&engine).await;
    tokio::time::pause();
    clock.set_ms(DUE);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    through_core(&engine).await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(users(&value), ["First", CONTINUE]);
    assert_eq!(value.session.usage_limit, None);
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_disarm_re_enrolls_for_recovery_tick() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, scripted, clock.clock(), wiring).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    run::<SessionsUsageLimitUpdate>(&engine, "arm", &id, json!({ "resumeAtReset": true }))
        .await
        .unwrap();
    run::<SessionsUsageLimitUpdate>(&engine, "disarm", &id, json!({ "resumeAtReset": false }))
        .await
        .unwrap();

    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START + 2_000,
        }),
    );
    let cleared = engine
        .until(&id, "cleared after disarm", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(users(&cleared), ["First"]);
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_recovery_respects_paused_queue_and_drains_active_queue_in_order() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let gate_a = Gate::default();
    let gate_b = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate_a.clone()),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate_b.clone()),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, scripted, clock.clock(), wiring).await;

    let paused_id = engine.create("create-paused").await;
    engine.send(&paused_id, "p0", "Paused turn").await.unwrap();
    engine
        .until(&paused_id, "paused running", |value| !idle(value))
        .await;
    run::<SessionsQueue>(
        &engine,
        "pq1",
        &paused_id,
        json!({ "text": "Stay paused", "followUp": "queue" }),
    )
    .await
    .unwrap();
    gate_a.release();
    let before_stop = engine
        .until(&paused_id, "paused limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(before_stop.session.queued_messages.len(), 1);
    let fixture = engine.stop().await;
    let paused_key = paused_id.clone();
    fixture
        .store
        .write(move |tx| {
            tx.execute(
                "UPDATE sessions SET body = json_set(body, '$.session.queueStatus', 'paused', '$.session.queuePause', 'stopped') WHERE id = ?1",
                [&paused_key],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let clock = ManualClock::new(START + 10);
    let recovery = FakeRecovery::new();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate_b.clone()),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(fixture, scripted, clock.clock(), wiring).await;

    let active_id = engine.create("create-active").await;
    engine.send(&active_id, "a0", "Active turn").await.unwrap();
    engine
        .until(&active_id, "active running", |value| !idle(value))
        .await;
    run::<SessionsQueue>(&engine, "aq1", &active_id, json!({ "text": "Queued one" }))
        .await
        .unwrap();
    run::<SessionsQueue>(&engine, "aq2", &active_id, json!({ "text": "Queued two" }))
        .await
        .unwrap();
    gate_b.release();
    engine
        .until(&active_id, "active limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START + 100,
        }),
    );

    let active_done = engine
        .until(&active_id, "active queue drained in order", |value| {
            idle(value)
                && value.session.usage_limit.is_none()
                && value.session.queued_messages.is_empty()
                && users(value).len() == 3
        })
        .await;
    assert_eq!(
        users(&active_done),
        ["Active turn", "Queued one", "Queued two"]
    );

    let paused_done = engine
        .until(&paused_id, "paused limit cleared", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(paused_done.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(paused_done.session.queued_messages.len(), 1);
    assert_eq!(users(&paused_done), ["Paused turn"]);
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_recovery_after_restart_seeds_only_unscheduled_holds() {
    let clock = ManualClock::new(START);
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        scripted,
        clock.clock(),
        Wiring::default(),
    )
    .await;

    let unscheduled = engine.create("create-unscheduled").await;
    engine
        .send(&unscheduled, "u1", "Unscheduled")
        .await
        .unwrap();
    engine
        .until(&unscheduled, "unscheduled limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    let scheduled = engine.create("create-scheduled").await;
    engine.send(&scheduled, "s1", "Scheduled").await.unwrap();
    engine
        .until(&scheduled, "scheduled limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    run::<SessionsUsageLimitUpdate>(
        &engine,
        "arm-scheduled",
        &scheduled,
        json!({ "resumeAtReset": true }),
    )
    .await
    .unwrap();
    let fixture = engine.stop().await;

    let recovery = FakeRecovery::new();
    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START + 5_000,
        }),
    );
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()])
            .then(vec![submit(), limited(Some(RESETS)), completed()])
            .with_account_provider("claude"),
        clock.clock(),
        wiring,
    )
    .await;
    let cleared = engine
        .until(&unscheduled, "unscheduled cleared at boot", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(users(&cleared), ["Unscheduled"]);
    assert_eq!(
        recovery.asks().len(),
        1,
        "only unscheduled session should be queried at boot"
    );

    let kept = engine.fixture.find(&scheduled).await.unwrap();
    assert_eq!(
        kept.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    clock.set_ms(START + 6_000);
    let probe = engine.create("create-probe").await;
    engine.send(&probe, "p1", "Probe").await.unwrap();
    engine
        .until(&probe, "probe limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let asks_before = recovery.asks().len();
    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: START + 10_000,
        }),
    );
    engine
        .until(&probe, "probe cleared on post-boot tick", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    through_core(&engine).await;
    assert_eq!(
        recovery.asks().len(),
        asks_before + 1,
        "scheduled session must remain excluded from recovery ticks after restart"
    );
    assert_eq!(
        engine
            .fixture
            .find(&scheduled)
            .await
            .unwrap()
            .session
            .usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        })
    );
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_recovery_isolates_provider_and_keeps_account_block_on_same_account() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![
            submit(),
            blocked(UsageFailureReason::CreditsExhausted),
            completed(),
        ])
        .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, scripted, clock.clock(), wiring).await;

    let limited_id = engine.create("create-limited").await;
    engine.send(&limited_id, "l1", "Limited").await.unwrap();
    engine
        .until(&limited_id, "limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;

    let blocked_id = engine.create("create-blocked").await;
    engine.send(&blocked_id, "b1", "Blocked").await.unwrap();
    engine
        .until(&blocked_id, "blocked", |value| {
            idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.account_block.is_some())
        })
        .await;

    let asks_before = recovery.asks().len();
    recovery.set(
        AccountProvider::Codex,
        Some(ActiveCapacity {
            identity: "codex-working".into(),
            fetched_at: START + 10_000,
        }),
    );
    recovery.wait_asks(asks_before + 2).await;
    through_core(&engine).await;
    assert!(
        recovery
            .asks()
            .iter()
            .all(|(provider, _, _)| *provider == AccountProvider::Claude)
    );
    assert!(
        engine
            .fixture
            .find(&limited_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some(),
        "unrelated provider capacity must not unlock Claude session"
    );

    recovery.set(
        AccountProvider::Claude,
        Some(ActiveCapacity {
            identity: "claude-same".into(),
            fetched_at: START + 10_000,
        }),
    );
    engine
        .until(&limited_id, "limited clears on Claude capacity", |value| {
            idle(value) && value.session.usage_limit.is_none()
        })
        .await;
    assert!(
        engine
            .fixture
            .find(&blocked_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .as_ref()
            .is_some_and(|limit| limit.account_block.is_some()),
        "account block must not clear without verified switch from refused credential"
    );
    engine.stop().await;
}
