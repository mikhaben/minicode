use std::collections::BTreeMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::core::{Core, Effects, Op, Task, answer_value};
use super::extension::{self, MODE_ENV, Written};
use super::protocol::{self, SpawnInput, model_ref};
use super::rpc::{Call, Limit, PiRpc, RpcError, seconds};
use super::{
    ABORT_TIMEOUT, COMPACT_TIMEOUT, INIT_TIMEOUT, PROMPT_ACK_TIMEOUT, REQUEST_TIMEOUT,
    STATS_TIMEOUT, TEXT_INIT_TIMEOUT,
};
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, EditGateSlot, ExitReceipt, FreshReason, HarnessError,
    HarnessEvent, HarnessSession, HarnessSignal, InPlaceFields, InputWrite, InteractionReply,
    NativeAction, NativeAdmission, NativeAgentControl, NativeAgentOperation, NativeRefusal,
    OpenedSession, ParkReceipt, PermissionDecision, ResumeRef, SIGNAL_CHANNEL_CAPACITY,
    SessionControl, SteerInput, SteerOutcome, TurnAttachment, TurnConfig, TurnInput,
    UserQuestionReply,
};
use minicode_harness::shared::driver::{self, Codec, Driven, Outlet, wait_exit};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, JsonlReader, LineError};
use minicode_harness::shared::output_tail::{Tail, exit_message};
use minicode_kernel::lock;
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity};
use minicode_platform::process::{CommandSpec, ExitInfo};
use minicode_protocol::sessions::{ApprovalDecision, RequestId};

const NOT_RUNNING: &str = "Pi is not running";
const BUSY: &str = "Pi is already running a turn";

const INIT: Limit = Limit {
    name: "pi_init_timeout",
    value: INIT_TIMEOUT,
};
const TEXT_INIT: Limit = Limit {
    name: "pi_text_init_timeout",
    value: TEXT_INIT_TIMEOUT,
};
pub(super) const STATS: Limit = Limit {
    name: "pi_stats_timeout",
    value: STATS_TIMEOUT,
};
const COMPACT: Limit = Limit {
    name: "pi_compact_timeout",
    value: COMPACT_TIMEOUT,
};
const ABORT: Limit = Limit {
    name: "pi_abort_timeout",
    value: ABORT_TIMEOUT,
};
pub(super) const REQUEST: Limit = Limit {
    name: "pi_request_timeout",
    value: REQUEST_TIMEOUT,
};
const PROMPT_ACK: Limit = Limit {
    name: "pi_prompt_ack_timeout",
    value: PROMPT_ACK_TIMEOUT,
};

pub(crate) struct Spawner {
    pub cwd: std::path::PathBuf,
    pub binary: std::path::PathBuf,
    pub env: EnvMap,
    pub guard: GuardConfig,
    pub state_dir: std::path::PathBuf,
    pub isolated: bool,
    pub in_place: InPlaceFields,
    pub edits: EditGateSlot,
}

pub(crate) use minicode_harness::api::Launched;

#[derive(Clone)]
struct Link {
    signals: mpsc::Sender<HarnessSignal>,
    stop: CancellationToken,
    exit: Arc<watch::Sender<Option<ExitReceipt>>>,
    objectives: Arc<Mutex<minicode_harness::shared::objectives::Objectives>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Marks {
    acked: u64,
    finished: u64,
}

pub(crate) struct Process {
    rpc: PiRpc,
    core: Mutex<Core>,
    ops: mpsc::UnboundedSender<Op>,
    stop: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    marks: watch::Receiver<Marks>,
    launched: Launched,
    identity: ProcessIdentity,
    edits: EditGateSlot,
}

impl Process {
    fn core(&self) -> MutexGuard<'_, Core> {
        lock(&self.core)
    }

    fn op(&self, op: Op) {
        let _ = self.ops.send(op);
    }

    async fn retire(&self) -> ExitReceipt {
        self.core().retired = true;
        self.stop.cancel();
        wait_exit(&self.exit).await
    }
}

