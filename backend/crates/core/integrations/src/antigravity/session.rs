use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::process::ChildStdout;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::acp::{self, AgentCapabilities, Selector, SessionConfig};
use super::commands::{self, LastCommands};
use super::core::{Admitting, BUSY, Core, PermissionReply, TurnState};
use super::gates::{self, GateTracker};
use super::images::ImageTracker;
use super::managed::{self, Login};
use super::policy::{AUTO_CLI_HINT, LEFT_AUTO_CLI_HINT, enforceable, instructions_for};
use super::session_config::{Configuring, admissible, apply_config, apply_reply};
use super::session_parts::{
    CLOSE_TIMEOUT, Fork, NAME, PoisonedConversations, Reopen, SETUP_TIMEOUT, attachment_block,
    authenticate_with_key, fork_session, new_session, reopen, separated_prefix, setup_error, text,
};
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, ExitReceipt, FreshReason, HarnessError, HarnessSession,
    HarnessSignal, InteractionReply, OpenRequest, OpenedSession, SIGNAL_CHANNEL_CAPACITY,
    SessionControl, SteerInput, SteerOutcome, TurnConfig, TurnInput, TurnOutcome, apply_grant_env,
};
use minicode_harness::shared::driver::{self, Codec, Driven, Outlet};
use minicode_harness::shared::jsonrpc::{
    Incoming, RpcClient, RpcError, RpcId, RpcOptions, with_timeout,
};
use minicode_harness::shared::objectives::{Delivery, Objectives};
use minicode_harness::shared::output_tail::{Tail, exit_message};
use minicode_harness::shared::rpc_child::{RpcPipes, rpc_pipes};
use minicode_kernel::EnvMap;
use minicode_kernel::lock;
use minicode_platform::process::{CommandSpec, ExitInfo};
use minicode_protocol::sessions::{RequestId, RuntimeMode};

const PROMPT_ACK_TIMEOUT: Duration = Duration::from_secs(300);

const COMPACT_COMMAND: &str = "/compact";
const NOTHING_TO_COMPACT: &str = "Antigravity has no conversation to compact yet";
pub(crate) const UNENFORCEABLE: &str = "access_mode_unenforceable";

pub(super) async fn open(
    req: OpenRequest,
    poisoned: PoisonedConversations,
    last_commands: LastCommands,
) -> Result<OpenedSession, HarnessError> {
    let mut env = req.env.clone();
    if let Some(grant) = &req.grant {
        apply_grant_env(&mut env, grant);
    }
    let launch = managed::launch(&env).await?;
    enforceable(&launch.env, launch.app_dir, req.config.runtime_mode).await?;
    let spec = CommandSpec {
        program: req.binary.clone(),
        args: launch.args.clone(),
        cwd: req.cwd.clone(),
        env: launch.env.clone(),
    };
    let child = minicode_platform::process::spawn(spec, &req.guard)
        .map_err(minicode_harness::shared::spawn_error)?;
    let identity = child.identity().clone();
    let (stdin, stdout, stderr, handle) = child.into_parts();
    let stdin = stdin.ok_or_else(|| HarnessError::Spawn {
        message: "agy started without a stdin pipe".into(),
    })?;
    let RpcPipes {
        rpc,
        incoming,
        stdout: pipe_tx,
    } = rpc_pipes(
        stdin,
        RpcOptions {
            header: true,
            label: "antigravity",
            incoming_capacity: SIGNAL_CHANNEL_CAPACITY,
        },
    );
    let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let (exit_tx, exit_rx) = watch::channel(None);
    let shared = Arc::new(Shared {
        core: Mutex::new(Core::new(req.config.runtime_mode, req.cwd.clone())),
        gates: Mutex::new(GateTracker::new(req.edits.clone(), rpc.clone())),
        rpc,
        wake: Notify::new(),
        progress: Notify::new(),
        stop: req.terminate.child_token(),
        exit: exit_rx,
        last_output: Mutex::new(None),
        capabilities: Mutex::new(AgentCapabilities::default()),
        running: Mutex::new(Running {
            instructions: req.instructions.clone(),
            instructions_due: false,
            has_cli: req.grant.is_some(),
            auto_cli_hint_active: false,
        }),
        objectives: Mutex::new(Objectives::seeded(req.objectives_delivered.clone())),
        commands: Mutex::new(HashMap::new()),
        last_commands,
        images: ImageTracker::new(&launch.env, req.media.clone(), req.session_id.clone()),
        configuring: Mutex::new(HashMap::new()),
        env: launch.env,
        app_dir: launch.app_dir,
        login: launch.login,
        poisoned,
    });
    let codec = AcpCodec {
        failure: None,
        shared: Arc::clone(&shared),
        copy: Some(Box::pin(copy(stdout, pipe_tx))),
        incoming,
        incoming_open: true,
        exit: exit_tx,
    };
    let driven = Driven {
        handle,
        stderr,
        stop: shared.stop.clone(),
        signals,
        tail: Tail::default(),
    };
    tokio::spawn(tracing::Instrument::in_current_span(driver::drive(
        driven, codec,
    )));
    match setup(&shared, &req).await {
        Ok(continuity) => Ok(OpenedSession {
            session: Arc::new(AcpSession {
                _stop_on_drop: shared.stop.clone().drop_guard(),
                shared,
            }),
            signals: signals_rx,
            process: Some(identity),
            continuity,
        }),
        Err(error) => {
            shared.stop.cancel();
            let _ = driver::wait_exit(&shared.exit).await;
            let output = lock(&shared.last_output).take();
            Err(match (error, output) {
                (HarnessError::Spawn { message }, Some(output)) => HarnessError::Spawn {
                    message: format!("{message}: {output}"),
                },
                (HarnessError::StartTimedOut { message }, Some(output)) => {
                    HarnessError::StartTimedOut {
                        message: format!("{message}\n\nRecent Antigravity output:\n{output}"),
                    }
                }
                (error, _) => error,
            })
        }
    }
}

