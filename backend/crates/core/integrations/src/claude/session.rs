use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde_json::{Value, json};
use tokio::process::ChildStdout;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::catalog::ISOLATED_ENV;
use super::content::content_blocks;
use super::core::{Core, Effects, Readiness, transcript_file};
use super::gates::{self, Gate};
use super::tasks::Tasks;
use super::{TEXT_RUN_MODEL, agents, profile, wire};
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, EditGateSlot, ExitReceipt, FreshReason, HarnessError,
    HarnessEvent, HarnessSession, HarnessSignal, InPlaceFields, InteractionReply, Launched,
    NativeAction, NativeAdmission, NativeAgentControl, NativeAgentOperation, NativeRefusal,
    OpenedSession, RestoreState, ResumeRef, SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerInput,
    SteerOutcome, TurnAttachment, TurnConfig, TurnInput, TurnOutcome, is_auth_failure,
};
use minicode_harness::shared::driver::{self, Codec, Driven, Outlet, sleep_until};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, JsonlReader, LineError};
use minicode_harness::shared::line_client::{CallError, LineClient, WriteOnly};
use minicode_harness::shared::output_tail::{Tail, exit_message};
use minicode_kernel::lock;
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity};
use minicode_platform::process::{CommandSpec, ExitInfo};
use minicode_protocol::sessions::RequestId;

const INIT_TIMEOUT: Duration = Duration::from_secs(60);

const CONTROL_TIMEOUT: Duration = Duration::from_secs(8);

const NO_CONVERSATION: &str = "No conversation found";

const COMPACT_COMMAND: &str = "/compact";

const NOT_RUNNING: &str = "Claude Code is not running";
const BUSY: &str = "Claude Code is already running a turn";

pub(crate) struct Spawner {
    pub usage: Option<minicode_harness::api::UsageObservation>,
    pub cwd: PathBuf,
    pub binary: PathBuf,
    pub env: EnvMap,
    pub guard: GuardConfig,
    pub user_hooks: bool,
    pub disable_subagents: bool,
    pub isolated: bool,
    pub config_dir: String,
    pub transcripts: Option<PathBuf>,
    pub in_place: InPlaceFields,
    pub agent_socket: Option<String>,
    pub objectives_file: Option<PathBuf>,
    pub edits: EditGateSlot,
}

impl Spawner {
    fn effective(&self, config: &TurnConfig) -> TurnConfig {
        let mut config = config.clone();
        if self.isolated && config.model.is_none() {
            config.model = Some(TEXT_RUN_MODEL.into());
        }
        config
    }

    fn same_launch(&self, running: &Launched, next: &Launched) -> bool {
        self.in_place.keeps(running, next) && profile::same_process(&running.config, &next.config)
    }

    async fn definitions(&self) -> agents::Definitions {
        let Some(home) = super::home(&self.env).filter(|_| !self.isolated) else {
            return agents::Definitions::unread();
        };
        let (config, _) = super::user_files(&self.env, &home);
        let project = self.cwd.clone();
        tokio::task::spawn_blocking(move || agents::read(&project, Some(&home), &config))
            .await
            .unwrap_or_else(|_| agents::Definitions::unread())
    }
}

#[derive(Clone)]
struct Link {
    signals: mpsc::Sender<HarnessSignal>,
    stop: CancellationToken,
    exit: Arc<watch::Sender<Option<ExitReceipt>>>,
    tasks: Tasks,
    objectives: Arc<Mutex<minicode_harness::shared::objectives::Objectives>>,
    cancel_queued: Arc<AtomicBool>,
}

type ControlAnswer = oneshot::Sender<Result<(), String>>;

pub(crate) struct Process {
    usage: Option<minicode_harness::api::UsageObservation>,
    core: Mutex<Core>,
    stdin: LineClient<WriteOnly>,
    wake: Notify,
    stop: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    launched: Mutex<Launched>,
    controls: Mutex<HashMap<String, ControlAnswer>>,
    identity: ProcessIdentity,
    edits: EditGateSlot,
}