pub(crate) struct PiSession {
    spawner: Spawner,
    link: Link,
    current: Mutex<Arc<Process>>,
    turns: tokio::sync::Mutex<()>,
    exit: watch::Receiver<Option<ExitReceipt>>,
    _stop_on_drop: DropGuard,
}

#[async_trait]
impl NativeAgentControl for PiSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        if op.action != NativeAction::Stop {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "pi-subagents takes no message for this subagent".into(),
            };
        }
        let _admission = self.turns.lock().await;
        let process = self.current();
        if let Err((reason, message)) = process.core().native_stop(&op.agent_key, &op.execution_key)
        {
            return NativeAdmission::Refused {
                reason,
                message: message.into(),
            };
        }
        match stop_background_runs(&process.rpc, &process.core, &[op.agent_key]).await {
            Ok(()) => NativeAdmission::Accepted,
            Err(error) => {
                process.core().background_stop_failed();
                NativeAdmission::Uncertain {
                    message: error.to_string(),
                }
            }
        }
    }
}

#[async_trait]
impl HarnessSession for PiSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        let _turn = self.turns.lock().await;
        let text = input.text.clone();
        let mut content = match content(input.text, input.attachments).await {
            Ok(content) if protocol::is_empty_content(&content) => {
                return Admission::rejected("the prompt is empty");
            }
            Ok(content) => content,
            Err(cause) => return Admission::rejected_by(cause),
        };
        let config = input.config.clone();
        let launched = Launched {
            config: input.config,
            instructions: input.instructions,
        };
        let process = match self.process_for(launched).await {
            Ok(process) => process,
            Err(refused) => return refused,
        };
        if let Err(reason) = idle(&process) {
            return Admission::rejected(reason);
        }
        process.core().suppress_wake = false;
        if let Err(reason) = apply_config(&process, &config).await {
            return Admission::rejected(reason);
        }
        let delivery = lock(&self.link.objectives).change(&text, input.objectives.as_deref());
        if let Some(delivery) = &delivery {
            let message = content
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            content.insert(
                "message".into(),
                Value::String(format!("{}\n\n{message}", delivery.text)),
            );
        }
        let mut command = Map::new();
        command.insert("type".into(), "prompt".into());
        command.extend(content);
        let command_only = command
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|text| text.trim_start().starts_with('/'));
        let (seq, generation, call) = match dispatch(&process, false, Value::Object(command), None)
        {
            Ok(dispatched) => dispatched,
            Err(error) => {
                return Admission::rejected(error.to_string());
            }
        };
        let admission = prompt(&process, seq, call, command_only).await;
        if admission == Admission::Accepted
            && let Some(delivery) = delivery
        {
            process.core().accept_objectives(seq, generation, delivery);
            process.op(Op::Flush);
        }
        admission
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        self.admit_steer(input, None).await
    }

    async fn safe_input(&self, id: String, input: SteerInput) -> InputWrite {
        match self.admit_steer(input, Some(id)).await {
            Ok(Admission::Rejected { reason, .. }) => InputWrite::Refused { reason },
            Ok(Admission::Unknown { reason }) => InputWrite::Unknown { reason },
            Ok(Admission::Accepted) => InputWrite::Written,
            Err(error) => InputWrite::Unknown {
                reason: error.to_string(),
            },
        }
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        Some(self)
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        let _admission = self.turns.lock().await;
        let process = self.current();
        let (seq, background) = {
            let mut fx = Effects::default();
            let mut core = process.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            let seq = core.stop(&mut fx);
            let background = if seq.is_none() {
                core.background_stop_ids()
            } else {
                Vec::new()
            };
            for line in fx.writes {
                let _ = process.rpc.send(line);
            }
            (seq, background)
        };
        if seq.is_none() {
            if !background.is_empty()
                && let Err(error) =
                    stop_background_runs(&process.rpc, &process.core, &background).await
            {
                process.core().background_stop_failed();
                process.stop.cancel();
                wait_exit(&process.exit).await;
                return Err(error);
            }
            process.stop.cancel();
            wait_exit(&process.exit).await;
            return Ok(());
        }
        let seq = seq.expect("the foreground stop has a turn");
        process.op(Op::Flush);
        let aborted = process.rpc.request(json!({"type": "abort"}), ABORT).await;
        if aborted.is_ok() {
            process.core().abort_answered();
        }
        process.op(Op::Finish {
            seq,
            outcome: minicode_harness::api::TurnOutcome::Cancelled,
        });
        process.stop.cancel();
        wait_exit(&process.exit).await;
        Ok(())
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        let process = self.current();
        let (line, event) = {
            let mut core = process.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            let approval = matches!(reply, InteractionReply::Approval(_));
            let waiting = core
                .take_waiting(&request.0, approval)
                .map_err(|message| HarnessError::Protocol { message })?;
            match reply {
                InteractionReply::Approval(decision) => {
                    let allow = decision == PermissionDecision::Allow;
                    let decision = if allow {
                        ApprovalDecision::Allow
                    } else {
                        ApprovalDecision::Deny
                    };
                    (
                        waiting.response(allow, None),
                        HarnessEvent::ApprovalResolved {
                            request_id: request,
                            decision,
                        },
                    )
                }
                InteractionReply::Answer(answer) => {
                    let value = match &answer {
                        UserQuestionReply::Answered { answers, custom } => {
                            answer_value(&waiting, answers, custom)
                        }
                        UserQuestionReply::Skipped => None,
                    };
                    let decision = if value.is_some() {
                        minicode_harness::api::QuestionDecision::Answered
                    } else {
                        minicode_harness::api::QuestionDecision::Skipped
                    };
                    (
                        waiting.response(value.is_some(), value.as_deref()),
                        HarnessEvent::QuestionResolved {
                            request_id: request,
                            decision,
                        },
                    )
                }
            }
        };
        process.op(Op::Emit(vec![event]));
        process.rpc.send(line).map_err(|_| HarnessError::Closed)
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        let idle = matches!(&op, SessionControl::IdleCompact { .. });
        match op {
            SessionControl::Compact {
                config,
                instructions,
                ..
            }
            | SessionControl::IdleCompact {
                config,
                instructions,
                ..
            } => Ok(ControlOutcome::Compaction(
                self.compact(
                    Launched {
                        config,
                        instructions,
                    },
                    idle,
                )
                .await,
            )),
            SessionControl::Rewind { .. } => self.rewind().await,
            op @ SessionControl::KeepQuestionOpen { .. } => Err(HarnessError::Unsupported {
                operation: op.name(),
            }),
        }
    }

    async fn park(&self) -> ParkReceipt {
        let wrote = self.current().core().wrote;
        ParkReceipt {
            exit: self.close().await,
            resume: None,
            empty: !wrote,
        }
    }

    async fn close(&self) -> ExitReceipt {
        self.link.stop.cancel();
        wait_exit(&self.exit).await
    }

    fn replaces_process(&self, config: &TurnConfig, instructions: Option<&str>) -> bool {
        let next = Launched {
            config: config.clone(),
            instructions: instructions.map(str::to_owned),
        };
        !self.spawner.in_place.keeps(&self.current().launched, &next)
    }
}