async fn copy(stdout: ChildStdout, pipe: DuplexStream) {
    let (mut stdout, mut pipe) = (stdout, pipe);
    let _ = tokio::io::copy(&mut stdout, &mut pipe).await;
}

async fn setup(shared: &Arc<Shared>, req: &OpenRequest) -> Result<Continuity, HarnessError> {
    let mut initialize = acp::initialize_params();
    initialize["clientCapabilities"]["elicitation"] = json!({"form":{}});
    let initialized = shared
        .request("initialize", initialize, SETUP_TIMEOUT)
        .await
        .map_err(setup_error)?;
    match acp::protocol_version(&initialized) {
        Some(acp::PROTOCOL_VERSION) => {}
        found => {
            return Err(HarnessError::VersionUnsupported {
                found: found.map_or_else(|| "none".to_owned(), |v| format!("ACP {v}")),
                supported: format!("ACP {}", acp::PROTOCOL_VERSION),
            });
        }
    }
    let capabilities = acp::capabilities(&initialized);
    *lock(&shared.capabilities) = capabilities.clone();
    if shared.login == Login::ApiKey {
        authenticate_with_key(shared).await?;
    }
    let params = acp::session_params(&req.cwd, None);
    let mut new_params = params.clone();
    let new_instructions = instructions_for(
        req.instructions.as_deref(),
        req.grant.is_some(),
        req.config.runtime_mode,
    );
    if capabilities.system_prompt_append
        && let Some(text) = &new_instructions
    {
        new_params["_meta"] = json!({"antigravity": {"systemPrompt": {"append": text}}});
    }
    let mut notice = None;
    let (session, result, continuity) = match (&req.resume, &req.fork_from) {
        (None, None) => {
            let (session, result) = new_session(shared, &new_params).await?;
            (session, result, Continuity::FirstStart)
        }
        (None, Some(source)) => match fork_session(shared, &capabilities, &params, &source.0).await
        {
            Ok((session, result)) => (session, result, Continuity::Resumed),
            Err(Fork::Failed(error)) => return Err(error),
            Err(Fork::Fallback) => {
                let (session, result) = new_session(shared, &new_params).await?;
                let reason = if capabilities.fork && capabilities.resume {
                    FreshReason::ConversationMissing
                } else {
                    FreshReason::ResumeFailed
                };
                (session, result, Continuity::Fresh { reason })
            }
        },
        (Some(resume), _) => match reopen(shared, &capabilities, &params, &resume.0).await {
            Ok(result) => (resume.0.clone(), result, Continuity::Resumed),
            Err(Reopen::Failed(error)) => return Err(error),
            Err(Reopen::Missing(reason)) => {
                if req.resume_required {
                    return Err(HarnessError::ConversationLost {
                        message: format!(
                            "Antigravity can't reopen conversation {}: {reason}",
                            resume.0
                        ),
                    });
                }
                if !req.resume_empty {
                    notice = Some(format!(
                        "Antigravity couldn't reopen conversation {} ({reason}), so a new conversation started.",
                        resume.0
                    ));
                }
                let (session, result) = new_session(shared, &new_params).await?;
                let reason = if capabilities.resume || capabilities.load {
                    FreshReason::ConversationMissing
                } else {
                    FreshReason::ResumeFailed
                };
                (session, result, Continuity::Fresh { reason })
            }
        },
    };
    let native_instructions =
        continuity != Continuity::Resumed && capabilities.system_prompt_append;
    {
        let mut running = lock(&shared.running);
        running.instructions_due = new_instructions.is_some() && !native_instructions;
        running.auto_cli_hint_active =
            native_instructions && running.has_cli && req.config.runtime_mode == RuntimeMode::Auto;
    }
    {
        let mut core = shared.core();
        core.session = Some(session.clone());
        core.config = SessionConfig::read(&result);
        core.conversing = continuity == Continuity::Resumed && !req.resume_empty;
    }
    apply_config(shared, &session, &req.config).await?;
    let model = shared
        .core()
        .config
        .model
        .as_ref()
        .and_then(Selector::reported)
        .map(str::to_owned);
    {
        let mut objectives = lock(&shared.objectives);
        if continuity != Continuity::Resumed
            && let Some(signal) = objectives.clear()
        {
            shared.core().push(signal);
        }
    }
    shared.core().bind(session, model, notice);
    shared.wake.notify_one();
    Ok(continuity)
}