impl Process {
    fn core(&self) -> MutexGuard<'_, Core> {
        lock(&self.core)
    }

    async fn write(&self, line: &Value) -> Result<(), CallError> {
        self.stdin.write(line)?.await
    }

    async fn control(&self, request: Value) -> Result<(), String> {
        let id = self.core().next_control_id();
        let (sent, received) = oneshot::channel();
        lock(&self.controls).insert(id.clone(), sent);
        let result = tokio::time::timeout(CONTROL_TIMEOUT, async {
            self.write(&wire::control_request(&id, request))
                .await
                .map_err(|error| error.to_string())?;
            received
                .await
                .map_err(|_| "Claude Code exited before answering the control request".to_owned())?
        })
        .await
        .map_err(|_| {
            format!(
                "Claude Code control request timed out: claude_control_ms={}",
                CONTROL_TIMEOUT.as_millis()
            )
        });
        lock(&self.controls).remove(&id);
        result?
    }

    async fn apply_config(&self, next: &Launched) -> Result<(), String> {
        let before = lock(&self.launched).clone();
        if profile::permission_mode(&before.config) != profile::permission_mode(&next.config) {
            self.control(json!({"subtype":"set_permission_mode","mode":profile::permission_mode(&next.config)})).await?;
        }
        let settings = profile::live_settings(&next.config);
        if profile::live_settings(&before.config) != settings {
            self.control(json!({"subtype":"apply_flag_settings","settings":settings}))
                .await?;
        }
        {
            let mut core = self.core();
            if core.exited {
                return Err("Claude Code exited while applying live settings".into());
            }
            core.apply_config(&next.config);
            core.reconfiguring = false;
        }
        *lock(&self.launched) = next.clone();
        Ok(())
    }
}

enum Started {
    Ready(Arc<Process>),
    Exited {
        message: String,
        no_conversation: bool,
        timed_out: bool,
        receipt: ExitReceipt,
    },
}

struct LaunchFailed {
    error: HarnessError,
    receipt: Option<ExitReceipt>,
}

pub(crate) struct Opening<'a> {
    pub terminate: &'a CancellationToken,
    pub config: &'a TurnConfig,
    pub instructions: Option<&'a str>,
    pub objectives_delivered: Option<&'a str>,
    pub resume_required: bool,
    pub restore: Option<&'a RestoreState>,
}

pub(crate) async fn open(
    spawner: Spawner,
    opening: Opening<'_>,
    native_id: &str,
    resume: bool,
) -> Result<OpenedSession, HarnessError> {
    let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let (exit, exit_rx) = watch::channel(None);
    let link = Link {
        signals,
        stop: opening.terminate.child_token(),
        exit: Arc::new(exit),
        tasks: Tasks::opened(native_id, opening.restore.filter(|_| resume)),
        objectives: Arc::new(Mutex::new(
            minicode_harness::shared::objectives::Objectives::seeded(
                opening.objectives_delivered.map(String::from),
            ),
        )),
        cancel_queued: Arc::default(),
    };
    let launched = Launched {
        config: spawner.effective(opening.config),
        instructions: opening.instructions.map(String::from),
    };
    let (process, continuity) = launch(
        &spawner,
        &launched,
        native_id,
        resume,
        opening.resume_required,
        &link,
    )
    .await
    .map_err(|failed| failed.error)?;
    let identity = process.identity.clone();
    let session = ClaudeSession {
        _stop_on_drop: link.stop.clone().drop_guard(),
        spawner,
        link,
        current: Mutex::new(process),
        turns: tokio::sync::Mutex::new(()),
        exit: exit_rx,
    };
    Ok(OpenedSession {
        session: Arc::new(session),
        signals: signals_rx,
        process: Some(identity),
        continuity,
    })
}