impl PiSession {
    async fn admit_steer(
        &self,
        input: SteerInput,
        id: Option<String>,
    ) -> Result<SteerOutcome, HarnessError> {
        let _admission = self.turns.lock().await;
        let content = match content(input.text, input.attachments).await {
            Ok(content) if protocol::is_empty_content(&content) => {
                return Ok(Admission::rejected("the steer is empty"));
            }
            Ok(content) => content,
            Err(cause) => return Ok(Admission::rejected_by(cause)),
        };
        let process = self.current();
        let mut command = Map::new();
        command.insert("type".into(), "prompt".into());
        command.insert("streamingBehavior".into(), "steer".into());
        command.extend(content);
        if let Some(id) = &id
            && let Some(Value::String(text)) = command.get_mut("message")
        {
            *text = super::steering::tracked_text(id, text);
        }
        let call = {
            let mut core = process.core();
            if core.exited {
                return Ok(Admission::rejected(NOT_RUNNING));
            }
            if !core.live() {
                return Ok(Admission::rejected("no running turn to steer"));
            }
            let call = process.rpc.call(Value::Object(command));
            if call.is_ok() {
                core.invalidate_idle();
                match &id {
                    Some(id) => core.steer_sent(id.clone()),
                    None => core.retained_untracked = true,
                }
            }
            call
        };
        let call = match call {
            Ok(call) => call,
            Err(error) => {
                return Ok(Admission::rejected(error.to_string()));
            }
        };
        Ok(match call.wait(REQUEST).await {
            Ok(answer) => {
                if let Some(id) = id {
                    process.core().steer_admitted(&id, &answer);
                    process.op(Op::InputAdmitted { id });
                }
                Admission::Accepted
            }
            Err(RpcError::Refused { message }) => {
                if let Some(id) = &id {
                    process.core().steer_refused(id);
                    process.op(Op::Flush);
                }
                Admission::rejected(message)
            }
            Err(error) => Admission::Unknown {
                reason: error.to_string(),
            },
        })
    }

