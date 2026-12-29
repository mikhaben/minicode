use minicode_kernel::LogCause;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::process::ChildStdout;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::CodexTimings;
use super::core::{Core, Effects, ImageJob, Out, STOP_TIMEOUT, Write};
use super::gates;
use super::protocol::{
    self, EFFORT, SERVICE_TIER, Terminal, ThreadStart, TurnStart, initialize_params, str_field,
};
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, EditGateSlot, ExitReceipt, FreshReason,
    GeneratedMediaSink, HarnessError, HarnessSession, HarnessSignal, InteractionReply,
    NativeAction, NativeAdmission, NativeAgentControl, NativeAgentOperation, NativeRefusal,
    OpenedSession, PermissionDecision, SIGNAL_CHANNEL_CAPACITY, SavedImage, SessionControl,
    SteerInput, SteerOutcome, TurnAttachment, TurnConfig, TurnInput, TurnOutcome, is_auth_failure,
};
use minicode_harness::shared::driver::{self, Codec, Driven, Outlet, sleep_until};
use minicode_harness::shared::jsonrpc::{
    Incoming, PendingCall, RpcClient, RpcError, RpcId, with_timeout,
};
use minicode_harness::shared::output_tail::{Tail, exit_message};
use minicode_harness::shared::rpc_child::{RpcPipes, rpc_pipes};
use minicode_kernel::{EnvMap, GuardConfig, SessionId};
use minicode_platform::process::{CommandSpec, ExitInfo};
use minicode_protocol::sessions::RequestId;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);

const TURNS_LIST_LIMIT: u32 = 100;

const TERMINAL_STOP_TIMEOUT: Duration = STOP_TIMEOUT;

const NOT_RUNNING: &str = "Codex is not running";
const BUSY: &str = "Codex is already running a turn";

pub(crate) enum Thread {
    Start,
    Resume(String),
}

pub(crate) struct Opening {
    pub usage: Option<minicode_harness::api::UsageObservation>,
    pub objectives_delivered: Option<String>,
    pub cwd: PathBuf,
    pub binary: PathBuf,
    pub env: EnvMap,
    pub guard: GuardConfig,
    pub terminate: CancellationToken,
    pub config: TurnConfig,
    pub controls_agents: bool,
    pub disable_subagents: bool,
    pub thread: Thread,
    pub resume_required: bool,
    pub resume_empty: bool,
    pub text_run: bool,
    pub ephemeral: bool,
    pub media: Option<(Arc<dyn GeneratedMediaSink>, SessionId)>,
    pub edits: EditGateSlot,
    pub state_dir: PathBuf,
    pub timings: CodexTimings,
}

pub(crate) async fn open(opening: Opening) -> Result<OpenedSession, HarnessError> {
    let launch = match &opening.edits {
        Some(edits) => {
            gates::launch(
                Arc::clone(edits),
                &opening.state_dir,
                &opening.binary,
                &opening.cwd,
                &opening.env,
                &opening.guard,
            )
            .await
        }
        None => None,
    };
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut env = opening.env.clone();
    if let Some(launch) = &launch {
        args.extend(launch.args.iter().map(Into::into));
        env.0
            .insert(gates::SOCKET_ENV.into(), launch.socket.clone().into());
    }
    args.extend(
        protocol::app_server_args(opening.disable_subagents)
            .into_iter()
            .map(Into::into),
    );
    let spec = CommandSpec {
        program: opening.binary.clone(),
        args,
        cwd: opening.cwd.clone(),
        env,
    };
    let child = minicode_platform::process::spawn(spec, &opening.guard)
        .map_err(minicode_harness::shared::spawn_error)?;
    let identity = child.identity().clone();
    let (stdin, stdout, stderr, handle) = child.into_parts();
    let stdin = stdin.ok_or_else(|| HarnessError::Spawn {
        message: "Codex started without a stdin pipe".into(),
    })?;
    let RpcPipes {
        rpc,
        incoming,
        stdout: pipe_tx,
    } = rpc_pipes(stdin, super::probe::options("codex"));
    let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let (exit_tx, exit_rx) = watch::channel(None);
    let shared = Arc::new(Shared {
        usage: opening.usage.clone(),
        core: Mutex::new(Core::new(
            opening.cwd.clone(),
            opening.text_run,
            opening.timings.question_auto_resolve,
        )),
        rpc,
        wake: Notify::new(),
        progress: Notify::new(),
        stop: opening.terminate.child_token(),
        exit: exit_rx,
        timings: opening.timings,
        controls_agents: opening.controls_agents,
        media: opening.media.clone(),
        gates: launch.map(|launch| launch.gates),
        last_output: Mutex::new(None),
    });
    let driven = Driven {
        handle,
        stderr,
        stop: shared.stop.clone(),
        signals,
        tail: Tail::default(),
    };
    let codec = CodexCodec::new(Arc::clone(&shared), stdout, pipe_tx, incoming, exit_tx);
    tokio::spawn(tracing::Instrument::in_current_span(driver::drive(
        driven, codec,
    )));
    match setup(&shared, &opening).await {
        Ok(continuity) => Ok(OpenedSession {
            session: Arc::new(CodexSession {
                _stop_on_drop: shared.stop.clone().drop_guard(),
                span: tracing::Span::current(),
                shared,
            }),
            signals: signals_rx,
            process: Some(identity),
            continuity,
        }),
        Err(error) => {
            shared.stop.cancel();
            let mut exit = shared.exit.clone();
            let _ = exit.wait_for(Option::is_some).await;
            let output = shared
                .last_output
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            Err(with_output(error, output.as_deref()))
        }
    }
}