struct Running {
    instructions: Option<String>,
    instructions_due: bool,
    has_cli: bool,
    auto_cli_hint_active: bool,
}

struct PreparedPrompt {
    blocks: Vec<Value>,
    sent_instructions: bool,
    auto_cli_hint_active: Option<bool>,
}

pub(super) struct Shared {
    core: Mutex<Core>,
    gates: Mutex<GateTracker>,
    pub(super) rpc: RpcClient,
    wake: Notify,
    progress: Notify,
    pub(super) stop: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    last_output: Mutex<Option<String>>,
    capabilities: Mutex<AgentCapabilities>,
    running: Mutex<Running>,
    objectives: Mutex<Objectives>,
    commands: Mutex<HashMap<String, HashSet<String>>>,
    last_commands: LastCommands,
    images: ImageTracker,
    pub(super) configuring: Mutex<HashMap<u64, Configuring>>,
    pub(super) env: EnvMap,
    pub(super) app_dir: &'static str,
    login: Login,
    poisoned: PoisonedConversations,
}

impl Shared {
    pub(super) fn core(&self) -> MutexGuard<'_, Core> {
        lock(&self.core)
    }

    pub(super) fn is_poisoned(&self, id: &str) -> bool {
        self.poisoned.contains(id)
    }

    pub(super) async fn request(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, RpcError> {
        let call = self.rpc.call(method, params)?;
        tokio::select! {
            outcome = with_timeout(call, method, limit) => outcome,
            () = self.stop.cancelled() => Err(RpcError::Closed { method: method.to_owned() }),
        }
    }

    fn flush(&self) {
        self.wake.notify_one();
        self.progress.notify_waiters();
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

struct AcpSession {
    shared: Arc<Shared>,
    _stop_on_drop: DropGuard,
}

#[async_trait]
impl HarnessSession for AcpSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.submit_with_stop(input, CancellationToken::new()).await
    }

    async fn submit_with_stop(&self, input: TurnInput, stop: CancellationToken) -> Admission {
        let shared = &self.shared;
        let Some(session) = shared.core().session.clone() else {
            return Admission::rejected("Antigravity has no open session");
        };
        if shared.poisoned.contains(&session) {
            return Admission::rejected_by(HarnessError::ConversationLost {
                message: "Antigravity conversation can no longer be continued.".into(),
            });
        }
        {
            let mut core = shared.core();
            if stop.is_cancelled() {
                return Admission::rejected_by(HarnessError::Cancelled);
            }
            if core.busy() || core.admitting.is_some() {
                return Admission::rejected(BUSY);
            }
            core.admitting = Some(Admitting {
                run_id: Some(input.run_id.clone()),
                stopped: false,
            });
        }
        let configured = apply_config(shared, &session, &input.config).await;
        let bare_command =
            commands::is_bare_slash_command(&input.text) && input.attachments.is_empty();
        let delivery = (!bare_command)
            .then(|| lock(&shared.objectives).change(&input.text, input.objectives.as_deref()))
            .flatten();
        let prepared = configured.and_then(|()| self.prompt(&session, &input, delivery.as_ref()));
        if prepared.is_ok() {
            shared.images.begin_turn(&session).await;
        }
        let (seq, sent_instructions, auto_cli_hint_active) = {
            let mut core = shared.core();
            if core
                .admitting
                .take()
                .is_some_and(|admitting| admitting.stopped)
                || stop.is_cancelled()
            {
                shared.images.clear_turn();
                return Admission::rejected_by(HarnessError::Cancelled);
            }
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    shared.images.clear_turn();
                    return Admission::rejected_by(error);
                }
            };
            if let Err(error) = admissible(&core.config, input.config.runtime_mode) {
                shared.images.clear_turn();
                return Admission::rejected_by(error);
            }
            let seq = core.begin();
            match shared.rpc.call_in_order(
                "session/prompt",
                json!({"sessionId": session, "prompt": prepared.blocks}),
            ) {
                Ok(rpc) => {
                    core.prompting(seq, rpc, input.run_id);
                    (
                        seq,
                        prepared.sent_instructions,
                        prepared.auto_cli_hint_active,
                    )
                }
                Err(error) => {
                    core.withdraw(seq);
                    shared.images.clear_turn();
                    return Admission::rejected(format!("agy did not take the prompt: {error}"));
                }
            }
        };
        let admission = self.acknowledged(seq).await;
        if admission == Admission::Accepted {
            if sent_instructions || auto_cli_hint_active.is_some() {
                let mut running = lock(&shared.running);
                if sent_instructions {
                    running.instructions_due = false;
                }
                if let Some(active) = auto_cli_hint_active {
                    running.auto_cli_hint_active = active;
                }
            }
            if let Some(delivery) = delivery {
                let signal = lock(&shared.objectives).accepted(delivery);
                shared.core().push(signal);
                shared.flush();
            }
        }
        admission
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        let shared = &self.shared;
        if shared.stop.is_cancelled() {
            return Ok(Admission::rejected_by(HarnessError::Cancelled));
        }
        let session = match shared.core().steerable() {
            Ok(session) => session,
            Err(reason) => return Ok(Admission::rejected(reason)),
        };
        let blocks = match self.steer_blocks(&session, &input) {
            Ok(blocks) => blocks,
            Err(error) => return Ok(Admission::rejected_by(error)),
        };
        let mut core = shared.core();
        if shared.stop.is_cancelled() {
            return Ok(Admission::rejected_by(HarnessError::Cancelled));
        }
        let session = match core.steerable() {
            Ok(session) => session,
            Err(reason) => return Ok(Admission::rejected(reason)),
        };
        match shared.rpc.call_in_order(
            "session/prompt",
            json!({"sessionId": session, "prompt": blocks}),
        ) {
            Ok(rpc) => {
                core.add_steer(rpc);
                Ok(Admission::Accepted)
            }
            Err(error) => Ok(Admission::rejected(format!(
                "agy did not take the steer: {error}"
            ))),
        }
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        match op {
            SessionControl::Compact { config, .. } | SessionControl::IdleCompact { config, .. } => {
                Ok(ControlOutcome::Compaction(self.compact(&config).await))
            }
            other => Err(HarnessError::Unsupported {
                operation: other.name(),
            }),
        }
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.stop_turn(None)
    }

    async fn interrupt_work(&self, run_id: Option<&str>) -> Result<(), HarnessError> {
        run_id.map_or(Ok(()), |id| self.stop_turn(Some(id)))
    }

    fn validate_answer(
        &self,
        request: &RequestId,
        reply: &minicode_harness::api::UserQuestionReply,
    ) -> Result<(), HarnessError> {
        self.shared.core().validate_answer(request, reply)
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        let sent = {
            let mut core = self.shared.core();
            let reply = core.reply_interaction(&request, &reply)?;
            lock(&self.shared.gates).on_user_reply(reply.approval, reply.rpc, reply.answer)
        };
        self.shared.flush();
        sent
    }

    async fn close(&self) -> ExitReceipt {
        let close_session = if self.shared.exit.borrow().is_some() {
            None
        } else {
            let can_close = lock(&self.shared.capabilities).close;
            can_close
                .then(|| self.shared.core().session.clone())
                .flatten()
        };
        if let Some(session_id) = close_session {
            let _ = self
                .shared
                .request(
                    "session/close",
                    json!({"sessionId": session_id}),
                    CLOSE_TIMEOUT,
                )
                .await;
        }
        self.shared.stop.cancel();
        driver::wait_exit(&self.shared.exit).await
    }
}

