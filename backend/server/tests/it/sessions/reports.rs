use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use minicode_agents::ledger::Ledger;
use minicode_harness::api::{Admission, Harness, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, CommandId};
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, AgentMessageStatus, Block, CommandReceipt, HostSession,
    QueuePause, QueueStatus, SessionsQueueHold, SessionsQueueRelease, SessionsQueueRemove,
    SessionsQueueSteer, SessionsQueueUpdate,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::{ClientInfo, Via};
use minicode_sessions::agents::{AgentCli, AgentEndpoint, CreationKind, NewCreation};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::ports::AgentLedger;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::engine::{parking_clock, parking_tick};
use super::{Engine, Fixture, Wiring, ask_approval, completed, submits};

mod backlog;
mod bounds;
mod delivery;
mod pauses;
mod queued;
mod scale;
mod stops;
mod team_revocation;
mod uncertain;
mod wakes;

fn codex(script: Vec<ScriptStep>) -> ScriptedHarness {
    let scripted = ScriptedHarness::new(script);
    let mut descriptor = scripted.descriptor().clone();
    descriptor.id = minicode_integrations::codex::ID;
    scripted.with_descriptor(descriptor)
}

const MORE_PENDING: &str = "End your turn to receive them; do not poll.\n</minicode>";

const PARTIAL: &str = " more=\"true\"";

const BATCH_ENDS: &str =
    "This batch of reports ends here. Agents outside this batch may still be working.\n</minicode>";

fn tail(text: &str) -> String {
    let skipped = text.chars().count().saturating_sub(500);
    text.chars().skip(skipped).collect()
}

fn opening(text: &str) -> &str {
    let (tag, _) = text.split_once('>').expect("no opening tag");
    assert!(tag.starts_with("<minicode kind=\"batch\" "), "{tag}");
    tag
}

fn assert_batch_closed(packets: &[&str]) {
    let (last, partial) = packets.split_last().expect("no packet was handed over");
    for (at, text) in partial.iter().enumerate() {
        assert!(text.ends_with(MORE_PENDING), "packet {at}: {}", tail(text));
        assert!(opening(text).ends_with(PARTIAL), "{}", opening(text));
        assert!(!text.contains(BATCH_ENDS), "packet {at}");
    }
    assert!(last.ends_with(BATCH_ENDS), "last packet: {}", tail(last));
    assert!(opening(last).ends_with(" more=\"false\""));
    assert!(!last.contains(MORE_PENDING));
    for text in packets {
        assert!(text.chars().count() <= 256_000, "{}", text.chars().count());
    }
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

async fn engine(fixture: Fixture, harness: ScriptedHarness) -> Engine {
    engine_with(fixture, harness, Vec::new()).await
}

async fn engine_with(
    fixture: Fixture,
    harness: ScriptedHarness,
    also: Vec<ScriptedHarness>,
) -> Engine {
    Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            also,
            ..Wiring::default()
        },
    )
    .await
}

async fn child(engine: &Engine, parent: &str) -> String {
    child_on(engine, parent, "claude:sonnet-5").await
}