fn with_output(error: HarnessError, output: Option<&str>) -> HarnessError {
    match (error, output) {
        (HarnessError::Spawn { message }, Some(output)) => HarnessError::Spawn {
            message: format!("{message}: {output}"),
        },
        (HarnessError::StartTimedOut { message }, Some(output)) => HarnessError::StartTimedOut {
            message: format!("{message}\n\nRecent Codex output:\n{output}"),
        },
        (error, _) => error,
    }
}

async fn setup(shared: &Arc<Shared>, opening: &Opening) -> Result<Continuity, HarnessError> {
    let init = shared.timings.init;
    let mut params = initialize_params();
    if shared.gates.is_some() {
        params["capabilities"]["optOutNotificationMethods"] = json!([]);
    }
    let initialized = shared
        .request("initialize", params, init)
        .await
        .map_err(|error| setup_error(&error, init))?;
    shared
        .rpc
        .notify("initialized", None)
        .map_err(|error| setup_error(&error, init))?;
    let start = ThreadStart {
        cwd: &opening.cwd,
        runtime_mode: opening.config.runtime_mode,
        controls_agents: opening.controls_agents,
        model: opening.config.model.as_deref(),
        service_tier: opening
            .config
            .model_settings
            .get(SERVICE_TIER)
            .map(String::as_str),
        ephemeral: opening.ephemeral,
    };
    let (opened, notice, missing) = match &opening.thread {
        Thread::Start => (start_thread(shared, &start).await?, None, false),
        Thread::Resume(id) => {
            let params = protocol::thread_resume_params(id, &start);
            let mut resumed = shared.request("thread/resume", params.clone(), init).await;
            if let Err(RpcError::Remote { message, .. }) = &resumed
                && protocol::is_archived_resume_error(message)
            {
                shared
                    .request("thread/unarchive", json!({"threadId": id}), init)
                    .await
                    .map_err(|error| setup_error(&error, init))?;
                resumed = shared.request("thread/resume", params, init).await;
            }
            match resumed {
                Ok(result) => (thread_of(&result, Some(id))?, None, false),
                Err(RpcError::Remote { message, .. })
                    if protocol::is_recoverable_resume_error(&message) =>
                {
                    if opening.resume_required {
                        return Err(HarnessError::Spawn {
                            message: format!("Codex has no thread {id} to resume: {message}"),
                        });
                    }
                    let quiet = opening.resume_empty || opening.text_run;
                    let notice = (!quiet).then(|| {
                        format!(
                            "Codex could not resume thread {id} ({message}), so a new conversation started."
                        )
                    });
                    (start_thread(shared, &start).await?, notice, true)
                }
                Err(error) => return Err(setup_error(&error, init)),
            }
        }
    };
    let model = opened.model.or_else(|| opening.config.model.clone());
    let continuity = match &opening.thread {
        Thread::Start => Continuity::FirstStart,
        Thread::Resume(_) if missing => Continuity::Fresh {
            reason: FreshReason::ConversationMissing,
        },
        Thread::Resume(id) if *id == opened.thread => Continuity::Resumed,
        Thread::Resume(_) => Continuity::Fresh {
            reason: FreshReason::OtherConversation,
        },
    };
    {
        let mut core = shared.core();
        if !opening.text_run {
            let supported = super::inputs::supported(&initialized);
            core.inputs.supported = supported;
            core.enqueue(HarnessSignal::InputCapability { supported });
        }
        core.objectives = minicode_harness::shared::objectives::Objectives::seeded(
            opening.objectives_delivered.clone(),
        );
        if continuity != Continuity::Resumed
            && let Some(signal) = core.objectives.clear()
        {
            core.enqueue(signal);
        }
    }
    shared
        .core()
        .bind(opened.thread, model, opened.transcript, notice);
    shared.wake.notify_one();
    Ok(continuity)
}