impl AcpSession {
    async fn compact(&self, config: &TurnConfig) -> Admission {
        let shared = &self.shared;
        let session = {
            let mut core = shared.core();
            let Some(session) = core.session.clone().filter(|_| core.conversing) else {
                return Admission::rejected(NOTHING_TO_COMPACT);
            };
            if core.busy() || core.admitting.is_some() {
                return Admission::rejected(BUSY);
            }
            core.admitting = Some(Admitting {
                run_id: None,
                stopped: false,
            });
            session
        };
        let configured = apply_config(shared, &session, config).await;
        let mut core = shared.core();
        if core
            .admitting
            .take()
            .is_some_and(|admitting| admitting.stopped)
            || shared.stop.is_cancelled()
        {
            return Admission::rejected_by(HarnessError::Cancelled);
        }
        if let Err(error) = configured.and_then(|()| admissible(&core.config, config.runtime_mode))
        {
            return Admission::rejected_by(error);
        }
        shared.images.clear_turn();
        let seq = core.begin_compact();
        match shared.rpc.call_in_order(
            "session/prompt",
            json!({"sessionId": session, "prompt": [text(COMPACT_COMMAND)]}),
        ) {
            Ok(rpc) => {
                core.compact_sent(rpc);
                Admission::Accepted
            }
            Err(error) => {
                core.withdraw(seq);
                Admission::rejected(format!("agy did not take the compaction: {error}"))
            }
        }
    }

