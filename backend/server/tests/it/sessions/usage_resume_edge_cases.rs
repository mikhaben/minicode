use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::{CommandId, ManualClock, SessionId};
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{
    Block, HostSession, SessionsUsageLimitUpdate, TurnQuota, TurnQuotaReason, UsageLimit,
};
use minicode_protocol::settings::SettingChange;
use minicode_protocol::{AppId, Method};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::decide::CommandContext;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::UsageResets;
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::Notify;

use super::{Engine, Fixture, Wiring, completed, fields, run};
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

async fn create_titled(engine: &Engine, id: &str, title: &str, parent: Option<&str>) -> String {
    let mut value = engine.fixture.session(id, vec![]);
    value.session.title = title.to_owned();
    value.session.parent_session_id = parent.map(str::to_owned);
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

fn recorded_quota(value: &HostSession) -> Option<TurnQuota> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().and_then(|turn| turn.quota.clone()),
            _ => None,
        })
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

struct GatedLookup {
    resets_at: Option<i64>,
    gate: Option<Gate>,
    asks: Mutex<usize>,
    asked: Notify,
}

impl GatedLookup {
    fn blocked(resets_at: Option<i64>) -> (Arc<Self>, Gate) {
        let gate = Gate::default();
        let lookup = Arc::new(Self {
            resets_at,
            gate: Some(gate.clone()),
            asks: Mutex::new(0),
            asked: Notify::new(),
        });
        (lookup, gate)
    }

    fn immediate(resets_at: Option<i64>) -> Arc<Self> {
        Arc::new(Self {
            resets_at,
            gate: None,
            asks: Mutex::new(0),
            asked: Notify::new(),
        })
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

impl UsageResets for GatedLookup {
    fn exhausted_reset(
        &self,
        _provider: AccountProvider,
        _place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        *self.asks.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.asked.notify_waiters();
        let gate = self.gate.clone();
        let resets_at = self.resets_at;
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.released().await;
            }
            resets_at
        })
    }
}