async fn launch(
    spawner: &Spawner,
    launched: &Launched,
    native_id: &str,
    resume: bool,
    resume_required: bool,
    link: &Link,
) -> Result<(Arc<Process>, Continuity), LaunchFailed> {
    let spawn_failed = |error| LaunchFailed {
        error,
        receipt: None,
    };
    let first = start(spawner, launched, native_id, resume, None, link)
        .await
        .map_err(spawn_failed)?;
    let mut continuity = if resume {
        Continuity::Resumed
    } else {
        Continuity::FirstStart
    };
    let started = match first {
        Started::Exited {
            no_conversation: true,
            receipt,
            ..
        } if resume && resume_required => {
            return Err(LaunchFailed {
                error: HarnessError::ConversationLost {
                    message: format!("Claude Code has no conversation {native_id} to resume"),
                },
                receipt: Some(receipt),
            });
        }
        Started::Exited {
            no_conversation: true,
            ..
        } if resume => {
            let notice = format!(
                "Claude Code found no conversation {native_id} in {}, so a new conversation started.",
                spawner.config_dir
            );
            link.tasks.clear();
            continuity = Continuity::Fresh {
                reason: FreshReason::ConversationMissing,
            };
            start(spawner, launched, native_id, false, Some(notice), link)
                .await
                .map_err(spawn_failed)?
        }
        other => other,
    };
    match started {
        Started::Ready(process) => Ok((process, continuity)),
        Started::Exited {
            message,
            timed_out,
            receipt,
            ..
        } => Err(LaunchFailed {
            error: if timed_out {
                HarnessError::StartTimedOut { message }
            } else if is_auth_failure(&message) {
                HarnessError::NotAuthenticated { hint: message }
            } else {
                HarnessError::Spawn { message }
            },
            receipt: Some(receipt),
        }),
    }
}

async fn start(
    spawner: &Spawner,
    launched: &Launched,
    native_id: &str,
    resume: bool,
    notice: Option<String>,
    link: &Link,
) -> Result<Started, HarnessError> {
    let config = &launched.config;
    let args = wire::spawn_args(&wire::Launch {
        config,
        isolated: spawner.isolated,
        user_hooks: spawner.user_hooks,
        disable_subagents: spawner.disable_subagents,
        resume: resume.then_some(native_id),
        session_id: (!resume).then_some(native_id),
        instructions: launched.instructions.as_deref(),
        agent_socket: spawner.agent_socket.as_deref(),
        objectives_file: spawner.objectives_file.as_deref(),
    });
    let mut env = spawner.env.clone();
    env.0
        .insert("CLAUDE_CODE_ENABLE_TODO_TOOLS".into(), "1".into());
    env.0
        .insert("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS".into(), "1".into());
    if spawner.isolated {
        for (key, value) in ISOLATED_ENV {
            env.0.insert(key.into(), value.into());
        }
    }
    let spec = CommandSpec {
        program: spawner.binary.clone(),
        args: args.into_iter().map(Into::into).collect(),
        cwd: spawner.cwd.clone(),
        env,
    };
    let child = minicode_platform::process::spawn(spec, &spawner.guard)
        .map_err(minicode_harness::shared::spawn_error)?;
    let identity = child.identity().clone();
    let (stdin, stdout, stderr, handle) = child.into_parts();
    let stdin = stdin.ok_or_else(|| HarnessError::Spawn {
        message: "Claude Code started without a stdin pipe".into(),
    })?;
    let (exit, exit_rx) = watch::channel(None);
    let (ready, mut ready_rx) = watch::channel(());
    let definitions = spawner.definitions().await;
    let mut core = Core::new(
        native_id,
        config,
        resume,
        link.tasks.clone(),
        spawner.transcripts.clone(),
    );
    core.efforts = agents::Efforts {
        definitions,
        ..agents::Efforts::new(&spawner.env, profile::session_effort(config))
    };
    core.objectives = Arc::clone(&link.objectives);
    core.cancel_queued = Arc::clone(&link.cancel_queued);
    core.asks_context = !spawner.isolated;
    if !resume {
        core.objectives_reset();
    }
    let process = Arc::new(Process {
        usage: spawner.usage.clone(),
        core: Mutex::new(core),
        stdin: LineClient::start(stdin, WriteOnly, "claude"),
        wake: Notify::new(),
        stop: link.stop.child_token(),
        exit: exit_rx,
        launched: Mutex::new(launched.clone()),
        controls: Mutex::default(),
        identity,
        edits: spawner.edits.clone(),
    });
    let initialize_id = process.core().next_control_id();
    let initialize = {
        let request = match &spawner.edits {
            Some(_) => json!({"subtype": "initialize", "hooks": gates::initialize_hooks()}),
            None => json!({"subtype": "initialize"}),
        };
        wire::control_request(&initialize_id, request)
    };
    let _ = process.stdin.send(&initialize);

    let mut opening = vec![HarnessSignal::Bound {
        resume: ResumeRef(native_id.into()),
        model: config.model.clone(),
        transcript: transcript_file(spawner.transcripts.as_deref(), native_id),
    }];
    if let Some(message) = notice {
        opening.push(HarnessSignal::Event(HarnessEvent::Error {
            message,
            continues: true,
            auth_required: false,
            unavailable: None,
        }));
    }
    let driven = Driven {
        handle,
        stderr,
        stop: process.stop.clone(),
        signals: link.signals.clone(),
        tail: Tail::default(),
    };
    tokio::spawn(tracing::Instrument::in_current_span(driver::drive(
        driven,
        ClaudeCodec::new(
            Arc::clone(&process),
            stdout,
            opening,
            link,
            exit,
            ready,
            initialize_id,
        ),
    )));

    let _ = tokio::time::timeout(INIT_TIMEOUT, ready_rx.changed()).await;
    let abandoned = {
        let mut core = process.core();
        let abandoned = core.readiness == Readiness::Starting;
        if abandoned {
            core.readiness = Readiness::Abandoned;
        }
        abandoned
    };
    if abandoned {
        process.stop.cancel();
        driver::wait_exit(&process.exit).await;
    }
    let readiness = process.core().readiness.clone();
    Ok(match readiness {
        Readiness::Ready => {
            process.wake.notify_one();
            Started::Ready(process)
        }
        Readiness::Refused(message) => Started::Exited {
            no_conversation: false,
            message,
            timed_out: false,
            receipt: driver::wait_exit(&process.exit).await,
        },
        Readiness::Exited {
            message,
            no_conversation,
            timed_out,
            receipt,
        } => Started::Exited {
            message,
            no_conversation,
            timed_out,
            receipt,
        },
        Readiness::Starting | Readiness::Abandoned => Started::Exited {
            message: init_timeout_message(&Tail::default()),
            no_conversation: false,
            timed_out: true,
            receipt: driver::wait_exit(&process.exit).await,
        },
    })
}

