use minicode_integrations::claude;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::command::parse_command;
use crate::decide::{AdmitOutcome, CommandContext, CoreState, Run, SessionState, admit};
use crate::errors::SessionError;
use minicode_harness::api::{Capabilities, Harness, HarnessDescriptor};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, CommandId};
use minicode_protocol::Method;
use minicode_protocol::sessions::SessionsSend;
use minicode_protocol::sessions::{
    Block, HostProject, HostSession, RuntimeMode, Session, SessionStatus, UserBlock,
};
use minicode_protocol::{AppId, ClientKind, HarnessId};
use minicode_runtime::{ClientInfo, Via};
use minicode_testkit::ScriptedHarness;
use minicode_transcript::models::ModelOverlay;
use serde_json::{Value, json};

pub(crate) const PROJECT: &str = "p1";

pub(crate) fn every_capability() -> Capabilities {
    Capabilities {
        steer: true,
        compact: true,
        access_modes: vec![RuntimeMode::Supervised],
        rewind: true,
        native_commands: true,
        raw_slash_commands: false,
        rewind_by_turn_id: false,
        user_hooks: false,
        builtin_subagents: false,
    }
}

pub(crate) fn descriptor(id: HarnessId, capabilities: Capabilities) -> HarnessDescriptor {
    HarnessDescriptor {
        id,
        capabilities,
        ..ScriptedHarness::new(Vec::new()).descriptor().clone()
    }
}

pub(crate) fn claude_models() -> ModelOverlay {
    ModelOverlay::new(vec![(claude::ID, claude::harness().descriptor().models)])
}

pub(crate) fn value(id: &str, blocks: Vec<Block>) -> HostSession {
    HostSession {
        app: AppId::MINICODE,
        attributes: Default::default(),
        project_id: PROJECT.to_owned(),
        revision: 1,
        run_id: None,
        status: SessionStatus::Idle,
        objectives: Vec::new(),
        created_at: 100,
        updated_at: 100,
        archived: false,
        archived_at: None,
        archived_by: None,
        seen_at: None,
        checkpoint: None,
        auto_worktree_branch: None,
        session: Session {
            id: id.to_owned(),
            harness: claude::ID,
            model: "claude:sonnet-5".to_owned(),
            model_settings: BTreeMap::new(),
            runtime_mode: RuntimeMode::Supervised,
            title: "claude".to_owned(),
            cwd: "/repo".to_owned(),
            busy: false,
            background_tasks: Vec::new(),
            background_agents: 0,
            native_agents: Vec::new(),
            provider_retry: None,
            pending_agent_messages: Vec::new(),
            queued_messages: Vec::new(),
            sending: Vec::new(),
            queue_status: None,
            queue_pause: None,
            uncertain_queue_ids: Vec::new(),
            editing_queued_message_id: None,
            usage_limit: None,
            provider_session_id: None,
            provider_transcript: None,
            handoff: None,
            context: None,
            linked_work_item: None,
            pending_question: None,
            branch: None,
            worktree_cwd: None,
            workspace_mode: None,
            worktree_base: None,
            worktree_removed: false,
            automation_id: None,
            inbox_ask: None,
            blocks: blocks.into_iter().map(Arc::new).collect(),
            parent_session_id: None,
            fallback_disabled: false,
            fallback_models: Vec::new(),
        },
        agent_mode: None,
    }
}

pub(crate) fn state(sessions: Vec<SessionState>) -> CoreState {
    CoreState {
        sessions: sessions
            .into_iter()
            .map(|session| (session.value.session.id.clone(), session))
            .collect(),
        projects: [(
            PROJECT.to_owned(),
            HostProject {
                id: PROJECT.to_owned(),
                cwd: "/repo".to_owned(),
                name: "repo".to_owned(),
                ..HostProject::default()
            },
        )]
        .into(),
        harnesses: [(claude::ID, descriptor(claude::ID, every_capability()))].into(),
        models: claude_models(),
        ..CoreState::default()
    }
}

pub(crate) fn user_block(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        ..UserBlock::default()
    })
}

pub(crate) fn admit_json(
    state: &CoreState,
    method: &str,
    id: &str,
    params: Value,
    now: i64,
) -> Result<AdmitOutcome, SessionError> {
    let command = parse_command(method, params)?;
    admit(state, &command, &ctx(id, None), now)
}

pub(crate) fn client(id: &str) -> ClientInfo {
    ClientInfo {
        id: ClientId(id.to_owned()),
        kind: ClientKind::Desktop,
        name: id.to_owned(),
        app: Some(AppId::MINICODE),
        features: Vec::new(),
        connected_at: 0,
        focused_at: None,
        window: None,
        via: Via::Socket,
        device: None,
    }
}

pub(crate) fn ctx(id: &str, client: Option<&str>) -> CommandContext {
    CommandContext {
        command_id: CommandId(id.to_owned()),
        owner: AppId::MINICODE,
        client: client.map(self::client),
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

pub(crate) fn admit_as(
    core: &CoreState,
    method: &str,
    ctx: &CommandContext,
    mut params: Value,
) -> Result<AdmitOutcome, SessionError> {
    params["sessionId"] = json!("s1");
    let command = parse_command(method, params)?;
    admit(core, &command, ctx, 2_000)
}

pub(crate) fn refused(result: Result<AdmitOutcome, SessionError>) -> (ErrorCode, Option<String>) {
    let error = BackendError::from(result.expect_err("refused"));
    (error.code, error.reason)
}

pub(crate) fn running(id: &str) -> (SessionState, String) {
    let idle = state(vec![SessionState::saved(value(id, Vec::new()))]);
    let params = json!({ "sessionId": id, "text": "Work" });
    let outcome = admit_json(&idle, SessionsSend::NAME, "u1", params, 1_000).expect("the send");
    let run = outcome.next.run_id.clone().expect("a run");
    let mut next = SessionState::saved(outcome.next);
    next.run = Some(Run::new(run.clone()));
    (next, run)
}

pub(crate) fn committed(outcome: &AdmitOutcome) -> SessionState {
    SessionState::saved(outcome.next.clone())
}