#[tokio::test]
async fn archiving_disarms_scheduled_root_and_attached_descendants_across_unarchive_and_restart() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()]);
    let ledger = Arc::new(minicode_agents::ledger::Ledger::new());
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        clock.clock(),
        Wiring {
            agents: Some(Arc::clone(&ledger) as Arc<dyn minicode_sessions::ports::AgentLedger>),
            ..Wiring::default()
        },
    )
    .await;

    let manual_root = create_titled(&engine, "manual-root", "Manual root", None).await;
    let manual_child = super::child_agents::child(&engine, &manual_root, "manual-child").await;
    engine
        .send(&manual_root, "send-manual-root", "Manual root work")
        .await
        .unwrap();
    engine
        .send(&manual_child, "send-manual-child", "Manual child work")
        .await
        .unwrap();
    for id in [&manual_root, &manual_child] {
        engine
            .until(id, "manual limit settled", |value| {
                idle(value) && value.session.usage_limit.is_some()
            })
            .await;
        update(
            &engine,
            &format!("arm-{id}"),
            id,
            json!({ "resumeAtReset": true }),
        )
        .await;
    }

    set_auto_resume(&engine, true).await;
    let auto_root = create_titled(&engine, "auto-root", "Auto root", None).await;
    let auto_child = super::child_agents::child(&engine, &auto_root, "auto-child").await;
    engine
        .send(&auto_root, "send-auto-root", "Auto root work")
        .await
        .unwrap();
    engine
        .send(&auto_child, "send-auto-child", "Auto child work")
        .await
        .unwrap();
    for id in [&auto_root, &auto_child] {
        engine
            .until(id, "auto limit settled", |value| {
                idle(value)
                    && value
                        .session
                        .usage_limit
                        .as_ref()
                        .is_some_and(|limit| limit.resume_at_reset)
            })
            .await;
    }

    for root in [&manual_root, &auto_root] {
        engine
            .core()
            .update_session(
                AppId::MINICODE,
                &SessionId(root.clone()),
                SessionPatch {
                    archived: Some(true),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap();
    }

    for id in [&manual_root, &manual_child, &auto_root, &auto_child] {
        let saved = engine.fixture.find(id).await.unwrap();
        assert!(saved.archived, "{id} should be archived");
        assert_eq!(
            saved.session.usage_limit,
            Some(UsageLimit {
                resets_at: Some(RESETS),
                resume_at_reset: false,
                rotation_error: None,
                account_block: None,
            }),
            "{id} should persist resume_at_reset=false on archive"
        );
        let quota = recorded_quota(&saved).expect("historical quota preserved");
        assert_eq!(quota.reason, TurnQuotaReason::UsageLimit);
        assert_eq!(quota.resets_at, Some(RESETS));
    }

    clock.set_ms(DUE + 60_000);
    engine
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(manual_root.clone()),
            SessionPatch {
                archived: Some(false),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    fire_at(&engine, &clock, DUE + 120_000).await;
    assert!(
        !sent(&engine, &manual_root)
            .await
            .iter()
            .any(|text| text == CONTINUE)
    );
    assert_eq!(sent(&engine, &manual_child).await, ["Manual child work"]);

    let fixture = engine.stop().await;
    let restarted = Engine::wired(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        clock.clock(),
        Wiring {
            agents: Some(Arc::clone(&ledger) as Arc<dyn minicode_sessions::ports::AgentLedger>),
            ..Wiring::default()
        },
    )
    .await;
    restarted
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(auto_root.clone()),
            SessionPatch {
                archived: Some(false),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    fire_at(&restarted, &clock, DUE + 240_000).await;
    for id in [&manual_root, &manual_child, &auto_root, &auto_child] {
        assert!(
            !sent(&restarted, id)
                .await
                .iter()
                .any(|text| text == CONTINUE),
            "{id} must not send Continue after unarchive/restart"
        );
        let value = restarted.fixture.find(id).await.unwrap();
        assert!(!value.archived);
        assert!(
            value
                .session
                .usage_limit
                .as_ref()
                .is_some_and(|limit| !limit.resume_at_reset)
        );
    }
    assert_eq!(sent(&restarted, &manual_child).await, ["Manual child work"]);
    assert_eq!(sent(&restarted, &auto_child).await, ["Auto child work"]);
    restarted.stop().await;
}

#[tokio::test]
async fn restart_while_unknown_reset_lookup_blocked_arms_future_and_disarms_missing_or_past() {
    for (case, answer) in [
        ("future", Some(LATER)),
        ("missing", None),
        ("past", Some(START - 60_000)),
    ] {
        let clock = ManualClock::new(START);
        let (blocked_lookup, _gate) = GatedLookup::blocked(None);
        let harness = ScriptedHarness::new(vec![submit(), limited(None), completed()])
            .with_account_provider("claude");
        let engine = Engine::wired(
            Fixture::new().await,
            harness,
            clock.clock(),
            Wiring {
                usage: Some(Arc::clone(&blocked_lookup) as Arc<dyn UsageResets>),
                ..Wiring::default()
            },
        )
        .await;
        set_auto_resume(&engine, true).await;
        let id = create_titled(&engine, &format!("restart-{case}"), case, None).await;
        engine
            .send(&id, &format!("send-{case}"), "Unknown reset")
            .await
            .unwrap();
        blocked_lookup.wait_asks(1).await;
        let fixture = engine.stop().await;

        let after_lookup = GatedLookup::immediate(answer);
        let restarted = Engine::wired(
            fixture,
            ScriptedHarness::new(vec![submit(), completed()]).with_account_provider("claude"),
            clock.clock(),
            Wiring {
                usage: Some(Arc::clone(&after_lookup) as Arc<dyn UsageResets>),
                ..Wiring::default()
            },
        )
        .await;
        after_lookup.wait_asks(1).await;
        if let Some(expected_reset) = answer
            && expected_reset > START
        {
            let armed = restarted
                .until(&id, "future reset armed after restart", |value| {
                    value.session.usage_limit.as_ref().is_some_and(|limit| {
                        limit.resets_at == Some(expected_reset) && limit.resume_at_reset
                    })
                })
                .await;
            assert!(armed.session.usage_limit.unwrap().resume_at_reset);
            fire_at(&restarted, &clock, expected_reset + 60_000).await;
            continued(&restarted, &id, 2).await;
            assert_eq!(sent(&restarted, &id).await, ["Unknown reset", CONTINUE]);
        } else {
            let disarmed =
                restarted
                    .until(&id, "disarmed after restart lookup", |value| {
                        value.session.usage_limit.as_ref().is_some_and(|limit| {
                            limit.resets_at == answer && !limit.resume_at_reset
                        })
                    })
                    .await;
            assert_eq!(
                disarmed.session.usage_limit,
                Some(UsageLimit {
                    resets_at: answer,
                    resume_at_reset: false,
                    rotation_error: None,
                    account_block: None,
                }),
                "{case} must not linger armed after restart"
            );
            fire_at(&restarted, &clock, LATER + 60_000).await;
            assert_eq!(
                sent(&restarted, &id).await,
                ["Unknown reset"],
                "{case} must not auto-send after restart"
            );
        }
        restarted.stop().await;
    }
}

#[tokio::test]
async fn restart_while_unknown_reset_lookup_blocked_preserves_manual_arm_and_honors_opt_out() {
    let clock = ManualClock::new(START);
    let (blocked_lookup, _gate) = GatedLookup::blocked(None);
    let harness = ScriptedHarness::new(vec![submit(), limited(None), completed()])
        .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&blocked_lookup) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    let manual_id = create_titled(&engine, "manual-unknown", "Manual unknown", None).await;
    engine
        .send(&manual_id, "send-manual-unknown", "Manual work")
        .await
        .unwrap();
    blocked_lookup.wait_asks(1).await;
    update(
        &engine,
        "manual-arm",
        &manual_id,
        json!({ "resumeAtReset": true }),
    )
    .await;
    let fixture = engine.stop().await;

    let missing_lookup = GatedLookup::immediate(None);
    let restarted = Engine::wired(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]).with_account_provider("claude"),
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&missing_lookup) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    missing_lookup.wait_asks(1).await;
    through_the_core(&restarted).await;
    assert_eq!(
        restarted
            .fixture
            .find(&manual_id)
            .await
            .unwrap()
            .session
            .usage_limit,
        Some(UsageLimit {
            resets_at: None,
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        }),
        "genuine manual arm must survive failed lookup after restart"
    );
    restarted.stop().await;

    let clock = ManualClock::new(START);
    let (blocked_opt_out, _gate) = GatedLookup::blocked(None);
    let harness = ScriptedHarness::new(vec![submit(), limited(None), completed()])
        .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&blocked_opt_out) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    set_auto_resume(&engine, true).await;
    let opt_out_id = create_titled(&engine, "opt-out-unknown", "Opt out", None).await;
    engine
        .send(&opt_out_id, "send-opt-out", "Opt out work")
        .await
        .unwrap();
    blocked_opt_out.wait_asks(1).await;
    update(
        &engine,
        "owner-opt-out",
        &opt_out_id,
        json!({ "resumeAtReset": false }),
    )
    .await;
    let fixture = engine.stop().await;

    let future_lookup = GatedLookup::immediate(Some(LATER));
    let restarted = Engine::wired(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]).with_account_provider("claude"),
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&future_lookup) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    through_the_core(&restarted).await;
    fire_at(&restarted, &clock, LATER + 60_000).await;
    assert!(
        !restarted
            .fixture
            .find(&opt_out_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .unwrap()
            .resume_at_reset,
        "owner opt-out must not re-arm after restart"
    );
    assert_eq!(sent(&restarted, &opt_out_id).await, ["Opt out work"]);
    restarted.stop().await;
}