async fn child_on(engine: &Engine, parent: &str, model: &str) -> String {
    let harness = model.split_once(':').unwrap().0;
    engine
        .module
        .core()
        .command(
            "sessions.create",
            json!({ "projectId": engine.fixture.project.id, "harness": harness,
            "model": model, "runtimeMode": "supervised" }),
            CommandContext {
                creation: Some(NewCreation {
                    creator_id: parent.to_owned(),
                    creator_harness: minicode_integrations::claude::ID,
                    kind: CreationKind::Attached,
                    depth: 1,
                    may_orchestrate: false,
                    reports_at_creation: true,
                }),
                ..CommandContext::system(CommandId("create-child".to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id
}

fn messages(value: &HostSession) -> Vec<&minicode_protocol::sessions::AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten()
        .filter(|message| message.kind != AgentMessageKind::Notice)
        .collect()
}

fn delta(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

async fn attached(engine: &Engine, creator: &str, depth: u32, id: &str) -> String {
    engine
        .module
        .core()
        .command(
            "sessions.create",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
            "model": "claude:sonnet-5", "runtimeMode": "supervised" }),
            CommandContext {
                creation: Some(NewCreation {
                    creator_id: creator.to_owned(),
                    creator_harness: minicode_integrations::claude::ID,
                    kind: CreationKind::Attached,
                    depth,
                    may_orchestrate: true,
                    reports_at_creation: true,
                }),
                ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id
}

fn stopped_turn() -> Vec<ScriptStep> {
    vec![
        submit(),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}

async fn delegate(engine: &Engine, parent: &str, child: &str, request: &str, text: &str) {
    engine
        .module
        .core()
        .command(
            "sessions.send",
            json!({ "sessionId": child, "text": text }),
            CommandContext {
                messages: vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Task,
                    from: parent.to_owned(),
                    to: child.to_owned(),
                    generation: Some(1),
                    request_id: Some(request.to_owned()),
                    body: text.to_owned(),
                    ..AgentMessage::default()
                }],
                ..CommandContext::system(CommandId(format!("task-{request}")), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
}

async fn outcome_policies(engine: &Engine) -> Vec<Vec<Option<String>>> {
    engine
        .fixture
        .rows(
            "SELECT watcher_id, target_id, policy, state FROM agent_batches \
             WHERE kind = 'outcome' ORDER BY rowid",
        )
        .await
}

async fn until_outcomes(
    engine: &Engine,
    what: &str,
    done: impl Fn(&[Vec<Option<String>>]) -> bool,
) -> Vec<Vec<Option<String>>> {
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    loop {
        let rows = outcome_policies(engine).await;
        if done(&rows) {
            return rows;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not within the wait; the outcomes are {rows:?}"
        );
        tokio::task::yield_now().await;
    }
}

fn waiting_passive(watcher: &str, subject: &str) -> Vec<Option<String>> {
    vec![
        Some(watcher.to_owned()),
        Some(subject.to_owned()),
        Some("passive".to_owned()),
        Some("pending".to_owned()),
    ]
}

async fn stopped_middle(harness: ScriptedHarness) -> (Engine, String, String, String) {
    let engine = engine(Fixture::with_agents().await, harness).await;
    let root = engine.create("create-root").await;
    let lead = attached(&engine, &root, 1, "create-lead").await;
    let leaf = attached(&engine, &lead, 2, "create-leaf").await;
    delegate(&engine, &lead, &leaf, "build", "Build").await;
    engine
        .until(&leaf, "leaf running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "the leaf's stopped report waits", |rows| {
        rows.contains(&waiting_passive(&lead, &leaf))
    })
    .await;
    (engine, root, lead, leaf)
}

async fn report_held_at_lead(
    engine: &Engine,
    lead: &str,
    leaf: &str,
    request: &str,
) -> HostSession {
    delegate(engine, lead, leaf, request, "Build again").await;
    engine
        .until(lead, "the leaf's next report paused at the lead", |value| {
            value.session.queue_status == Some(QueueStatus::Paused)
                && value.session.queued_messages.len() == 1
        })
        .await
}

async fn barrier(engine: &Engine) {
    let refused = engine
        .command(
            "sessions.cancel",
            "barrier",
            json!({ "sessionId": "nobody" }),
        )
        .await;
    assert!(refused.is_err());
}

fn closed(calls: &[Call], index: usize) -> bool {
    calls.iter().any(|call| {
        matches!(call, Call::Park { session } | Call::Close { session } if *session == index)
    })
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

fn refusal(result: Result<CommandReceipt, BackendError>) -> (ErrorCode, Option<String>) {
    let error = result.expect_err("the command was admitted");
    (error.code, error.reason)
}
