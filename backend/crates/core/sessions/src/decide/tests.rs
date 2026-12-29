use minicode_integrations::{antigravity, claude, codex, opencode, pi};
use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::command::parse_command;
use crate::core::fixtures::{PROJECT, descriptor, every_capability, running, state, value};
use crate::store::SessionStore;
use minicode_harness::api::{Capabilities, HarnessError, QuestionDecision, ResumeRef};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    AgentStepKind, AssistantBlock, ContextUsage, PendingQuestion, RequestId, RuntimeMode,
    SessionHandoff, TurnState, UserQuestion, UserQuestionOption,
};
use minicode_protocol::sessions::{
    SessionsAnswer, SessionsApprove, SessionsCancel, SessionsCompact, SessionsCreate, SessionsSend,
};

mod admission;
mod creation;
mod handoff;
mod recovery;
mod settlement;
mod signals;
mod usage_resume;

fn archived(id: &str) -> SessionState {
    let mut session = SessionState::saved(value(id, Vec::new()));
    session.value.session.blocks = vec![Arc::new(Block::User(UserBlock {
        id: "u1".into(),
        text: "First".into(),
        turn: Some(LatestTurn {
            run_id: "r1".into(),
            state: TurnState::Settled,
            ..LatestTurn::default()
        }),
        ..UserBlock::default()
    }))];
    session.value.archived = true;
    session.value.archived_at = Some(1_000);
    session.value.archived_by = Some(Actor::daemon());
    session
}

#[test]
fn a_new_message_brings_a_session_back() {
    let message = json!({ "sessionId": "s1", "text": "Again" });
    let queued = json!({ "sessionId": "s1", "text": "Again", "followUp": "queue" });
    let idle = || state(vec![archived("s1")]);
    for (what, method, params) in [
        ("send", SessionsSend::NAME, message.clone()),
        ("queue", "sessions.queue", queued),
    ] {
        let admitted = admit_json(&idle(), method, "c1", params, 2_000).unwrap();
        let next = &admitted.next;
        assert!(!next.archived, "{what}");
        assert_eq!(next.archived_at, None, "{what}");
        assert_eq!(next.archived_by, None, "{what}");
        assert!(admitted.changed.fields, "{what}");
    }
    let command = parse_command(SessionsSend::NAME, message).unwrap();
    let system = CommandContext::system(CommandId("c1".into()), AppId::MINICODE);
    let automation = admit(&idle(), &command, &system, 2_000).unwrap();
    assert!(!automation.next.archived, "an automation's message");
}

fn ctx(id: &str) -> CommandContext {
    CommandContext {
        command_id: CommandId(id.to_owned()),
        owner: AppId::MINICODE,
        client: None,
        user_origin: true,
        queued_message_id: None,
        queued_report_ids: Vec::new(),
        queued_actor: None,
        steer_block_id: None,
        grant: None,
        messages: Vec::new(),
        report_batches: Vec::new(),
        creation: None,
        module: None,
        wake: None,
        sending_id: None,
        follow_up: None,
        pause_queue: false,
        stop_request: None,
    }
}

fn admit_json(
    state: &CoreState,
    method: &str,
    id: &str,
    params: serde_json::Value,
    now: i64,
) -> Result<AdmitOutcome, SessionError> {
    let command = parse_command(method, params).unwrap();
    admit(state, &command, &ctx(id), now)
}

fn send(state: &CoreState, session: &str, id: &str, text: &str, now: i64) -> AdmitOutcome {
    admit_json(
        state,
        SessionsSend::NAME,
        id,
        json!({ "sessionId": session, "text": text }),
        now,
    )
    .unwrap()
}

fn error_of(result: Result<AdmitOutcome, SessionError>) -> BackendError {
    BackendError::from(result.expect_err("the command was admitted"))
}

fn event(event: HarnessEvent) -> HarnessSignal {
    HarnessSignal::Event(event)
}

fn delta(text: &str) -> HarnessSignal {
    event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    })
}

fn approval(request: &str) -> HarnessSignal {
    event(HarnessEvent::ApprovalRequested {
        request_id: RequestId(request.to_owned()),
        title: "Run a command?".to_owned(),
        kind: None,
        call_id: None,
        preview: None,
    })
}

fn settled(outcome: TurnOutcome) -> HarnessSignal {
    HarnessSignal::TurnSettled { outcome }
}

fn notices(value: &HostSession) -> Vec<(String, Option<NoticeKind>)> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) => Some((system.text.clone(), system.notice)),
            _ => None,
        })
        .collect()
}

fn auth_marked(value: &HostSession) -> bool {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::System(system) => Some(system.auth_required),
            _ => None,
        })
        .unwrap_or(false)
}

fn user(value: &HostSession) -> UserBlock {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => Some(user.clone()),
            _ => None,
        })
        .expect("a user block")
}

fn unchanged(decision: &Decision) -> bool {
    decision.next.is_none() && decision.effects.is_empty()
}

fn last_user_block(value: &HostSession) -> UserBlock {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => Some(user.clone()),
            _ => None,
        })
        .unwrap()
}

fn tool_started(call_id: &str, title: &str, status: &str, background: bool) -> HarnessSignal {
    event(HarnessEvent::ToolStarted {
        call_id: call_id.to_owned(),
        title: title.to_owned(),
        kind: Some("execute".to_owned()),
        status: Some(status.to_owned()),
        background,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    })
}

fn tool_row(value: &HostSession, call_id: &str) -> ToolBlock {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Tool(tool) if tool.call_id.as_deref() == Some(call_id) => Some(tool.clone()),
            _ => None,
        })
        .expect("the tool row")
}