pub(crate) struct ClaudeSession {
    spawner: Spawner,
    link: Link,
    current: Mutex<Arc<Process>>,
    turns: tokio::sync::Mutex<()>,
    exit: watch::Receiver<Option<ExitReceipt>>,
    _stop_on_drop: DropGuard,
}

#[async_trait]
impl NativeAgentControl for ClaudeSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        if op.action != NativeAction::Stop {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "Claude Code can only stop a subagent".into(),
            };
        }
        let process = self.current();
        let line = {
            let mut core = process.core();
            if core.exited {
                return NativeAdmission::Refused {
                    reason: NativeRefusal::Unavailable,
                    message: "the Claude Code process ended".into(),
                };
            }
            core.stop_agent_line(&op.agent_key, &op.execution_key)
        };
        let Some(line) = line else {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Stale,
                message: "the subagent no longer runs that task in the background".into(),
            };
        };
        match process.write(&line).await {
            Ok(()) => NativeAdmission::Accepted,
            Err(error) => NativeAdmission::Uncertain {
                message: format!("writing stop_task to Claude Code failed: {error}"),
            },
        }
    }
}

#[async_trait]
impl HarnessSession for ClaudeSession {
    async fn safe_input(
        &self,
        id: String,
        input: minicode_harness::api::SteerInput,
    ) -> minicode_harness::api::InputWrite {
        use minicode_harness::api::InputWrite;
        let process = self.current();
        let ultrathink = process.core().ultrathink;
        let content = match prompt_content(input.text, input.attachments, ultrathink).await {
            Ok(content) if !content.is_empty() => content,
            Ok(_) => {
                return InputWrite::Refused {
                    reason: "the input is empty".into(),
                };
            }
            Err(error) => {
                return InputWrite::Refused {
                    reason: error.to_string(),
                };
            }
        };
        let written = {
            let mut core = process.core();
            if core.exited || !core.settle.is_active() || core.cancelled || core.compacting() {
                return InputWrite::BoundaryClosed;
            }
            let mut line = wire::user_message(content, Some("next"));
            line["uuid"] = Value::String(id.clone());
            match process.stdin.write(&line) {
                Ok(written) => {
                    core.pending_inputs.insert(id);
                    written
                }
                Err(CallError::Closed | CallError::Broken | CallError::Stalled) => {
                    return InputWrite::BoundaryClosed;
                }
                Err(error) => {
                    return InputWrite::Refused {
                        reason: error.to_string(),
                    };
                }
            }
        };
        match written.await {
            Ok(()) => InputWrite::Written,
            Err(error) => InputWrite::Unknown {
                reason: error.to_string(),
            },
        }
    }

