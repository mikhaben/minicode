use std::sync::Arc;
use std::time::Duration;

use minicode_agents::ledger::Ledger;
use minicode_harness::api::{
    Admission, ControlOutcome, HarnessError, HarnessEvent, HarnessSignal, TurnOutcome,
};
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, CommandId, ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::agent::WatchedRow;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Block, HostSession, SessionStatus, SessionsCancel,
    SessionsSend, SessionsUndoSend, UserBlock,
};
use minicode_sessions::agents::{CreationKind, NewCreation};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::{AgentLedger, PromptContext, PromptPreparer};
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Wiring, completed, submits};

mod archiving;
mod deletion;
mod notice_outcomes;
mod notices;
mod parent_updates;
mod reports;
mod user_messages;

pub(super) fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn delta(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

fn cancelled() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Cancelled,
    })
}

pub(super) async fn engine(harness: ScriptedHarness) -> Engine {
    engine_on(Fixture::with_agents().await, harness).await
}

async fn engine_on(fixture: Fixture, harness: ScriptedHarness) -> Engine {
    Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            ..Wiring::default()
        },
    )
    .await
}

pub(super) async fn child(engine: &Engine, parent: &str, id: &str) -> String {
    attached(engine, parent, 1, id).await
}

async fn attached(engine: &Engine, creator: &str, depth: u32, id: &str) -> String {
    attached_with_reports(engine, creator, depth, id, true).await
}

async fn attached_with_reports(
    engine: &Engine,
    creator: &str,
    depth: u32,
    id: &str,
    reports: bool,
) -> String {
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
                    reports_at_creation: reports,
                }),
                ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id
}

pub(super) async fn task(engine: &Engine, parent: &str, child: &str, request: &str, body: &str) {
    engine
        .module
        .core()
        .command(
            "sessions.send",
            json!({ "sessionId": child, "text": body }),
            CommandContext {
                messages: vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Task,
                    from: parent.to_owned(),
                    to: child.to_owned(),
                    generation: Some(1),
                    request_id: Some(request.to_owned()),
                    delivery_id: None,
                    status: None,
                    truncated: false,
                    body: body.to_owned(),
                    ..AgentMessage::default()
                }],
                ..CommandContext::system(CommandId(format!("task-{request}")), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
}

fn received(value: &HostSession) -> Vec<&AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten()
        .collect()
}

fn kinds(value: &HostSession) -> Vec<AgentMessageKind> {
    received(value).iter().map(|message| message.kind).collect()
}

async fn notices(engine: &Engine) -> Vec<(String, String, String)> {
    engine
        .fixture
        .rows(
            "SELECT watcher_id, json_extract(messages, '$[0].action'), state FROM agent_batches \
             WHERE kind = 'notice' ORDER BY rowid",
        )
        .await
        .into_iter()
        .map(|row| {
            let text = |at: usize| row[at].clone().unwrap_or_default();
            (text(0), text(1), text(2))
        })
        .collect()
}

async fn waiting(engine: &Engine, watcher: &str, action: &str) -> usize {
    notices(engine)
        .await
        .into_iter()
        .filter(|(to, done, state)| to == watcher && done == action && state == "pending")
        .count()
}

async fn summary(engine: &Engine, id: &str) -> minicode_protocol::sessions::HostSessionSummary {
    minicode_sessions::read::summary(
        &engine.fixture.store,
        AppId::MINICODE,
        &SessionId(id.to_owned()),
    )
    .await
    .unwrap()
    .unwrap()
}

async fn report_states(engine: &Engine, parent: &str) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = engine
        .fixture
        .rows(&format!(
            "SELECT delivery_id, state FROM agent_batches WHERE watcher_id = '{parent}'"
        ))
        .await
        .into_iter()
        .map(|row| (row[0].clone().unwrap(), row[1].clone().unwrap()))
        .collect();
    rows.sort();
    rows
}

async fn configure(
    engine: &Engine,
    id: &str,
    command: &str,
    model: &str,
    settings: serde_json::Value,
) {
    engine
        .command(
            "sessions.configure",
            command,
            json!({ "sessionId": id, "model": model, "modelSettings": settings,
                "runtimeMode": "supervised" }),
        )
        .await
        .unwrap();
}

fn report_blocks(value: &HostSession) -> Vec<Vec<AgentMessageKind>> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(
                user.agent_messages
                    .iter()
                    .map(|message| message.kind)
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

fn turns_of(calls: &[Call], index: usize) -> usize {
    calls
        .iter()
        .filter(|call| matches!(call, Call::Submit { session, .. } if *session == index))
        .count()
}

const PROBE: &str = "MINICODE_CHILD_AGENTS_PROBE";