    fn stop_turn(&self, run_id: Option<&str>) -> Result<(), HarnessError> {
        let result = {
            let mut core = self.shared.core();
            if !core.busy() || run_id.is_some_and(|id| !core.prompting_run(id)) {
                if let Some(admitting) = core.admitting.as_mut().filter(|admitting| {
                    run_id
                        .zip(admitting.run_id.as_deref())
                        .is_none_or(|(stopping, own)| stopping == own)
                }) {
                    admitting.stopped = true;
                    drop(core);
                    minicode_kernel::testing::pause("antigravity.stop_before_prompt");
                }
                return Ok(());
            }
            for (rpc, answer) in core.cancel(Instant::now()) {
                let _ = gates::respond_or_fail(&self.shared.rpc, &rpc, answer);
            }
            lock(&self.shared.gates).cancel_open();
            core.session.as_ref().map_or(Ok(()), |session| {
                self.shared
                    .rpc
                    .notify("session/cancel", Some(json!({"sessionId": session})))
            })
        };
        self.shared.flush();
        result.map_err(|error| HarnessError::Protocol {
            message: format!("agy did not take Stop: {error}"),
        })
    }

    fn known_commands(&self, session: &str) -> Option<HashSet<String>> {
        lock(&self.shared.commands)
            .get(session)
            .cloned()
            .or_else(|| self.shared.last_commands.snapshot())
    }