    async fn submit(&self, input: TurnInput) -> Admission {
        let _turn = self.turns.lock().await;
        if let Err(error) = self.write_objectives(input.objectives.as_deref()).await {
            return Admission::rejected_by(error);
        }
        let text = input.text.clone();
        let ultrathink = profile::ultrathink(&input.config);
        let mut content = match prompt_content(input.text, input.attachments, ultrathink).await {
            Ok(content) if content.is_empty() => {
                return Admission::rejected("the prompt is empty");
            }
            Ok(content) => content,
            Err(cause) => return Admission::rejected_by(cause),
        };
        let launched = Launched {
            config: input.config,
            instructions: input.instructions,
        };
        let process = match self.process_for(launched).await {
            Ok(process) => process,
            Err(refused) => return refused,
        };
        let delivery = lock(&self.link.objectives).change(&text, input.objectives.as_deref());
        if let Some(delivery) = &delivery {
            content.insert(0, json!({"type": "text", "text": delivery.text}));
        }
        let definitions = self.spawner.definitions().await;
        process.core().efforts.definitions = definitions;
        let generation = process.core().objectives_generation;
        let admission = self.begin(&process, content, false).await;
        if admission == Admission::Accepted
            && let Some(delivery) = delivery
        {
            process.core().objectives_accepted(generation, delivery);
            process.wake.notify_one();
        }
        admission
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        let process = self.current();
        let ultrathink = process.core().ultrathink;
        let content = match prompt_content(input.text, input.attachments, ultrathink).await {
            Ok(content) if content.is_empty() => {
                return Ok(Admission::rejected("the steer is empty"));
            }
            Ok(content) => content,
            Err(cause) => return Ok(Admission::rejected_by(cause)),
        };
        let (written, turn, steered_before) = {
            let mut core = process.core();
            if core.exited {
                return Ok(Admission::rejected(NOT_RUNNING));
            }
            if !core.settle.is_active() || core.cancelled {
                return Ok(Admission::rejected("no running turn to steer"));
            }
            if core.compacting() {
                return Ok(Admission::rejected("a compaction can't be steered"));
            }
            let before = std::mem::replace(&mut core.steered, true);
            let line = wire::user_message(content, Some(core.steer_priority()));
            (process.stdin.write(&line), core.turn_seq, before)
        };
        let written = match written {
            Ok(written) => written.await,
            Err(error) => Err(error),
        };
        match written {
            Ok(()) => Ok(Admission::Accepted),
            Err(error) => {
                let mut core = process.core();
                if core.turn_seq == turn {
                    core.steered = steered_before;
                }
                Ok(Admission::Unknown {
                    reason: format!("writing the steer to Claude Code failed: {error}"),
                })
            }
        }
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        let _admission = self.turns.lock().await;
        let process = self.current();
        let (turn, lines) = {
            let mut core = process.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            if !core.settle.is_active() {
                (false, core.stop_background_lines())
            } else if core.cancelled {
                return Ok(());
            } else {
                core.cancelled = true;
                core.muted = true;
                (true, core.stop_lines())
            }
        };
        let mut result = Ok(());
        for line in &lines {
            if process.write(line).await.is_err() {
                result = Err(HarnessError::Closed);
            }
        }
        if turn {
            process.core().finish_requested = true;
            process.wake.notify_one();
        }
        result
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        Some(self)
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        let process = self.current();
        let gate = process.core().reply(&request, &reply)?;
        process.wake.notify_one();
        if let Some(edits) = &process.edits {
            minicode_harness::shared::gate_ops::run(&**edits, gate.op).await;
        }
        let line = gate.reply;
        if let Err(error) = process.write(&line).await {
            process
                .core()
                .delivery_failed(format!("writing the reply to Claude Code failed: {error}"));
            process.wake.notify_one();
            return Err(HarnessError::Closed);
        }
        Ok(())
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        let idle = matches!(&op, SessionControl::IdleCompact { .. });
        let (launched, objectives) = match op {
            SessionControl::Compact {
                config,
                instructions,
                objectives,
            }
            | SessionControl::IdleCompact {
                config,
                instructions,
                objectives,
            } => (
                Launched {
                    config,
                    instructions,
                },
                objectives,
            ),
            op @ (SessionControl::Rewind { .. } | SessionControl::KeepQuestionOpen { .. }) => {
                return Err(HarnessError::Unsupported {
                    operation: op.name(),
                });
            }
        };
        let _turn = self.turns.lock().await;
        self.write_objectives(objectives.as_deref()).await?;
        let process = if idle {
            let process = self.current();
            let current = lock(&process.launched);
            if current.config != self.spawner.effective(&launched.config)
                || current.instructions != launched.instructions
            {
                return Ok(ControlOutcome::Compaction(Admission::rejected(
                    "idle compaction cannot reconfigure Claude Code",
                )));
            }
            drop(current);
            process
        } else {
            match self.process_for(launched).await {
                Ok(process) => process,
                Err(refused) => return Ok(ControlOutcome::Compaction(refused)),
            }
        };
        let content = vec![json!({"type": "text", "text": COMPACT_COMMAND})];
        Ok(ControlOutcome::Compaction(
            self.begin_compact(&process, content, idle).await,
        ))
    }

