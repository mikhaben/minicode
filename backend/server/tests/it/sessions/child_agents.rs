use std::sync::Arc;

use minicode_agents::ledger::Ledger;
use minicode_harness::api::Admission;
use minicode_kernel::{Clock, CommandId};
use minicode_protocol::AppId;
use minicode_protocol::sessions::{AgentMessage, AgentMessageKind};
use minicode_sessions::agents::{CreationKind, NewCreation};
use minicode_sessions::decide::CommandContext;
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Wiring};

pub(super) fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

pub(super) async fn engine(harness: ScriptedHarness) -> Engine {
    Engine::wired(
        Fixture::with_agents().await,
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
    engine
        .module
        .core()
        .command(
            "sessions.create",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised" }),
            CommandContext {
                creation: Some(NewCreation {
                    creator_id: parent.to_owned(),
                    creator_harness: minicode_integrations::claude::ID,
                    kind: CreationKind::Attached,
                    depth: 1,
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
                ..CommandContext::system(CommandId(request.to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
}