async fn start_thread(
    shared: &Arc<Shared>,
    start: &ThreadStart<'_>,
) -> Result<Opened, HarnessError> {
    let init = shared.timings.init;
    let result = shared
        .request("thread/start", protocol::thread_start_params(start), init)
        .await
        .map_err(|error| setup_error(&error, init))?;
    if start.ephemeral && !protocol::is_ephemeral_thread(&result) {
        return Err(HarnessError::Protocol {
            message: "Codex started a thread it keeps, where nothing of this run may be kept"
                .into(),
        });
    }
    thread_of(&result, None)
}

struct Opened {
    thread: String,
    model: Option<String>,
    transcript: Option<PathBuf>,
}

fn thread_of(result: &Value, fallback: Option<&str>) -> Result<Opened, HarnessError> {
    let thread = result.get("thread");
    let id = thread
        .and_then(|thread| str_field(thread, "id"))
        .map(|id| id.trim().to_owned())
        .or_else(|| fallback.map(str::to_owned))
        .ok_or_else(|| HarnessError::Protocol {
            message: "Codex did not return a thread id".into(),
        })?;
    let transcript = thread
        .and_then(|thread| str_field(thread, "path"))
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    Ok(Opened {
        thread: id,
        model: str_field(result, "model").map(str::to_owned),
        transcript,
    })
}

fn setup_error(error: &RpcError, init: Duration) -> HarnessError {
    if let RpcError::Remote { message, data, .. } = error
        && let refusal @ HarnessError::NotAuthenticated { .. } =
            protocol::remote_refusal(message.clone(), data.as_deref())
    {
        return refusal;
    }
    let message = match error {
        RpcError::Timeout { method, .. } => format!(
            "Codex did not answer {method} within {} s (codex_init_timeout={} s)",
            init.as_secs(),
            init.as_secs()
        ),
        other => format!("Codex app-server: {other}"),
    };
    if is_auth_failure(&message) {
        return HarnessError::NotAuthenticated { hint: message };
    }
    if matches!(error, RpcError::Timeout { .. }) {
        return HarnessError::StartTimedOut { message };
    }
    HarnessError::Spawn { message }
}

struct Shared {
    usage: Option<minicode_harness::api::UsageObservation>,
    core: Mutex<Core>,
    rpc: RpcClient,
    wake: Notify,
    progress: Notify,
    stop: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    timings: CodexTimings,
    controls_agents: bool,
    media: Option<(Arc<dyn GeneratedMediaSink>, SessionId)>,
    gates: Option<Arc<gates::CodexGates>>,
    last_output: Mutex<Option<String>>,
}

impl Shared {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, RpcError> {
        let call = self.rpc.call(method, params)?;
        self.until_stopped(method, with_timeout(call, method, limit))
            .await
    }

    async fn call(&self, method: &str, call: PendingCall) -> Result<Value, RpcError> {
        self.until_stopped(method, call).await
    }

    async fn send(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let call = self.rpc.call(method, params)?;
        self.call(method, call).await
    }

    async fn until_stopped(
        &self,
        method: &str,
        call: impl Future<Output = Result<Value, RpcError>>,
    ) -> Result<Value, RpcError> {
        tokio::select! {
            outcome = call => outcome,
            () = self.stop.cancelled() => Err(RpcError::Closed { method: method.to_owned() }),
        }
    }