#[tokio::test]
async fn provider_cancelled_outcome_after_usage_limit_disarms_without_owner_cancel() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![
        submit(),
        limited(Some(RESETS)),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    set_auto_resume(&engine, true).await;

    let id = create_titled(&engine, "provider-cancel", "Provider cancel", None).await;
    engine
        .send(&id, "send-provider-cancel", "Antigravity cancelled turn")
        .await
        .unwrap();
    let settled = engine
        .until(&id, "provider cancelled turn settled", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(
        settled.session.usage_limit,
        Some(UsageLimit {
            resets_at: Some(RESETS),
            resume_at_reset: false,
            rotation_error: None,
            account_block: None,
        })
    );
    fire_at(&engine, &clock, DUE + 60_000).await;
    assert_eq!(sent(&engine, &id).await, ["Antigravity cancelled turn"]);
    let _ = CommandContext::system(CommandId("unused".into()), AppId::MINICODE);
    engine.stop().await;
}

#[tokio::test]
async fn owner_takeover_false_then_true_after_auto_unknown_reset_survives_restart_without_leaking()
{
    for (case, answer) in [
        ("missing", None),
        ("past", Some(START - 60_000)),
        ("future", Some(LATER)),
    ] {
        let clock = ManualClock::new(START);
        let (blocked_lookup, _gate) = GatedLookup::blocked(None);
        let harness = ScriptedHarness::new(vec![submit(), limited(None), completed()])
            .with_account_provider("claude");
        let engine = Engine::wired(
            Fixture::new().await,
            harness,
            clock.clock(),
            Wiring {
                usage: Some(Arc::clone(&blocked_lookup) as Arc<dyn UsageResets>),
                ..Wiring::default()
            },
        )
        .await;
        set_auto_resume(&engine, true).await;

        let id = create_titled(&engine, &format!("takeover-{case}"), "Takeover", None).await;
        engine
            .send(&id, &format!("send-{case}"), "Auto hold work")
            .await
            .unwrap();
        blocked_lookup.wait_asks(1).await;
        let auto_held = engine.fixture.find(&id).await.unwrap();
        assert_eq!(
            recorded_quota(&auto_held).and_then(|quota| quota.resume_at_reset),
            Some(true),
            "{case}: initial auto-armed turn.quota must record resume_at_reset=true"
        );

        update(
            &engine,
            &format!("owner-off-{case}"),
            &id,
            json!({ "resumeAtReset": false }),
        )
        .await;
        update(
            &engine,
            &format!("owner-on-{case}"),
            &id,
            json!({ "resumeAtReset": true }),
        )
        .await;
        let fixture = engine.stop().await;

        let resolved_lookup = GatedLookup::immediate(answer);
        let restarted = Engine::wired(
            fixture,
            ScriptedHarness::new(vec![submit(), completed()]).with_account_provider("claude"),
            clock.clock(),
            Wiring {
                usage: Some(Arc::clone(&resolved_lookup) as Arc<dyn UsageResets>),
                ..Wiring::default()
            },
        )
        .await;
        resolved_lookup.wait_asks(1).await;
        through_the_core(&restarted).await;

        match case {
            "missing" => {
                let value = restarted.fixture.find(&id).await.unwrap();
                assert_eq!(
                    value.session.usage_limit,
                    Some(UsageLimit {
                        resets_at: None,
                        resume_at_reset: true,
                        rotation_error: None,
                        account_block: None,
                    }),
                    "missing lookup after restart must preserve owner takeover arm"
                );
                assert_eq!(sent(&restarted, &id).await, ["Auto hold work"]);
                restarted.stop().await;
            }
            "past" => {
                restarted
                    .until(
                        &id,
                        "past lookup continues once per manual timing",
                        |value| idle(value) && users(value).len() == 2,
                    )
                    .await;
                assert_eq!(sent(&restarted, &id).await, ["Auto hold work", CONTINUE]);
                assert_eq!(
                    restarted
                        .fixture
                        .find(&id)
                        .await
                        .unwrap()
                        .session
                        .usage_limit,
                    None
                );
                restarted.stop().await;
            }
            "future" => {
                let armed = restarted
                    .until(&id, "future lookup fills reset time", |value| {
                        value
                            .session
                            .usage_limit
                            .as_ref()
                            .is_some_and(|limit| limit.resets_at == Some(LATER))
                    })
                    .await;
                assert!(armed.session.usage_limit.as_ref().unwrap().resume_at_reset);
                fire_at(&restarted, &clock, LATER + 60_000).await;
                restarted
                    .until(&id, "future lookup continues once", |value| {
                        idle(value) && users(value).len() == 2
                    })
                    .await;
                assert_eq!(sent(&restarted, &id).await, ["Auto hold work", CONTINUE]);

                let fixture = restarted.stop().await;
                let (second_blocked, _second_gate) = GatedLookup::blocked(None);
                let second_run = Engine::wired(
                    fixture,
                    ScriptedHarness::new(vec![submit(), limited(None), completed()])
                        .with_account_provider("claude"),
                    clock.clock(),
                    Wiring {
                        usage: Some(Arc::clone(&second_blocked) as Arc<dyn UsageResets>),
                        ..Wiring::default()
                    },
                )
                .await;
                second_run
                    .send(&id, "second-hold", "Later distinct hold")
                    .await
                    .unwrap();
                second_blocked.wait_asks(1).await;
                let fixture = second_run.stop().await;

                let second_missing = GatedLookup::immediate(None);
                let second_restarted = Engine::wired(
                    fixture,
                    ScriptedHarness::new(vec![submit(), completed()])
                        .with_account_provider("claude"),
                    clock.clock(),
                    Wiring {
                        usage: Some(Arc::clone(&second_missing) as Arc<dyn UsageResets>),
                        ..Wiring::default()
                    },
                )
                .await;
                second_missing.wait_asks(1).await;
                let disarmed = second_restarted
                    .until(&id, "later auto hold disarms on missing lookup", |value| {
                        value
                            .session
                            .usage_limit
                            .as_ref()
                            .is_some_and(|limit| !limit.resume_at_reset)
                    })
                    .await;
                assert_eq!(
                    disarmed.session.usage_limit,
                    Some(UsageLimit {
                        resets_at: None,
                        resume_at_reset: false,
                        rotation_error: None,
                        account_block: None,
                    }),
                    "owner takeover from an earlier hold must not leak into a later automatic hold"
                );
                second_restarted.stop().await;
            }
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn owner_takeover_during_running_turn_after_auto_unknown_reset_survives_restart() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let (blocked_lookup, _lookup_gate) = GatedLookup::blocked(None);
    let harness = ScriptedHarness::new(vec![
        submit(),
        limited(None),
        ScriptStep::Wait(gate.clone()),
        completed(),
    ])
    .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&blocked_lookup) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    set_auto_resume(&engine, true).await;

    let id = create_titled(&engine, "running-takeover", "Running takeover", None).await;
    engine
        .send(&id, "send-running-takeover", "Running auto hold")
        .await
        .unwrap();
    engine
        .until(&id, "running turn hits auto-armed unknown limit", |value| {
            !idle(value)
                && value
                    .session
                    .usage_limit
                    .as_ref()
                    .is_some_and(|limit| limit.resume_at_reset && limit.resets_at.is_none())
        })
        .await;
    update(
        &engine,
        "running-owner-off",
        &id,
        json!({ "resumeAtReset": false }),
    )
    .await;
    update(
        &engine,
        "running-owner-on",
        &id,
        json!({ "resumeAtReset": true }),
    )
    .await;
    gate.release();
    blocked_lookup.wait_asks(1).await;
    let fixture = engine.stop().await;

    let missing_lookup = GatedLookup::immediate(None);
    let restarted = Engine::wired(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]).with_account_provider("claude"),
        clock.clock(),
        Wiring {
            usage: Some(Arc::clone(&missing_lookup) as Arc<dyn UsageResets>),
            ..Wiring::default()
        },
    )
    .await;
    missing_lookup.wait_asks(1).await;
    through_the_core(&restarted).await;
    assert_eq!(
        restarted
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .usage_limit,
        Some(UsageLimit {
            resets_at: None,
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        }),
        "owner takeover while turn is running must survive restart and missing lookup"
    );
    restarted.stop().await;
}