    fn prompt(
        &self,
        session: &str,
        input: &TurnInput,
        delivery: Option<&Delivery>,
    ) -> Result<PreparedPrompt, HarnessError> {
        let mut blocks = Vec::new();
        let mut sent_instructions = false;
        let mut auto_cli_hint_active = None;
        let known = self.known_commands(session);
        let bare_command =
            commands::is_bare_slash_command(&input.text) && input.attachments.is_empty();
        if !bare_command {
            let running = lock(&self.shared.running);
            let in_auto = input.config.runtime_mode == RuntimeMode::Auto;
            if running.instructions_due {
                if let Some(instructions) = instructions_for(
                    running.instructions.as_deref(),
                    running.has_cli,
                    input.config.runtime_mode,
                ) {
                    let safe = commands::neutralize_text(&instructions, known.as_ref());
                    blocks.push(text(&separated_prefix(&safe)));
                }
                sent_instructions = true;
                auto_cli_hint_active = Some(running.has_cli && in_auto);
            } else if running.has_cli && in_auto && !running.auto_cli_hint_active {
                blocks.push(text(&separated_prefix(AUTO_CLI_HINT)));
                auto_cli_hint_active = Some(true);
            } else if running.has_cli && !in_auto && running.auto_cli_hint_active {
                blocks.push(text(&separated_prefix(LEFT_AUTO_CLI_HINT)));
                auto_cli_hint_active = Some(false);
            }
        }
        if let Some(delivery) = delivery {
            let safe = commands::neutralize_text(&delivery.text, known.as_ref());
            blocks.push(text(&separated_prefix(&safe)));
        }
        let image = lock(&self.shared.capabilities).image;
        for attachment in &input.attachments {
            blocks.push(attachment_block(attachment, image, known.as_ref())?);
        }
        let body = if input.text.trim().is_empty() && !input.attachments.is_empty() {
            minicode_harness::shared::attachments::ATTACHMENT_ONLY_PROMPT.to_owned()
        } else {
            commands::neutralize_prompt_text(&input.text, known.as_ref())
        };
        blocks.push(text(&body));
        Ok(PreparedPrompt {
            blocks,
            sent_instructions,
            auto_cli_hint_active,
        })
    }

    fn steer_blocks(&self, session: &str, input: &SteerInput) -> Result<Vec<Value>, HarnessError> {
        let mut blocks = Vec::new();
        let known = self.known_commands(session);
        let image = lock(&self.shared.capabilities).image;
        for attachment in &input.attachments {
            blocks.push(attachment_block(attachment, image, known.as_ref())?);
        }
        let body = if input.text.trim().is_empty() && !input.attachments.is_empty() {
            minicode_harness::shared::attachments::ATTACHMENT_ONLY_PROMPT.to_owned()
        } else {
            commands::neutralize_prompt_text(&input.text, known.as_ref())
        };
        blocks.push(text(&body));
        Ok(blocks)
    }

    async fn acknowledged(&self, seq: u64) -> Admission {
        let shared = &self.shared;
        let deadline = tokio::time::Instant::now() + PROMPT_ACK_TIMEOUT;
        loop {
            let progress = shared.progress.notified();
            tokio::pin!(progress);
            progress.as_mut().enable();
            let state = shared.core().state(seq);
            match state {
                TurnState::Acked => return Admission::Accepted,
                TurnState::Refused(error) => {
                    if matches!(error, HarnessError::ConversationLost { .. })
                        && let Some(session) = shared.core().session.clone()
                    {
                        shared.poisoned.remember(&session);
                    }
                    return Admission::rejected_by(error);
                }
                TurnState::Gone => {
                    return Admission::Unknown {
                        reason: "agy exited before it acknowledged the prompt".into(),
                    };
                }
                TurnState::Waiting => {}
            }
            tokio::select! {
                () = progress => {}
                () = tokio::time::sleep_until(deadline) => {
                    return Admission::Unknown {
                        reason: format!(
                            "agy did not acknowledge the prompt within {} s (antigravity_prompt_ack={} s)",
                            PROMPT_ACK_TIMEOUT.as_secs(),
                            PROMPT_ACK_TIMEOUT.as_secs()
                        ),
                    };
                }
                () = shared.stop.cancelled() => {
                    return Admission::Unknown { reason: "the session stopped".into() };
                }
            }
        }
    }
}