    fn delivery_failed(&self, error: RpcError) -> HarnessError {
        let error = match error {
            RpcError::QueueFull(limit) | RpcError::LimitExceeded(limit) => {
                HarnessError::LimitExceeded(limit)
            }
            other => HarnessError::Protocol {
                message: other.to_string(),
            },
        };
        self.core().failure = Some(error.clone());
        self.wake.notify_one();
        error
    }

    fn run_writes(&self, fx: Effects) -> Result<(), HarnessError> {
        for write in fx.writes {
            let result = match write {
                Write::Respond(id, value) => self.rpc.respond(&id, value),
                Write::Error(id, code, message) => self.rpc.respond_error(&id, code, &message),
            };
            result.map_err(|error| self.delivery_failed(error))?;
        }
        for (thread, turn) in fx.interrupts {
            drop(
                self.rpc
                    .call(
                        "turn/interrupt",
                        json!({"threadId": thread, "turnId": turn}),
                    )
                    .map_err(|error| self.delivery_failed(error))?,
            );
        }
        Ok(())
    }
}

pub(crate) struct CodexSession {
    shared: Arc<Shared>,
    span: tracing::Span,
    _stop_on_drop: DropGuard,
}

#[async_trait]
impl NativeAgentControl for CodexSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        if op.action != NativeAction::Stop {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "Codex offers no direct input to this subagent".into(),
            };
        }
        if !self
            .shared
            .core()
            .stop_child(&op.agent_key, &op.execution_key)
        {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Stale,
                message: "the subagent no longer runs that turn".into(),
            };
        }
        let params = json!({"threadId": op.agent_key, "turnId": op.execution_key});
        match self.shared.rpc.call("turn/interrupt", params) {
            Ok(call) => {
                drop(call);
                NativeAdmission::Accepted
            }
            Err(error) => NativeAdmission::Refused {
                reason: NativeRefusal::Unavailable,
                message: format!("Codex did not take turn/interrupt: {error}"),
            },
        }
    }
}