    fn current(&self) -> Arc<Process> {
        Arc::clone(&lock(&self.current))
    }

    pub(super) async fn last_assistant_text(&self) -> Option<String> {
        let data = self
            .current()
            .rpc
            .request(json!({"type": "get_last_assistant_text"}), REQUEST)
            .await
            .ok()?;
        data.get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    }

    async fn compact(&self, launched: Launched, automatic: bool) -> Admission {
        let _turn = self.turns.lock().await;
        let config = launched.config.clone();
        let process = if automatic {
            let process = self.current();
            if !self.spawner.in_place.keeps(&process.launched, &launched) {
                return Admission::rejected("idle compaction cannot replace Pi");
            }
            process
        } else {
            match self.process_for(launched).await {
                Ok(process) => process,
                Err(refused) => return refused,
            }
        };
        if let Err(reason) = idle(&process) {
            return Admission::rejected(reason);
        }
        if automatic {
            let core = process.core();
            let thinking = config.model_settings.get("thinking").map(String::as_str);
            if config
                .model
                .as_deref()
                .is_some_and(|model| core.model.as_deref() != Some(model))
                || thinking.is_some_and(|thinking| core.thinking.as_deref() != Some(thinking))
            {
                return Admission::rejected("idle compaction cannot reconfigure Pi");
            }
        } else if let Err(reason) = apply_config(&process, &config).await {
            return Admission::rejected(reason);
        }
        let generation = if automatic {
            let generation = process.core().activity_generation;
            let state = match process
                .rpc
                .request(json!({"type": "get_state"}), REQUEST)
                .await
            {
                Ok(state) => state,
                Err(error) => return Admission::rejected(error.to_string()),
            };
            if !protocol::positively_idle(&state) {
                return Admission::rejected("Pi did not confirm quiescence");
            }
            Some(generation)
        } else {
            None
        };
        let (seq, _, call) = match dispatch(&process, true, json!({"type": "compact"}), generation)
        {
            Ok(dispatched) => dispatched,
            Err(error) => {
                return Admission::rejected(error.to_string());
            }
        };
        let ops = process.ops.clone();
        tokio::spawn(async move {
            let result = call.wait(COMPACT).await.map_err(|error| error.to_string());
            let _ = ops.send(Op::Compacted { seq, result });
        });
        let mut marks = process.marks.clone();
        let started = marks.wait_for(|marks| marks.acked >= seq || marks.finished >= seq);
        match tokio::time::timeout(PROMPT_ACK.value, started).await {
            Ok(Ok(_)) => Admission::Accepted,
            Ok(Err(_)) => Admission::Unknown {
                reason: "Pi exited before it started compacting".into(),
            },
            Err(_) => Admission::Unknown {
                reason: format!(
                    "Pi did not start compacting within {}={}",
                    PROMPT_ACK.name,
                    seconds(PROMPT_ACK.value)
                ),
            },
        }
    }