type Copy = Pin<Box<dyn Future<Output = ()> + Send>>;

struct AcpCodec {
    failure: Option<HarnessError>,
    shared: Arc<Shared>,
    copy: Option<Copy>,
    incoming: mpsc::Receiver<Incoming>,
    incoming_open: bool,
    exit: watch::Sender<Option<ExitReceipt>>,
}

enum Input {
    Wake,
    Tick,
    Failed(RpcError),
    Notification(String, Value),
    Request(RpcId, String, Value),
    Response(u64, Result<Value, RpcError>),
}

impl Codec for AcpCodec {
    type Input = Input;

    fn writer_failure(
        &self,
    ) -> Pin<Box<dyn Future<Output = minicode_harness::shared::line_client::CallError> + Send>>
    {
        let rpc = self.shared.rpc.clone();
        Box::pin(async move { rpc.failure().await })
    }

    fn failed(&mut self, error: HarnessError) {
        self.failure = Some(error);
    }

    async fn next(&mut self) -> Option<Input> {
        loop {
            if self.copy.is_none() && !self.incoming_open {
                gates::drain(&self.shared.gates).await;
                return None;
            }
            let deadline = self.shared.core().deadline();
            tokio::select! {
                biased;
                () = self.shared.wake.notified() => return Some(Input::Wake),
                () = driver::sleep_until(deadline) => return Some(Input::Tick),
                message = self.incoming.recv(), if self.incoming_open => match message {
                    Some(Incoming::Notification { method, params }) => {
                        return Some(Input::Notification(method, params));
                    }
                    Some(Incoming::Request { id, method, params }) => {
                        return Some(Input::Request(id, method, params));
                    }
                    Some(Incoming::Response { id, result }) => {
                        return Some(Input::Response(id, result));
                    }
                    Some(Incoming::Failed { error }) => return Some(Input::Failed(error)),
                    Some(Incoming::Closed { .. }) | None => self.incoming_open = false,
                },
                () = copied(&mut self.copy), if self.copy.is_some() => self.copy = None,
            }
        }
    }

