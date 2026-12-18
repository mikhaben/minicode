use std::time::Duration;

use minicode_client::Step;
use minicode_harness::api::{
    Admission, HarnessError, HarnessEvent, HarnessSignal, InteractionReply, PermissionDecision,
    ResumeRef, TurnOutcome, UserQuestionReply,
};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::HarnessId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    ApprovalDecision, Block, CommandReceipt, HostSession, NoticeKind, QuestionReply, RequestId,
    SessionAnswerParams, SessionApproveParams, SessionCreateParams, SessionMessage, SessionStatus,
    SessionSync, SessionTopic, SessionTopicParams, SessionView, SessionsAnswer, SessionsApprove,
    SessionsCancel, SessionsCreate, SessionsSend, TasksBlock, UserQuestion, UserQuestionOption,
};
use minicode_runtime::ReserveOutcome;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::park::{BACKGROUND_PARK_CAP, HARNESS_IDLE_PARK};
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Host, fields, saved_at};
use super::{
    ask_approval, awaits_approval, completed, notices, opens, said, submits, turn_state, user_ids,
};
use crate::client::SchemaCheck;
use crate::support::pause::{self, reached, release, release_each};
use crate::support::test_module::WAIT;

mod background_work;
mod creates;
mod failures;
mod interleavings;
mod late_open;
mod questions;
mod warm;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn emit(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn delta(text: &str) -> ScriptStep {
    emit(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    })
}

fn settle(outcome: TurnOutcome) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled { outcome })
}

fn responds(calls: &[Call]) -> Vec<&InteractionReply> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Respond { reply, .. } => Some(reply),
            _ => None,
        })
        .collect()
}

fn stopped(calls: &[Call]) -> usize {
    calls
        .iter()
        .filter(|call| matches!(call, Call::Park { .. } | Call::Close { .. }))
        .count()
}

fn parked(calls: &[Call]) -> bool {
    calls.iter().any(|call| matches!(call, Call::Park { .. }))
}

fn idle(value: &HostSession) -> bool {
    value.status == SessionStatus::Idle
}

fn conflict_reason(result: Result<CommandReceipt, BackendError>) -> (ErrorCode, Option<String>) {
    let error = result.expect_err("the command was admitted");
    (error.code, error.reason)
}

async fn revision(fixture: &Fixture, session: &str) -> u64 {
    let rows = fixture
        .rows(&format!(
            "SELECT revision FROM sessions WHERE id = '{session}'"
        ))
        .await;
    rows[0][0].as_deref().unwrap().parse().unwrap()
}

async fn approve(
    engine: &Engine,
    id: &str,
    session: &str,
    run: &str,
    request: &str,
    decision: &str,
) -> Result<CommandReceipt, BackendError> {
    let params = json!({ "sessionId": session, "runId": run, "requestId": request,
        "decision": decision });
    engine.command(SessionsApprove::NAME, id, params).await
}

pub(super) async fn parking_clock(test: impl std::future::Future<Output = ()>) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (expired, deadline) = tokio::sync::oneshot::channel();
    let holding = tokio::task::spawn_blocking(move || {
        let _ = entered.send(());
        if held.recv_timeout(crate::support::daemon::DAEMON_WAIT)
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            let _ = expired.send(());
        }
    });
    ready.await.unwrap();
    tokio::select! {
        () = test => {},
        _ = deadline => panic!("idle parking test exceeded its wall deadline"),
    }
    drop(release);
    holding.await.unwrap();
}

pub(super) async fn parking_tick(engine: &Engine, start: tokio::time::Instant, at: Duration) {
    tokio::time::advance(start + at - tokio::time::Instant::now()).await;
    tokio::task::yield_now().await;
    engine.core().rotation_pending().await.unwrap();
}

async fn parking_finished(engine: &Engine) {
    parking_count(engine, 1).await;
}

async fn parking_count(engine: &Engine, count: usize) {
    let mut progress = engine.module.api().rotation_changes();
    loop {
        progress.borrow_and_update();
        if stopped(&engine.harness.calls()) >= count {
            return;
        }
        progress.changed().await.unwrap();
    }
}

fn create_params(fixture: &Fixture, message: Option<SessionMessage>) -> SessionCreateParams {
    SessionCreateParams {
        app: None,
        project_id: fixture.project.id.clone(),
        harness: HarnessId::new("claude"),
        model: "claude:sonnet-5".to_owned(),
        model_settings: Default::default(),
        runtime_mode: minicode_protocol::sessions::RuntimeMode::Supervised,
        initial_message: message,
        presentation: None,
        worktree_cwd: None,
        auto_worktree_branch: None,
        agent_mode: None,
        objectives: None,
        attributes: Default::default(),
        fallback_disabled: false,
        fallback_models: Vec::new(),
    }
}

fn message(text: &str) -> SessionMessage {
    SessionMessage {
        text: text.to_owned(),
        attachments: Vec::new(),
        presentation: None,
        undo_ms: None,
    }
}