    async fn close(&self) -> ExitReceipt {
        self.link.stop.cancel();
        driver::wait_exit(&self.exit).await
    }

    fn replaces_process(&self, config: &TurnConfig, instructions: Option<&str>) -> bool {
        let next = Launched {
            config: self.spawner.effective(config),
            instructions: instructions.map(str::to_owned),
        };
        let process = self.current();
        !self.spawner.same_launch(&lock(&process.launched), &next)
    }
}

impl ClaudeSession {
    async fn begin_compact(&self, process: &Process, content: Vec<Value>, idle: bool) -> Admission {
        if !idle {
            return self.begin(process, content, true).await;
        }
        {
            let mut core = process.core();
            if !core.idle_compaction_ready() {
                return Admission::rejected("Claude Code execution is not quiescent");
            }
            core.begin_turn(true);
        }
        match process.write(&wire::user_message(content, None)).await {
            Ok(()) => Admission::Accepted,
            Err(error) => Admission::Unknown {
                reason: error.to_string(),
            },
        }
    }

    async fn write_objectives(&self, block: Option<&str>) -> Result<(), HarnessError> {
        let Some(path) = self.spawner.objectives_file.clone() else {
            return Ok(());
        };
        let bytes = block.unwrap_or_default().as_bytes().to_vec();
        tokio::task::spawn_blocking(move || minicode_platform::fs::write_atomic(&path, &bytes))
            .await
            .map_err(|error| HarnessError::Failed {
                message: format!("writing objectives failed: {error}"),
            })?
            .map_err(|error| HarnessError::Failed {
                message: format!("writing objectives failed: {error}"),
            })
    }
    fn current(&self) -> Arc<Process> {
        Arc::clone(&lock(&self.current))
    }

    async fn begin(&self, process: &Process, content: Vec<Value>, compact: bool) -> Admission {
        {
            let mut core = process.core();
            if core.exited {
                return Admission::rejected(NOT_RUNNING);
            }
            let joins = !compact && core.settle.is_active() && core.wake_turn;
            if core.settle.is_active() && !joins {
                return Admission::rejected(BUSY);
            }
            if !compact {
                core.suppress_wake = false;
            }
            if joins {
                core.wake_turn = false;
            } else {
                core.begin_turn(compact);
            }
        }
        match process.write(&wire::user_message(content, None)).await {
            Ok(()) => {
                process.core().has_transcript = true;
                Admission::Accepted
            }
            Err(error) => Admission::Unknown {
                reason: format!("writing the prompt to Claude Code failed: {error}"),
            },
        }
    }