    async fn handle(&mut self, input: Input, out: &mut Outlet<'_>) -> bool {
        let shared = Arc::clone(&self.shared);
        match input {
            Input::Failed(error) => {
                self.failed(match error {
                    RpcError::LimitExceeded(limit) => HarnessError::LimitExceeded(limit),
                    other => HarnessError::Protocol {
                        message: other.to_string(),
                    },
                });
                return false;
            }
            Input::Wake => {}
            Input::Tick => {
                let stalled = shared.core().tick(Instant::now());
                if let Some(error) = stalled {
                    self.failed(error);
                    return false;
                }
            }
            Input::Response(rpc, result) => {
                let answers = {
                    let mut core = shared.core();
                    match core.prompt_seq(rpc) {
                        Some(seq) => core.prompt_done_rpc(seq, rpc, result, now_ms()),
                        None => {
                            if let Some(call) = lock(&shared.configuring).remove(&rpc) {
                                let applied = result
                                    .map(|reply| apply_reply(&mut core.config, &call, &reply));
                                let _ = call.applied.send(applied);
                            }
                            Vec::new()
                        }
                    }
                };
                for (rpc, answer) in answers {
                    let _ = gates::respond_or_fail(&shared.rpc, &rpc, answer);
                }
                if shared.core().take_compacted() {
                    let mut running = lock(&shared.running);
                    running.instructions_due = true;
                    running.auto_cli_hint_active = false;
                }
            }
            Input::Notification(method, params) => {
                if method == "session/update" {
                    if let Some(session_id) = acp::str_field(&params, "sessionId")
                        && let Some(update) = params.get("update")
                        && acp::str_field(update, "sessionUpdate")
                            == Some("available_commands_update")
                    {
                        let names = commands::parse_raw_command_names(update);
                        shared.last_commands.remember(&names);
                        lock(&shared.commands).insert(session_id.to_owned(), names);
                    }
                    let stopped = {
                        let mut core = shared.core();
                        let forward = !core.muted
                            && acp::str_field(&params, "sessionId") == core.session.as_deref()
                            && params.get("update").is_some_and(|u| {
                                matches!(
                                    acp::str_field(u, "sessionUpdate"),
                                    Some("tool_call" | "tool_call_update")
                                )
                            });
                        core.update(&params, now_ms());
                        if forward && let Some(update) = params.get("update") {
                            lock(&shared.gates).on_tool_update(update);
                        }
                        let stopped = core
                            .stop_if_mode_unenforced(Instant::now())
                            .map(|answers| (core.session.clone(), answers));
                        if stopped.is_some() {
                            lock(&shared.gates).cancel_open();
                        }
                        stopped
                    };
                    if let Some((session, answers)) = stopped {
                        for (rpc, answer) in answers {
                            let _ = gates::respond_or_fail(&shared.rpc, &rpc, answer);
                        }
                        if let Some(session) = session {
                            let _ = shared
                                .rpc
                                .notify("session/cancel", Some(json!({"sessionId": session})));
                        }
                    }
                }
            }
            Input::Request(id, method, params) => match method.as_str() {
                "session/request_permission" => {
                    let mut core = shared.core();
                    let reply = core.permission(id.clone(), &params);
                    let tool = params.get("toolCall").unwrap_or(&Value::Null);
                    let mut gates = lock(&shared.gates);
                    match reply {
                        PermissionReply::Answer(answer)
                            if answer.pointer("/outcome/outcome").and_then(Value::as_str)
                                == Some("selected") =>
                        {
                            gates.on_auto_allow(tool, id, answer);
                        }
                        PermissionReply::Answer(answer) => {
                            gates.on_refused_permission(tool, id, answer);
                        }
                        PermissionReply::Asked => {
                            gates.on_ask_permission(tool);
                        }
                    }
                }
                "elicitation/create" => {
                    let reply = shared.core().elicitation(id.clone(), &params);
                    if let PermissionReply::Answer(answer) = reply {
                        let _ = gates::respond_or_fail(&shared.rpc, &id, answer);
                    }
                }
                _ => {
                    let _ = shared.rpc.respond_error(
                        &id,
                        acp::METHOD_NOT_FOUND,
                        &format!("Minicode does not serve {method}"),
                    );
                }
            },
        }
        shared.progress.notify_waiters();
        let (mut outbox, poisoned_session) = {
            let mut core = shared.core();
            let outbox = core.take_outbox();
            let lost = outbox.iter().any(|signal| {
                matches!(
                    signal,
                    HarnessSignal::TurnSettled {
                        outcome: TurnOutcome::FailedBy {
                            cause: HarnessError::ConversationLost { .. },
                            ..
                        }
                    }
                )
            });
            let poisoned_session = lost.then(|| core.session.clone()).flatten();
            (outbox, poisoned_session)
        };
        if let Some(session) = poisoned_session {
            shared.poisoned.remember(&session);
        }
        if outbox
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        {
            gates::drain(&shared.gates).await;
            shared.images.finish_turn(&mut outbox, &shared.stop).await;
        }
        out.send(outbox).await
    }

    fn reaping(&mut self) {
        self.copy = None;
        self.shared.rpc.close();
    }

    async fn draining(&mut self) {
        gates::drain(&self.shared.gates).await;
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>> {
        let message = exit_message(NAME, exit, tail);
        let outcome = TurnOutcome::after_exit(self.failure.take(), stopped, message);
        let out = {
            let mut core = self.shared.core();
            core.exited(outcome);
            core.take_outbox()
        };
        *lock(&self.shared.last_output) = tail.text();
        self.exit.send_replace(Some(exit.into()));
        self.shared.progress.notify_waiters();
        Some(out)
    }
}

async fn copied(copy: &mut Option<Copy>) {
    match copy {
        Some(copy) => copy.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "session_drain_tests.rs"]
mod drain_tests;
