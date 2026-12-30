use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use minicode_agents::ledger::Ledger;
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::accounts::UsageFailureReason;
use minicode_protocol::sessions::{AgentMessage, AgentMessageKind, DeliveryPolicy, SessionsQueue};
use minicode_sessions::agents::{AgentCli, AgentEndpoint};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::UsageResets;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::super::child_agents;
use super::super::{Engine, Fixture, Wiring, completed, run, submits};
use super::{
    CONTINUE, DUE, FakeRecovery, RESETS, START, blocked, limited, submit, submitted, through_core,
    users,
};
use crate::flow::idle;

async fn fire_at(engine: &Engine, clock: &ManualClock, now: i64) {
    through_core(engine).await;
    tokio::time::pause();
    clock.set_ms(now);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    through_core(engine).await;
    tokio::time::resume();
}

async fn record_delivery(fixture: &Fixture, from: &str, to: &str, id: &str, body: &str) {
    let message = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: from.to_owned(),
        to: to.to_owned(),
        request_id: Some(id.to_owned()),
        delivery_id: Some(id.to_owned()),
        policy: Some(DeliveryPolicy::Wake),
        body: body.to_owned(),
        ..Default::default()
    };
    fixture
        .store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, kind, messages, \
                 state, policy, route) VALUES (?1, ?2, ?3, 'coordination', ?4, 'pending', 'wake', 'linked')",
                rusqlite::params![
                    message.delivery_id,
                    message.to,
                    message.from,
                    json!([message]).to_string(),
                ],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn wait_limited(engine: &Engine, id: &str) {
    engine
        .until(id, "limited", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
}

async fn set_archived(engine: &Engine, id: &str, archived: bool) {
    let patch = SessionPatch {
        archived: Some(archived),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(id.to_owned()), patch)
        .await
        .unwrap();
}

#[tokio::test]
async fn unarmed_limit_expires_at_reset_grace_releasing_queue_and_agent_delivery() {
    let clock = ManualClock::new(START);
    let recovery = FakeRecovery::new();
    let gate = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(None), completed()])
        .then(vec![
            submit(),
            blocked(UsageFailureReason::CreditsExhausted),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate.clone()),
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
        agents: Some(Arc::new(Ledger::new())),
        ..Wiring::default()
    };
    let engine = Engine::wired(
        Fixture::with_agents().await,
        scripted,
        clock.clock(),
        wiring,
    )
    .await;

    let unknown = engine.create("unknown").await;
    engine.send(&unknown, "u1", "Unknown").await.unwrap();
    wait_limited(&engine, &unknown).await;

    let blocked_id = engine.create("blocked").await;
    engine.send(&blocked_id, "b1", "Blocked").await.unwrap();
    wait_limited(&engine, &blocked_id).await;

    let parent = engine.create("parent").await;
    let child = child_agents::child(&engine, &parent, "child-exp").await;
    engine.send(&child, "c1", "First work").await.unwrap();
    engine
        .until(&child, "child running", |value| !idle(value))
        .await;
    run::<SessionsQueue>(
        &engine,
        "cq1",
        &child,
        json!({ "text": "Queued follow-up", "followUp": "queue" }),
    )
    .await
    .unwrap();
    gate.release();
    wait_limited(&engine, &child).await;
    record_delivery(&engine.fixture, &parent, &child, "del-1", "Parent wake").await;
    engine.module.api().reports_ready().await;

    through_core(&engine).await;
    tokio::time::pause();
    clock.set_ms(DUE - 1);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    through_core(&engine).await;
    assert!(
        engine
            .fixture
            .find(&child)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some()
    );

    let asks_before = recovery.asks().len();
    clock.set_ms(DUE);
    tokio::time::sleep(Duration::from_millis(10)).await;
    through_core(&engine).await;
    tokio::time::resume();
    let done = engine
        .until(&child, "expired limit clears and drains", |value| {
            idle(value)
                && value.session.usage_limit.is_none()
                && value.session.queued_messages.is_empty()
                && users(value).iter().any(|text| text == "Queued follow-up")
                && users(value).iter().any(|text| text.contains("Parent wake"))
        })
        .await;
    assert_eq!(done.session.usage_limit, None);
    let sent = users(&done);
    assert!(
        sent.iter().any(|text| text == "Queued follow-up"),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|text| text.contains("Parent wake")),
        "{sent:?}"
    );
    assert!(!submitted(&engine).iter().any(|text| text == CONTINUE));
    assert_eq!(
        recovery.asks().len(),
        asks_before,
        "expiry must not poll usage"
    );
    assert!(
        engine
            .fixture
            .find(&unknown)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some()
    );
    assert!(
        engine
            .fixture
            .find(&blocked_id)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some()
    );
    engine.stop().await;
}