#[async_trait]
impl HarnessSession for CodexSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        let text = input.text.clone();
        let items = match input_items(input.text, input.attachments).await {
            Ok(items) if items.is_empty() => {
                return Admission::rejected("the prompt is empty");
            }
            Ok(items) => items,
            Err(cause) => return Admission::rejected_by(cause),
        };
        let restore = {
            let mut core = self.shared.core();
            if core.exited {
                return Admission::rejected(NOT_RUNNING);
            }
            if core.busy() {
                return Admission::rejected(BUSY);
            }
            core.instructions_to_restore(input.instructions.as_deref())
                .map(|text| protocol::inject_instructions_params(core.thread(), &text))
        };
        if let Some(params) = restore
            && let Err(error) = self.shared.send("thread/inject_items", params).await
        {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "harness.codex.instructions_restore",
                subsystem = "codex",
                outcome = "error",
                "Codex didn't take back the app instructions a compaction dropped: {error}"
            );
        }
        if let Err(error) = self
            .deliver_objectives(&text, input.objectives.as_deref())
            .await
        {
            return Admission::rejected_by(error);
        }
        let (seq, call) = {
            let mut core = self.shared.core();
            if core.exited {
                return Admission::rejected(NOT_RUNNING);
            }
            if core.busy() {
                return Admission::rejected(BUSY);
            }
            let settings = &input.config.model_settings;
            let params = protocol::turn_start_params(TurnStart {
                thread: core.thread(),
                runtime_mode: input.config.runtime_mode,
                controls_agents: self.shared.controls_agents,
                input: items,
                model: input.config.model.as_deref(),
                effort: settings.get(EFFORT).map(String::as_str),
                service_tier: settings.get(SERVICE_TIER).map(String::as_str),
                instructions: input.instructions.as_deref(),
            });
            let call = match self.shared.rpc.call("turn/start", params) {
                Ok(call) => call,
                Err(error) => {
                    return Admission::rejected(format!("Codex didn't take the turn: {error}"));
                }
            };
            core.suppress_wake = false;
            (core.begin_turn(false, &input.config), call)
        };
        let admission = self.admitted(seq, "turn/start", call).await;
        if admission == Admission::Accepted {
            self.shared.core().instructions_sent(input.instructions);
        }
        admission
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        let items = match input_items(input.text, input.attachments).await {
            Ok(items) if items.is_empty() => {
                return Ok(Admission::rejected("the steer is empty"));
            }
            Ok(items) => items,
            Err(cause) => return Ok(Admission::rejected_by(cause)),
        };
        let call = {
            let core = self.shared.core();
            if core.exited {
                return Ok(Admission::rejected(NOT_RUNNING));
            }
            let (thread, turn) = match core.steerable() {
                Ok(named) => named,
                Err(reason) => return Ok(Admission::rejected(reason)),
            };
            let params =
                protocol::turn_steer_params(&thread, &turn, items, core.instructions.as_deref());
            match self.shared.rpc.call("turn/steer", params) {
                Ok(call) => call,
                Err(error) => {
                    return Ok(Admission::rejected(format!(
                        "Codex didn't take the steer: {error}"
                    )));
                }
            }
        };
        Ok(match self.shared.call("turn/steer", call).await {
            Ok(_) => Admission::Accepted,
            Err(RpcError::Remote { message, data, .. }) => {
                Admission::rejected_by(protocol::remote_refusal(message, data.as_deref()))
            }
            Err(error) => Admission::Unknown {
                reason: format!("Codex didn't answer turn/steer: {error}"),
            },
        })
    }

    async fn safe_input(&self, id: String, input: SteerInput) -> minicode_harness::api::InputWrite {
        use minicode_harness::api::InputWrite;
        let items = match input_items(input.text, input.attachments).await {
            Ok(items) if !items.is_empty() => items,
            Ok(_) => {
                return InputWrite::Refused {
                    reason: "the steer is empty".into(),
                };
            }
            Err(error) => {
                return InputWrite::Refused {
                    reason: error.to_string(),
                };
            }
        };
        let mut core = self.shared.core();
        let Ok((thread, turn)) = core.steerable() else {
            return InputWrite::BoundaryClosed;
        };
        if core.exited || !core.inputs.supported {
            return InputWrite::BoundaryClosed;
        }
        let params =
            protocol::turn_steer_params(&thread, &turn, items, core.instructions.as_deref());
        core.inputs.write(&self.shared.rpc, id, turn, params)
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        let (pending, terminals) = {
            let mut core = self.shared.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            if core.busy() {
                (core.cancel(Instant::now()), Vec::new())
            } else {
                let (interrupt, terminals) = core.stop_background();
                (Some(interrupt), terminals)
            }
        };
        self.shared.wake.notify_one();
        let root = if let Some(interrupt) = pending {
            self.shared.run_writes(Effects {
                interrupts: interrupt.children,
                ..Effects::default()
            })?;
            interrupt.root
        } else {
            None
        };
        for terminal in &terminals {
            if let Some(message) = stop_terminal(&self.shared, terminal).await {
                return Err(HarnessError::Protocol { message });
            }
            self.span
                .in_scope(|| self.shared.core().terminal_stopped(terminal));
            self.shared.wake.notify_one();
        }
        if let Some((seq, thread, turn)) = root {
            interrupt_root(Arc::clone(&self.shared), seq, thread, turn).await;
        }
        Ok(())
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        Some(self)
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        let (rpc, response) = {
            let mut core = self.shared.core();
            match &reply {
                InteractionReply::Approval(decision) => {
                    core.answer_approval(&request, *decision == PermissionDecision::Allow)?
                }
                InteractionReply::Answer(answer) => core.answer_question(&request, answer)?,
            }
        };
        self.shared.wake.notify_one();
        self.shared
            .rpc
            .respond(&rpc, response)
            .map_err(|_| HarnessError::Closed)
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        match op {
            SessionControl::Compact { config, .. } => Ok(ControlOutcome::Compaction(
                self.compact(&config, false).await,
            )),
            SessionControl::IdleCompact { config, .. } => Ok(ControlOutcome::Compaction(
                self.compact(&config, true).await,
            )),
            SessionControl::Rewind { provider_turn_id } => self.rewind(provider_turn_id).await,
            SessionControl::KeepQuestionOpen { request_id } => {
                self.shared.core().keep_open(&request_id)?;
                self.shared.wake.notify_one();
                Ok(ControlOutcome::QuestionKeptOpen { notice: None })
            }
        }
    }

    async fn close(&self) -> ExitReceipt {
        self.shared.stop.cancel();
        let mut exit = self.shared.exit.clone();
        let receipt = exit.wait_for(Option::is_some).await.ok().and_then(|e| *e);
        receipt.unwrap_or(ExitReceipt {
            code: None,
            signal: None,
        })
    }
}