    async fn rewind(&self) -> Result<ControlOutcome, HarnessError> {
        let _turn = self.turns.lock().await;
        let process = self.current();
        idle(&process).map_err(|message| HarnessError::Protocol { message })?;
        let messages = process
            .rpc
            .request(json!({"type": "get_fork_messages"}), REQUEST)
            .await
            .map_err(harness_error)?;
        let entry = protocol::last_fork_entry(&messages).ok_or_else(|| HarnessError::Protocol {
            message: "Pi has no user message to rewind".into(),
        })?;
        let fork = process
            .rpc
            .call(json!({"type": "fork", "entryId": entry}))
            .map_err(harness_error)?;
        let fork = match fork.wait(REQUEST).await {
            Ok(data) => data,
            Err(error) => {
                return Ok(ControlOutcome::RewindUncertain {
                    reason: error.to_string(),
                });
            }
        };
        if fork.get("cancelled") == Some(&Value::Bool(true)) {
            return Err(HarnessError::Protocol {
                message: "Pi cancelled the rewind".into(),
            });
        }
        let state = match process
            .rpc
            .request(json!({"type": "get_state"}), REQUEST)
            .await
        {
            Ok(data) => protocol::session_state(&data),
            Err(error) => {
                return Ok(ControlOutcome::RewindUncertain {
                    reason: error.to_string(),
                });
            }
        };
        let Some(id) = state.session_id else {
            return Ok(ControlOutcome::RewindUncertain {
                reason: "Pi did not report the session the rewind forked".into(),
            });
        };
        let written = state.session_file.as_deref().is_none_or(Path::exists);
        let derived = {
            let mut core = process.core();
            core.session_id = id.clone();
            core.session_file = state.session_file.clone();
            core.wrote = written;
            lock(&core.objectives).derive()
        };
        if let Some(HarnessSignal::Event(event)) = derived {
            process.op(Op::EmitAny(vec![event]));
        }
        Ok(ControlOutcome::Rewound {
            resume: Some(ResumeRef(id)),
        })
    }

    async fn process_for(&self, next: Launched) -> Result<Arc<Process>, Admission> {
        let process = self.current();
        if self.spawner.in_place.keeps(&process.launched, &next) {
            return Ok(process);
        }
        idle(&process).map_err(Admission::rejected)?;
        let receipt = process.retire().await;
        if self.link.stop.is_cancelled() {
            self.end(receipt).await;
            return Err(Admission::rejected("the session was closed"));
        }
        let (id, wrote) = {
            let core = process.core();
            (core.session_id.clone(), core.wrote)
        };
        let resume = wrote.then_some(id.as_str());
        match launch(&self.spawner, &next, resume, false, true, &self.link).await {
            Ok((next, notice, _)) => {
                bind(&self.link, &next, notice).await;
                *lock(&self.current) = Arc::clone(&next);
                Ok(next)
            }
            Err(error @ HarnessError::ConversationLost { .. }) => {
                self.link.exit.send_replace(Some(receipt));
                Err(Admission::rejected_by(error))
            }
            Err(error) => {
                self.end(receipt).await;
                Err(Admission::rejected_by(error))
            }
        }
    }

    async fn end(&self, receipt: ExitReceipt) {
        driver::end(&self.link.exit, &self.link.signals, receipt).await;
    }
}

fn idle(process: &Process) -> Result<(), String> {
    let core = process.core();
    if core.exited {
        return Err(NOT_RUNNING.into());
    }
    if core.turn.is_some() {
        return Err(BUSY.into());
    }
    Ok(())
}