#[tokio::test]
async fn unarmed_limit_expiry_respects_archive_running_turn_and_tree_pause() {
    let clock = ManualClock::new(START);
    let running_gate = Gate::default();
    let parent_gate = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .then(vec![
            submit(),
            limited(Some(RESETS)),
            ScriptStep::Wait(running_gate.clone()),
            completed(),
        ])
        .then(vec![
            submit(),
            ScriptStep::Wait(parent_gate.clone()),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), limited(Some(RESETS)), completed()])
        .with_account_provider("claude");
    let fixture = Fixture::with_agents().await;
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    let wiring = Wiring {
        agents: Some(Arc::new(Ledger::new())),
        agent_endpoint: Some(endpoint),
        ..Wiring::default()
    };
    let engine = Engine::wired(fixture, scripted, clock.clock(), wiring).await;

    let archived_id = engine.create("archived").await;
    engine.send(&archived_id, "a1", "Archived").await.unwrap();
    wait_limited(&engine, &archived_id).await;
    set_archived(&engine, &archived_id, true).await;

    let running_id = engine.create("running").await;
    engine.send(&running_id, "r1", "Running").await.unwrap();
    engine
        .until(&running_id, "running limited", |v| {
            !idle(v) && v.session.usage_limit.is_some()
        })
        .await;

    let parent = engine.create("parent").await;
    let paused_child = child_agents::child(&engine, &parent, "paused-child").await;
    engine.send(&parent, "p1", "Parent").await.unwrap();
    let calls = engine
        .calls_until("parent grant", |calls| submits(calls).len() == 3)
        .await;
    let grant = calls
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => engine
                .core()
                .grants()
                .resolve(&request.grant.as_ref()?.token)
                .filter(|grant| grant.session_id == parent),
            _ => None,
        })
        .unwrap();
    engine.send(&paused_child, "pc1", "Child").await.unwrap();
    wait_limited(&engine, &paused_child).await;
    engine
        .module
        .api()
        .pause_tree(grant, |_, _| Ok(()))
        .await
        .unwrap();
    parent_gate.release();
    engine.until(&parent, "parent settled", idle).await;

    fire_at(&engine, &clock, DUE).await;
    for (name, id) in [
        ("archived", &archived_id),
        ("running", &running_id),
        ("paused_child", &paused_child),
    ] {
        assert!(
            engine
                .fixture
                .find(id)
                .await
                .unwrap()
                .session
                .usage_limit
                .is_some(),
            "{name}"
        );
    }

    set_archived(&engine, &archived_id, false).await;
    running_gate.release();
    engine.send(&parent, "p2", "Resume parent").await.unwrap();
    for (name, id) in [
        ("unarchived", &archived_id),
        ("settled running", &running_id),
        ("unpaused child", &paused_child),
    ] {
        engine
            .until(id, name, |value| {
                idle(value) && value.session.usage_limit.is_none()
            })
            .await;
    }
    assert!(!submitted(&engine).iter().any(|text| text == CONTINUE));
    engine.stop().await;
}

#[tokio::test]
async fn unarmed_limit_expires_after_daemon_restart_past_reset_without_usage_read() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate.clone()),
            limited(Some(RESETS)),
            completed(),
        ])
        .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        scripted,
        clock.clock(),
        Wiring::default(),
    )
    .await;
    let id = engine.create("restart-exp").await;
    engine.send(&id, "r1", "Before restart").await.unwrap();
    engine.until(&id, "running", |value| !idle(value)).await;
    run::<SessionsQueue>(
        &engine,
        "rq1",
        &id,
        json!({ "text": "After restart", "followUp": "queue" }),
    )
    .await
    .unwrap();
    gate.release();
    wait_limited(&engine, &id).await;
    let fixture = engine.stop().await;

    clock.set_ms(DUE + 5_000);
    let restarted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![submit(), completed()])
        .with_account_provider("claude");
    let engine = Engine::wired(fixture, restarted, clock.clock(), Wiring::default()).await;
    let cleared = engine
        .until(&id, "expired after restart", |value| {
            idle(value)
                && value.session.usage_limit.is_none()
                && value.session.queued_messages.is_empty()
                && users(value).len() == 2
        })
        .await;
    assert_eq!(users(&cleared), ["Before restart", "After restart"]);
    assert!(!submitted(&engine).iter().any(|text| text == CONTINUE));
    engine.stop().await;
}

#[tokio::test]
async fn failed_unarmed_expiry_save_reschedules_and_clears_on_retry() {
    let clock = ManualClock::new(START);
    let gate = Gate::default();
    let scripted = ScriptedHarness::new(vec![submit(), completed()])
        .then(vec![
            submit(),
            ScriptStep::Wait(gate.clone()),
            limited(Some(RESETS)),
            completed(),
            submit(),
            completed(),
        ])
        .with_account_provider("claude");
    let engine = Engine::wired(
        Fixture::new().await,
        scripted,
        clock.clock(),
        Wiring::default(),
    )
    .await;

    let id = engine.create("retry-exp").await;
    engine.send(&id, "e1", "Initial").await.unwrap();
    engine.until(&id, "running", |value| !idle(value)).await;
    run::<SessionsQueue>(
        &engine,
        "eq1",
        &id,
        json!({ "text": "Queued after failed save", "followUp": "queue" }),
    )
    .await
    .unwrap();
    gate.release();
    wait_limited(&engine, &id).await;

    engine
        .fixture
        .sql(
            "CREATE TRIGGER fail_expiry BEFORE UPDATE ON sessions \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .await;
    fire_at(&engine, &clock, DUE).await;
    assert!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .usage_limit
            .is_some(),
        "failed save must keep the usage limit set"
    );

    engine.fixture.sql("DROP TRIGGER fail_expiry").await;
    fire_at(&engine, &clock, DUE + RECHECK.as_millis() as i64).await;
    let cleared = engine
        .until(&id, "expired limit clears after retry", |value| {
            idle(value)
                && value.session.usage_limit.is_none()
                && value.session.queued_messages.is_empty()
                && users(value)
                    .iter()
                    .any(|text| text == "Queued after failed save")
        })
        .await;
    assert_eq!(cleared.session.usage_limit, None);
    assert!(!submitted(&engine).iter().any(|text| text == CONTINUE));
    engine.stop().await;
}