impl CodexSession {
    async fn deliver_objectives(
        &self,
        text: &str,
        block: Option<&str>,
    ) -> Result<(), HarnessError> {
        let (delivery, thread) = {
            let core = self.shared.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            if core.busy() {
                return Err(HarnessError::Protocol {
                    message: BUSY.into(),
                });
            }
            if text.trim_start().starts_with('/') {
                return Ok(());
            }
            let delivery = core.objectives.change(text, block);
            (delivery, core.thread().to_owned())
        };
        let Some(delivery) = delivery else {
            return Ok(());
        };
        match self
            .shared
            .send(
                "thread/inject_items",
                protocol::inject_instructions_params(&thread, &delivery.text),
            )
            .await
        {
            Ok(_) => {
                let mut core = self.shared.core();
                let signal = core.objectives.accepted(delivery);
                core.enqueue(signal);
                self.shared.wake.notify_one();
                Ok(())
            }
            Err(error) => Err(HarnessError::Protocol {
                message: format!("Codex didn't take objectives: {error}"),
            }),
        }
    }
    async fn admitted(&self, seq: u64, method: &str, call: PendingCall) -> Admission {
        match self.shared.call(method, call).await {
            Ok(result) => {
                let interrupt = self.shared.core().accepted(seq, protocol::turn_id(&result));
                self.shared.wake.notify_one();
                if let Some((seq, thread, turn)) = interrupt {
                    tokio::spawn(interrupt_root(Arc::clone(&self.shared), seq, thread, turn));
                }
                Admission::Accepted
            }
            Err(RpcError::Remote { message, data, .. }) => {
                self.shared.core().abort_turn(seq);
                Admission::rejected_by(protocol::remote_refusal(message, data.as_deref()))
            }
            Err(error) => Admission::Unknown {
                reason: format!("Codex didn't answer {method}: {error}"),
            },
        }
    }

    async fn compact(&self, config: &TurnConfig, idle: bool) -> Admission {
        let (seq, call) = {
            let mut core = self.shared.core();
            if core.exited {
                return Admission::rejected(NOT_RUNNING);
            }
            if core.busy() {
                return Admission::rejected(BUSY);
            }
            if idle && !core.idle_compaction_ready() {
                return Admission::rejected("Codex execution is not quiescent");
            }
            let params = json!({"threadId": core.thread()});
            let call = match self.shared.rpc.call("thread/compact/start", params) {
                Ok(call) => call,
                Err(error) => {
                    return Admission::rejected(format!(
                        "Codex didn't take the compaction: {error}"
                    ));
                }
            };
            (core.begin_turn(true, config), call)
        };
        self.admitted(seq, "thread/compact/start", call).await
    }

    async fn rewind(&self, provider_turn: Option<String>) -> Result<ControlOutcome, HarnessError> {
        let thread = {
            let core = self.shared.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            if core.busy() {
                return Err(HarnessError::Protocol {
                    message: "Stop the current turn before editing the last message".into(),
                });
            }
            core.thread().to_owned()
        };
        let before = match provider_turn
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
        {
            Some(turn) => turn,
            None => self.last_user_turn(&thread).await?,
        };
        let params = json!({"threadId": thread, "beforeTurnId": before});
        let call = self
            .shared
            .rpc
            .call("thread/revert", params)
            .map_err(|error| HarnessError::Protocol {
                message: format!("Codex didn't take the rewind: {error}"),
            })?;
        let answer = self
            .shared
            .until_stopped(
                "thread/revert",
                with_timeout(call, "thread/revert", REQUEST_TIMEOUT),
            )
            .await;
        match answer {
            Ok(_) => {
                let mut core = self.shared.core();
                if let Some(signal) = core.objectives.derive() {
                    core.enqueue(signal);
                    self.shared.wake.notify_one();
                }
                Ok(ControlOutcome::Rewound { resume: None })
            }
            Err(RpcError::Remote { message, data, .. }) => {
                Err(protocol::remote_refusal(message, data.as_deref()))
            }
            Err(error) => Ok(ControlOutcome::RewindUncertain {
                reason: format!("Codex didn't answer thread/revert: {error}"),
            }),
        }
    }

