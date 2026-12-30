use std::time::Duration;

use minicode_harness::admission::RotationRequest;
use minicode_harness::api::{HarnessEvent, HarnessSignal, OpenRequest, TurnInput, TurnOutcome};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{
    AssistantBlock, AttrValue, Attributes, Block, CommandReceipt, HostSession, NoticeKind,
    RequestId, UserBlock,
};
use serde_json::Value;

use crate::support::WAIT;
use crate::{Call, ScriptStep, ScriptedHarness};

pub fn user(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        attachments: Vec::new(),
        started_at: None,
        duration_ms: None,
        turn_model: None,
        provider_turn_id: None,
        turn_metrics: None,
        ..UserBlock::default()
    })
}

pub fn assistant(id: &str, text: &str) -> Block {
    Block::Assistant(AssistantBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        streaming: false,
    })
}

pub fn claude_fake(script: Vec<ScriptStep>) -> ScriptedHarness {
    ScriptedHarness::new(script).with_account_provider("claude")
}

pub fn text(value: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageSnapshot {
        text: value.into(),
    }))
}

pub fn tool(id: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolStarted {
        call_id: id.into(),
        title: id.into(),
        kind: Some("execute".into()),
        status: Some("in_progress".into()),
        background: false,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

pub fn ended(id: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolUpdated {
        call_id: id.into(),
        title: None,
        kind: None,
        status: Some("completed".into()),
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

pub fn rotation_request(ids: Vec<String>) -> RotationRequest {
    RotationRequest {
        operation_id: "rotation-test".into(),
        provider: AccountProvider::Claude,
        place_id: "default".into(),
        from_account_id: "old".into(),
        to_account_id: "target".into(),
        session_ids: ids,
    }
}

pub fn continues(value: &HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| {
            matches!(&***block, Block::User(user)
                if user.text == "Continue from where you left off.")
        })
        .count()
}

pub fn mascot(attributes: &Attributes) -> Option<&str> {
    ["app:minicode", "module:agents"]
        .iter()
        .find_map(
            |namespace| match attributes.get(*namespace)?.get("mascot")? {
                AttrValue::Text(mascot) => Some(mascot.as_str()),
                _ => None,
            },
        )
}

pub fn completed() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    })
}

pub fn submits(calls: &[Call]) -> Vec<&TurnInput> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { input, .. } => Some(input),
            _ => None,
        })
        .collect()
}

pub fn ask_approval(request: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ApprovalRequested {
        request_id: RequestId(request.to_owned()),
        title: "Run a command?".to_owned(),
        kind: None,
        call_id: None,
        preview: None,
    }))
}

pub fn awaits_approval(value: &HostSession) -> bool {
    value.session.blocks.iter().any(|block| match &**block {
        Block::Tool(tool) => tool
            .approval
            .as_ref()
            .is_some_and(|approval| approval.decided.is_none()),
        Block::Approval(approval) => approval.decided.is_none(),
        _ => false,
    })
}

pub fn opens(calls: &[Call]) -> Vec<&OpenRequest> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request),
            _ => None,
        })
        .collect()
}

pub fn refused(result: Result<CommandReceipt, BackendError>) -> (ErrorCode, Option<String>) {
    let error = result.expect_err("the command was admitted");
    (error.code, error.reason)
}

pub fn user_ids(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.id.clone()),
            _ => None,
        })
        .collect()
}

pub fn said(value: &HostSession) -> String {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Assistant(assistant) => Some(assistant.text.as_str()),
            _ => None,
        })
        .collect()
}

pub fn notices(value: &HostSession) -> Vec<(String, Option<NoticeKind>)> {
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

pub async fn calls_until(
    harness: &ScriptedHarness,
    what: &str,
    done: impl Fn(&[Call]) -> bool,
) -> Vec<Call> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let calls = harness.calls();
        if done(&calls) {
            return calls;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not within {WAIT:?}; the calls are {calls:#?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn wall_deadline(wait: Duration) -> tokio::sync::oneshot::Receiver<()> {
    let (expire, expired) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let _ = expire.send(());
    });
    expired
}

pub fn with_session_id(mut params: Value, session: &str) -> Value {
    params["sessionId"] = Value::String(session.to_owned());
    params
}

pub async fn parking_clock(test: impl std::future::Future<Output = ()>) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (expired, deadline) = tokio::sync::oneshot::channel();
    let holding = tokio::task::spawn_blocking(move || {
        let _ = entered.send(());
        if held.recv_timeout(WAIT) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = expired.send(());
        }
    });
    ready.await.expect("parking clock ready");
    tokio::select! {
        () = test => {},
        _ = deadline => panic!("idle parking test exceeded its wall deadline"),
    }
    drop(release);
    holding.await.expect("join parking clock");
}