async fn apply_config(process: &Process, config: &TurnConfig) -> Result<(), String> {
    let requested = config
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let reference = requested.and_then(|model| Some((model, model_ref(model)?)));
    let current = process.core().model.clone();
    if let Some((model, (provider, id))) = reference {
        if current.as_deref() != Some(model) {
            let data = process
                .rpc
                .request(
                    json!({"type": "set_model", "provider": provider, "modelId": id}),
                    REQUEST,
                )
                .await
                .map_err(|error| error.to_string())?;
            let mut core = process.core();
            if let Some(window) = protocol::count_field(&data, "contextWindow").filter(|n| *n > 0) {
                core.context_window = Some(window);
            }
        }
        process.core().model = Some(model.to_owned());
    }
    let thinking = config
        .model_settings
        .get("thinking")
        .map(String::as_str)
        .filter(|level| protocol::is_thinking_level(level));
    let current = process.core().thinking.clone();
    if let Some(level) = thinking
        && current.as_deref() != Some(level)
    {
        let result = process
            .rpc
            .request(
                json!({"type": "set_thinking_level", "level": level}),
                REQUEST,
            )
            .await;
        match result {
            Ok(_) => {
                let running = process.core().thinking.clone();
                if let Some(running) = running.filter(|running| running != level) {
                    process.op(Op::EmitAny(vec![HarnessEvent::ConfigChanged {
                        model: None,
                        model_settings: BTreeMap::from([("thinking".to_owned(), running)]),
                    }]));
                }
            }
            Err(error) => {
                if let Some(previous) = current {
                    process.op(Op::EmitAny(vec![HarnessEvent::ConfigChanged {
                        model: None,
                        model_settings: BTreeMap::from([("thinking".to_owned(), previous)]),
                    }]));
                }
                return Err(error.to_string());
            }
        }
    }
    let live = process.core().model.clone();
    if let Some(live) = live.filter(|live| model_ref(live).is_some())
        && requested != Some(live.as_str())
    {
        process.op(Op::EmitAny(vec![HarnessEvent::ConfigChanged {
            model: Some(format!("pi:{live}")),
            model_settings: BTreeMap::new(),
        }]));
    }
    Ok(())
}

fn dispatch(
    process: &Process,
    compact: bool,
    command: Value,
    idle_generation: Option<u64>,
) -> Result<(u64, u64, Call), RpcError> {
    let mut core = process.core();
    if idle_generation.is_some_and(|generation| {
        generation != core.activity_generation || !core.idle_compaction_ready()
    }) {
        return Err(RpcError::Refused {
            message: "Pi execution changed before idle compaction".into(),
        });
    }
    let call = process.rpc.call(command)?;
    core.forget_steers();
    let seq = core.begin(compact);
    let generation = core.objectives_generation;
    drop(core);
    process.op(Op::Flush);
    Ok((seq, generation, call))
}

async fn prompt(process: &Process, seq: u64, call: Call, command_only: bool) -> Admission {
    let mut marks = process.marks.clone();
    tokio::select! {
        biased;
        result = call.wait(PROMPT_ACK) => match result {
            Ok(data) => {
                process.op(Op::PromptAck {
                    seq,
                    command_only: command_only || data.get("disposition").and_then(Value::as_str) == Some("handled"),
                });
                Admission::Accepted
            }
            Err(RpcError::Refused { message }) => {
                abandon(process, seq, &message);
                if protocol::asks_sign_in(&message) {
                    Admission::rejected_by(HarnessError::NotAuthenticated { hint: message })
                } else {
                    Admission::rejected(message)
                }
            }
            Err(error) => Admission::Unknown { reason: error.to_string() },
        },
        finished = marks.wait_for(|marks| marks.finished >= seq) => match finished {
            Ok(_) => Admission::Accepted,
            Err(_) => Admission::Unknown {
                reason: "Pi exited before it answered prompt".into(),
            },
        },
    }
}