    async fn last_user_turn(&self, thread: &str) -> Result<String, HarnessError> {
        let params = json!({
            "threadId": thread,
            "limit": TURNS_LIST_LIMIT,
            "sortDirection": "desc",
            "itemsView": "summary",
        });
        let page = self
            .shared
            .request("thread/turns/list", params, REQUEST_TIMEOUT)
            .await
            .map_err(|error| HarnessError::Protocol {
                message: format!("Codex couldn't list the thread's turns: {error}"),
            })?;
        page.get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|turn| {
                turn.get("items")
                    .and_then(Value::as_array)
                    .is_some_and(|items| {
                        items
                            .iter()
                            .any(|i| str_field(i, "type") == Some("userMessage"))
                    })
            })
            .and_then(|turn| str_field(turn, "id"))
            .map(str::to_owned)
            .ok_or_else(|| HarnessError::Protocol {
                message: "Codex did not expose a user turn id to edit".into(),
            })
    }
}

async fn input_items(
    text: String,
    attachments: Vec<TurnAttachment>,
) -> Result<Vec<Value>, HarnessError> {
    tokio::task::spawn_blocking(move || protocol::input_items(&text, &attachments))
        .await
        .map_err(|error| HarnessError::Failed {
            message: format!("reading the attachments failed: {error}"),
        })?
}

async fn interrupt_root(shared: Arc<Shared>, seq: u64, thread: String, turn: String) {
    shared.core().stop_phase(seq, Instant::now());
    let params = json!({"threadId": thread, "turnId": turn});
    if let Err(error) = shared.request("turn/interrupt", params, STOP_TIMEOUT).await {
        shared
            .core()
            .stop_failed(seq, format!("Codex Stop delivery is uncertain: {error}"));
        shared.wake.notify_one();
        return;
    }
    shared.core().stop_acknowledged(seq);
    shared.wake.notify_one();
    loop {
        let changed = shared.progress.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if shared.core().stop_completed(seq).is_none() {
            return;
        }
        let terminals = shared.core().take_terminals(seq);
        for terminal in &terminals {
            if let Some(reason) = stop_terminal(&shared, terminal).await {
                shared.core().stop_failed(seq, reason);
                shared.wake.notify_one();
                return;
            }
        }
        if shared.core().stopped(seq, Vec::new()) {
            shared.wake.notify_one();
            return;
        }
        if shared.core().stop_cleaned(seq, Instant::now()) {
            shared.wake.notify_one();
        }
        tokio::select! {
            () = shared.stop.cancelled() => return,
            () = changed => {}
        }
    }
}

async fn stop_terminal(shared: &Shared, terminal: &Terminal) -> Option<String> {
    let confirm = async {
        let params = json!({"threadId": terminal.thread, "processId": terminal.process});
        match shared
            .send("thread/backgroundTerminals/terminate", params)
            .await
        {
            Ok(answer) if protocol::terminal_terminated(&answer) => return Ok(()),
            Ok(_) => {}
            Err(error) => return Err(error.to_string()),
        }
        let mut cursor: Option<String> = None;
        loop {
            let mut params = json!({"threadId": terminal.thread});
            if let Some(cursor) = &cursor {
                params["cursor"] = Value::String(cursor.clone());
            }
            let page = match shared.send("thread/backgroundTerminals/list", params).await {
                Ok(page) => page,
                Err(error) => return Err(error.to_string()),
            };
            let (running, next) = protocol::terminal_page(&page, &terminal.process);
            if running {
                return Err("Codex still lists it as running".to_owned());
            }
            match next {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok(()),
            }
        }
    };
    let reason = match tokio::time::timeout(TERMINAL_STOP_TIMEOUT, confirm).await {
        Ok(Ok(())) => return None,
        Ok(Err(reason)) => reason,
        Err(_) => format!(
            "Codex didn't confirm it stopped within {} s (codex_terminal_stop_ms={})",
            TERMINAL_STOP_TIMEOUT.as_secs(),
            TERMINAL_STOP_TIMEOUT.as_millis()
        ),
    };
    Some(match &terminal.command {
        Some(command) => format!(
            "`{command}` may still be running in a background terminal after Stop: {reason}"
        ),
        None => format!(
            "Background terminal {} may still be running after Stop: {reason}",
            terminal.process
        ),
    })
}

type Copy = Pin<Box<dyn Future<Output = ()> + Send>>;

mod codec;
use codec::*;

#[cfg(test)]
mod tests;