    async fn process_for(&self, next: Launched) -> Result<Arc<Process>, Admission> {
        let next = Launched {
            config: self.spawner.effective(&next.config),
            ..next
        };
        let process = self.current();
        let same_launch = self.spawner.same_launch(&lock(&process.launched), &next);
        let mut control_failed = None;
        if same_launch {
            let busy = {
                let core = process.core();
                core.settle.is_active() && !core.wake_turn
            };
            if busy {
                return Err(Admission::rejected(BUSY));
            }
            process.core().reconfiguring = true;
            match process.apply_config(&next).await {
                Ok(()) => return Ok(process),
                Err(error) => {
                    tracing::warn!(
                        subsystem = "claude",
                        event = "harness.live_config",
                        "Claude Code live settings failed; resuming the turn in a new process: {error}"
                    );
                    control_failed = Some(error);
                }
            }
        }
        let ended = {
            let mut core = process.core();
            core.reconfiguring = false;
            if core.exited && control_failed.is_none() {
                return Err(Admission::rejected(NOT_RUNNING));
            }
            if core.settle.is_active() {
                if !core.exited {
                    return Err(Admission::rejected(BUSY));
                }
                let mut fx = Effects::default();
                let outcome = if self.link.stop.is_cancelled() || core.cancelled {
                    TurnOutcome::Cancelled
                } else {
                    TurnOutcome::failed(control_failed.unwrap_or_default())
                };
                core.exited(outcome, &mut fx);
                Some(fx.signals)
            } else {
                core.retired = true;
                None
            }
        };
        if let Some(signals) = ended {
            for signal in signals {
                let _ = self.link.signals.send(signal).await;
            }
            self.end(driver::wait_exit(&process.exit).await).await;
            return Err(Admission::rejected(NOT_RUNNING));
        }
        process.stop.cancel();
        let receipt = driver::wait_exit(&process.exit).await;
        if self.link.stop.is_cancelled() {
            self.end(receipt).await;
            return Err(Admission::rejected("the session was closed"));
        }
        let (native_id, has_transcript) = {
            let core = process.core();
            (core.native_id.clone(), core.has_transcript)
        };
        self.link.tasks.bind(&native_id);
        match launch(
            &self.spawner,
            &next,
            &native_id,
            has_transcript,
            true,
            &self.link,
        )
        .await
        {
            Ok((next, _)) => {
                *lock(&self.current) = Arc::clone(&next);
                Ok(next)
            }
            Err(LaunchFailed {
                error: error @ HarnessError::ConversationLost { .. },
                receipt: failed,
            }) => {
                self.link.exit.send_replace(Some(failed.unwrap_or(receipt)));
                Err(Admission::rejected_by(error))
            }
            Err(failed) => {
                self.end(failed.receipt.unwrap_or(receipt)).await;
                Err(Admission::rejected_by(failed.error))
            }
        }
    }

    async fn end(&self, receipt: ExitReceipt) {
        driver::end(&self.link.exit, &self.link.signals, receipt).await;
    }
}

async fn prompt_content(
    text: String,
    attachments: Vec<TurnAttachment>,
    ultrathink: bool,
) -> Result<Vec<Value>, HarnessError> {
    let mut blocks = tokio::task::spawn_blocking(move || content_blocks(&text, &attachments))
        .await
        .map_err(|error| HarnessError::Failed {
            message: format!("reading the attachments failed: {error}"),
        })??;
    if ultrathink
        && let Some(first) = blocks.first_mut()
        && first["type"] == "text"
        && let Some(text) = first["text"].as_str()
    {
        first["text"] = Value::String(profile::ultrathink_prefix(text));
    }
    Ok(blocks)
}

type StdoutLines = Pin<Box<dyn Stream<Item = Result<Value, LineError>> + Send>>;

fn run_gate(process: &Arc<Process>, gate: Gate) {
    let Some(edits) = process.edits.clone() else {
        let _ = process.stdin.send(&gate.reply);
        return;
    };
    let process = Arc::clone(process);
    tokio::spawn(async move {
        minicode_harness::shared::gate_ops::run(&*edits, gate.op).await;
        let _ = process.stdin.send(&gate.reply);
    });
}

mod codec;
use codec::*;

#[cfg(test)]
mod tests;