fn abandon(process: &Process, seq: u64, reason: &str) {
    let mut fx = Effects::default();
    process.core().abandon(seq, reason, &mut fx);
    for line in fx.writes {
        let _ = process.rpc.send(line);
    }
    process.op(Op::Flush);
}

fn harness_error(error: RpcError) -> HarnessError {
    match error {
        RpcError::Closed { .. } => HarnessError::Closed,
        other => HarnessError::Protocol {
            message: other.to_string(),
        },
    }
}

async fn stop_background_runs(
    rpc: &PiRpc,
    core: &Mutex<Core>,
    run_ids: &[String],
) -> Result<(), HarnessError> {
    for run_id in run_ids {
        lock(core).begin_background_stop_command(run_id);
        let response = rpc
            .request(
                json!({"type": "prompt", "message": format!("/subagents-stop {run_id}")}),
                REQUEST,
            )
            .await
            .map_err(harness_error)?;
        if response.get("disposition").and_then(Value::as_str) != Some("handled") {
            lock(core).background_stop_failed();
            return Err(HarnessError::Protocol {
                message: format!("Pi did not handle the stop for background subagent {run_id}"),
            });
        }
        match lock(core).take_background_stop_result(run_id) {
            Some(Ok(())) => {}
            Some(Err(message)) => return Err(HarnessError::Protocol { message }),
            None => {
                return Err(HarnessError::Protocol {
                    message: format!(
                        "pi-subagents returned no terminal stop receipt for background run {run_id}"
                    ),
                });
            }
        }
    }
    Ok(())
}

fn write_all(rpc: &PiRpc, lines: impl IntoIterator<Item = Value>) -> Result<(), HarnessError> {
    for line in lines {
        rpc.send(line).map_err(write_failure)?;
    }
    Ok(())
}

fn write_failure(error: RpcError) -> HarnessError {
    match error {
        RpcError::QueueFull(limit) => HarnessError::LimitExceeded(limit),
        other => HarnessError::Protocol {
            message: other.to_string(),
        },
    }
}

async fn content(
    text: String,
    attachments: Vec<TurnAttachment>,
) -> Result<Map<String, Value>, HarnessError> {
    tokio::task::spawn_blocking(move || protocol::prompt_content(&text, &attachments))
        .await
        .map_err(|error| HarnessError::Failed {
            message: format!("reading the attachments failed: {error}"),
        })?
}

type StdoutLines = Pin<Box<dyn Stream<Item = Result<Value, LineError>> + Send>>;

fn spawn_task(process: &Arc<Process>, task: Task) {
    let rpc = process.rpc.clone();
    let ops = process.ops.clone();
    let edits = process.edits.clone();
    tokio::spawn(async move {
        let op = match task {
            Task::Gate { op, reply } => {
                if let Some(edits) = edits {
                    minicode_harness::shared::gate_ops::run(&*edits, op).await;
                }
                let _ = rpc.send(reply);
                return;
            }
            Task::Abort => {
                let _ = rpc.request(json!({"type": "abort"}), ABORT).await;
                return;
            }
            Task::DialogTimeout { id, after } => {
                tokio::time::sleep(after).await;
                Op::DialogExpired { id }
            }
            Task::ConfirmIdle { seq, generation } => Op::Idle {
                seq,
                generation,
                busy: rpc
                    .request(json!({"type": "get_state"}), STATS)
                    .await
                    .ok()
                    .map(|data| protocol::session_state(&data).busy),
            },
            Task::Stats { seq, generation } => Op::Stats {
                seq,
                generation,
                context: rpc
                    .request(json!({"type": "get_session_stats"}), STATS)
                    .await
                    .ok()
                    .and_then(|data| protocol::context_from_session_stats(&data)),
            },
        };
        let _ = ops.send(op);
    });
}

mod codec;
use codec::*;

mod launch;
pub(crate) use launch::*;

#[cfg(test)]
mod tests;
