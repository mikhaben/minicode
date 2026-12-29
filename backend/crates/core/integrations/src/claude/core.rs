use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::gates::{self, Gate, GateOp};
use super::settle::{Agent, Settle, Task};
use super::subagent::{self, Parent};
use super::tasks::Tasks;
use super::wire::{self, ControlReply, ControlRequest, StreamDelta, TaskEvent, ToolProgress};
use super::{agents, limits, profile, questions, tools};
use minicode_harness::api::stream_text::snapshot_remainder;
use minicode_harness::api::{
    CallEnd, ExitReceipt, HarnessError, HarnessEvent, HarnessSignal, InteractionReply,
    NativeAgentObservation, NativeExecutionObservation, PermissionDecision, QuestionDecision,
    ResumeRef, TurnConfig, TurnOutcome, UserQuestionReply,
};
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, FallbackReason, NativeControlProfile, NativeExecutionState,
    RequestId, RuntimeMode, Wake, WakeReason,
};

const CANCEL_QUEUED: &str = "interrupt_cancel_queued_v1";

const UNCONFIRMED_COMPACTION: &str = "Claude Code did not confirm context compaction";

const SUBAGENT_FINISHED: &str = "Subagent finished.";

const SUBAGENT_FAILED: &str = "Subagent failed.";

struct ContextProbe {
    id: String,
    fallback: Option<u64>,
    moved: bool,
}

#[derive(Default)]
pub(crate) struct Effects {
    pub signals: Vec<HarnessSignal>,
    pub writes: Vec<Value>,
    pub gates: Vec<Gate>,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Readiness {
    Starting,
    Ready,
    Abandoned,
    Refused(String),
    Exited {
        message: String,
        no_conversation: bool,
        timed_out: bool,
        receipt: ExitReceipt,
    },
}

struct Tool {
    id: String,
    name: String,
    input: Value,
    partial: String,
    completion: InputCompletion,
    #[cfg(test)]
    parse_attempts: usize,
    title: String,
    complete: bool,
}

#[derive(Default)]
struct InputCompletion {
    depth: u32,
    in_string: bool,
    escaped: bool,
}

impl InputCompletion {
    fn push(&mut self, fragment: &str) -> bool {
        let mut closed = false;
        for byte in fragment.bytes() {
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else {
                    match byte {
                        b'\\' => self.escaped = true,
                        b'"' => self.in_string = false,
                        _ => {}
                    }
                }
            } else {
                match byte {
                    b'"' => self.in_string = true,
                    b'{' | b'[' => self.depth += 1,
                    b'}' | b']' if self.depth > 0 => {
                        self.depth -= 1;
                        closed |= self.depth == 0;
                    }
                    _ => {}
                }
            }
        }
        closed
    }
}

struct Approval {
    id: String,
    input: Value,
    call_id: Option<String>,
}

struct Question {
    id: String,
    input: Value,
    asked: HarnessEvent,
}

#[derive(Default)]
struct Turn {
    compact: bool,
    compaction_confirmed: bool,
    text: String,
    reasoning: String,
    message_open: bool,
    tools: Vec<Tool>,
    blocks: Vec<(u64, String)>,
    task_notes: Vec<String>,
    limited: bool,
    unauthorized: bool,
    unavailable: Option<FallbackReason>,
    account_block: Option<minicode_protocol::accounts::UsageFailureReason>,
    open_tools: Vec<String>,
}

impl Turn {
    fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.id == id)
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut Tool> {
        self.tools.iter_mut().find(|tool| tool.id == id)
    }
}

pub(crate) struct Core {
    pub(crate) objectives: Arc<Mutex<minicode_harness::shared::objectives::Objectives>>,
    pub(crate) objectives_generation: u64,
    pub(crate) settle: Settle,
    turn: Turn,
    pub(crate) turn_seq: u64,
    pub(crate) readiness: Readiness,
    approvals: Vec<Approval>,
    questions: Vec<Question>,
    shown: Option<String>,
    pub(crate) muted: bool,
    pub(crate) suppress_wake: bool,
    pub(crate) efforts: agents::Efforts,
    agent_efforts: HashMap<String, Option<String>>,
    stopped_running: bool,
    cli_busy: bool,
    pub(crate) wake_turn: bool,
    wake_summary: Option<String>,
    background_rows: Vec<(String, String)>,
    background: (Vec<String>, usize),
    reported_execution: Vec<String>,
    reported_agents: Vec<String>,
    reported_execution_known: Option<bool>,
    pub(crate) pending_inputs: HashSet<String>,
    pub(crate) cancelled: bool,
    pub(crate) finish_requested: bool,
    failed: Option<String>,
    retry_since: Option<Instant>,
    pub(crate) exited: bool,
    pub(crate) retired: bool,
    pub(crate) reconfiguring: bool,
    pub(crate) steered: bool,
    pub(crate) cancel_queued: Arc<AtomicBool>,
    pub(crate) native_id: String,
    pub(crate) has_transcript: bool,
    model: Option<String>,
    full_access: bool,
    pub(crate) ultrathink: bool,
    refused: Option<limits::Refusal>,
    init_model: Option<String>,
    response_model: Option<String>,
    context_probe: Option<ContextProbe>,
    context_reported: bool,
    pub(crate) asks_context: bool,
    context_ids: u64,
    control_ids: u64,
    local_ids: u64,
    outbox: Vec<HarnessSignal>,
    tasks: Tasks,
    transcripts: Option<PathBuf>,
}

impl Core {
    pub(crate) fn objectives_accepted(
        &mut self,
        generation: u64,
        delivery: minicode_harness::shared::objectives::Delivery,
    ) {
        if generation == self.objectives_generation {
            let signal = self
                .objectives
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .accepted(delivery);
            self.outbox.push(signal);
        }
    }
    pub(crate) fn apply_config(&mut self, config: &TurnConfig) {
        self.full_access = config.runtime_mode == RuntimeMode::FullAccess;
        self.ultrathink = profile::ultrathink(config);
        self.efforts.session = profile::session_effort(config);
    }

    pub(crate) fn objectives_reset(&mut self) {
        let cleared = self
            .objectives
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.outbox.extend(cleared);
    }

    pub(crate) fn new(
        native_id: &str,
        config: &TurnConfig,
        has_transcript: bool,
        tasks: Tasks,
        transcripts: Option<PathBuf>,
    ) -> Self {
        Self {
            objectives: Arc::default(),
            objectives_generation: 0,
            settle: Settle::default(),
            turn: Turn::default(),
            turn_seq: 0,
            readiness: Readiness::Starting,
            approvals: Vec::new(),
            questions: Vec::new(),
            shown: None,
            muted: false,
            suppress_wake: false,
            efforts: agents::Efforts {
                session: profile::session_effort(config),
                ..agents::Efforts::default()
            },
            agent_efforts: HashMap::new(),
            stopped_running: false,
            cli_busy: false,
            wake_turn: false,
            wake_summary: None,
            background_rows: Vec::new(),
            background: (Vec::new(), 0),
            reported_execution: Vec::new(),
            reported_agents: Vec::new(),
            reported_execution_known: None,
            pending_inputs: HashSet::new(),
            cancelled: false,
            finish_requested: false,
            failed: None,
            retry_since: None,
            exited: false,
            retired: false,
            reconfiguring: false,
            steered: false,
            cancel_queued: Arc::default(),
            native_id: native_id.into(),
            has_transcript,
            model: config.model.clone(),
            full_access: config.runtime_mode == RuntimeMode::FullAccess,
            ultrathink: profile::ultrathink(config),
            refused: None,
            init_model: None,
            response_model: None,
            context_probe: None,
            context_reported: false,
            asks_context: true,
            context_ids: 0,
            control_ids: 0,
            local_ids: 0,
            outbox: Vec::new(),
            tasks,
            transcripts,
        }
    }

    pub(crate) fn next_control_id(&mut self) -> String {
        self.control_ids += 1;
        format!("mc_{}", self.control_ids)
    }

    fn next_local_id(&mut self) -> String {
        self.local_ids += 1;
        format!("local-{}", self.local_ids)
    }

    pub(crate) fn begin_turn(&mut self, compact: bool) {
        self.settle.begin();
        self.reset_turn(compact);
    }

    pub(crate) fn compacting(&self) -> bool {
        self.settle.is_active() && self.turn.compact
    }

    fn begin_wake(&mut self, fx: &mut Effects) {
        let summary = self.wake_summary.take();
        self.settle.begin_wake();
        self.reset_turn(false);
        self.wake_turn = true;
        fx.signals.push(HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Background,
                summary,
            },
        });
    }

    fn reset_turn(&mut self, compact: bool) {
        self.turn = Turn {
            compact,
            ..Turn::default()
        };
        self.turn_seq += 1;
        self.muted = false;
        self.wake_turn = false;
        self.wake_summary = None;
        self.cancelled = false;
        self.finish_requested = false;
        self.failed = None;
        self.retry_since = None;
        self.steered = false;
    }

    fn interrupt_line(&mut self) -> Value {
        let mut interrupt = json!({"subtype": "interrupt"});
        if self.cancel_queued.load(Ordering::Relaxed) {
            interrupt["cancel_queued"] = Value::Bool(true);
        }
        let id = self.next_control_id();
        wire::control_request(&id, interrupt)
    }

    pub(crate) fn ask_context(&mut self, fallback: Option<u64>) -> Option<Value> {
        if !self.asks_context {
            return None;
        }
        self.context_ids += 1;
        let id = format!("mc_context_{}", self.context_ids);
        let line = wire::control_request(
            &id,
            json!({"subtype": "get_context_usage", "detail": "summary"}),
        );
        self.context_probe = Some(ContextProbe {
            id,
            fallback,
            moved: false,
        });
        Some(line)
    }

    fn context_answered(&mut self, reply: ControlReply, fx: &mut Effects) {
        let Some(probe) = self.context_probe.take() else {
            return;
        };
        let (used, window) = reply
            .payload
            .as_ref()
            .map(limits::reported_context)
            .unwrap_or_default();
        let used = used.filter(|_| !probe.moved);
        self.context_reported |= window.is_some();
        let window = window.or(probe.fallback);
        if used.is_some() || window.is_some() {
            fx.signals
                .push(event(HarnessEvent::Context { used, window }));
        }
    }

    pub(crate) fn reply(
        &mut self,
        request: &RequestId,
        reply: &InteractionReply,
    ) -> Result<Gate, HarnessError> {
        if self.exited {
            return Err(HarnessError::Closed);
        }
        let id = request.0.as_str();
        if let Some(at) = self.approvals.iter().position(|known| known.id == id) {
            let InteractionReply::Approval(decision) = reply else {
                return Err(HarnessError::Protocol {
                    message: format!(
                        "Claude Code's request {id} is a permission request, not a question"
                    ),
                });
            };
            let approval = self.approvals.remove(at);
            self.outbox.push(event(HarnessEvent::ApprovalResolved {
                request_id: request.clone(),
                decision: match decision {
                    PermissionDecision::Allow => ApprovalDecision::Allow,
                    PermissionDecision::Deny { .. } => ApprovalDecision::Deny,
                },
            }));
            if matches!(decision, PermissionDecision::Allow)
                && let Some(running) = approval
                    .call_id
                    .as_deref()
                    .and_then(|call_id| self.allowed_tool(call_id))
            {
                self.outbox.push(event(running));
            }
            let line =
                wire::control_response(id, wire::permission_result(decision, &approval.input));
            let op = match (decision, approval.call_id) {
                (PermissionDecision::Allow, Some(call_id)) => GateOp::Granted(call_id),
                (PermissionDecision::Deny { .. }, Some(call_id)) => GateOp::Closed {
                    call_id,
                    end: CallEnd::Denied,
                },
                (_, None) => GateOp::None,
            };
            return Ok(Gate { op, reply: line });
        }
        if let Some(at) = self.questions.iter().position(|q| q.id == id) {
            let InteractionReply::Answer(answer) = reply else {
                return Err(HarnessError::Protocol {
                    message: format!(
                        "Claude Code's request {id} is a question, not a permission request"
                    ),
                });
            };
            let question = self.questions.remove(at);
            let (decision, result) = match answer {
                UserQuestionReply::Answered { answers, custom } => (
                    QuestionDecision::Answered,
                    wire::permission_result(
                        &PermissionDecision::Allow,
                        &questions::allow_input(&question.input, answers, custom)
                            .map_err(|message| HarnessError::Protocol { message })?,
                    ),
                ),
                UserQuestionReply::Skipped => {
                    (QuestionDecision::Skipped, skipped_question(&question.input))
                }
            };
            let mut out = std::mem::take(&mut self.outbox);
            self.resolve_question(&question.id, decision, &mut out);
            self.outbox = out;
            return Ok(Gate {
                op: GateOp::None,
                reply: wire::control_response(id, result),
            });
        }
        Err(HarnessError::Protocol {
            message: format!("Claude Code has no pending request {id}"),
        })
    }

    pub(crate) fn delivery_failed(&mut self, message: String) {
        if self.settle.is_active() {
            self.failed = Some(message);
        }
    }

    pub(crate) fn stop_lines(&mut self) -> Vec<Value> {
        self.suppress_wake = true;
        self.stopped_running = true;
        let mut lines = Vec::new();
        for approval in std::mem::take(&mut self.approvals) {
            self.outbox.push(event(HarnessEvent::ApprovalResolved {
                request_id: RequestId(approval.id.clone()),
                decision: ApprovalDecision::Cancelled,
            }));
            let deny = PermissionDecision::Deny { message: None };
            lines.push(wire::control_response(
                &approval.id,
                wire::permission_result(&deny, &approval.input),
            ));
        }
        let shown = self.shown.take();
        for question in std::mem::take(&mut self.questions) {
            if shown.as_deref() == Some(question.id.as_str()) {
                self.outbox.push(event(HarnessEvent::QuestionResolved {
                    request_id: RequestId(question.id.clone()),
                    decision: QuestionDecision::Skipped,
                }));
            }
            lines.push(wire::control_response(
                &question.id,
                skipped_question(&question.input),
            ));
        }
        lines.extend(self.stop_background_lines());
        lines.push(self.interrupt_line());
        lines
    }

    pub(crate) fn stop_background_lines(&mut self) -> Vec<Value> {
        self.suppress_wake = true;
        let tasks: Vec<String> = self
            .settle
            .tasks()
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        tasks
            .into_iter()
            .map(|task| {
                let id = self.next_control_id();
                wire::control_request(&id, json!({"subtype": "stop_task", "task_id": task}))
            })
            .collect()
    }

    pub(crate) fn stop_agent_line(&mut self, task_id: &str, execution: &str) -> Option<Value> {
        let current = self.settle.agents().iter().any(|(id, agent)| {
            id == task_id && agent.backgrounded && execution_key(id, agent) == execution
        });
        if !current {
            return None;
        }
        let id = self.next_control_id();
        Some(wire::control_request(
            &id,
            json!({"subtype": "stop_task", "task_id": task_id}),
        ))
    }

    pub(crate) fn wake(&mut self, fx: &mut Effects) {
        let outbox = std::mem::take(&mut self.outbox);
        if self.settle.is_active() {
            fx.signals.extend(outbox);
        } else {
            fx.signals.extend(outbox.into_iter().filter(|signal| {
                matches!(
                    signal,
                    HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { .. })
                )
            }));
        }
        if let Some(message) = self.failed.take()
            && self.settle.end()
        {
            self.close_turn(TurnOutcome::failed(message), false, fx);
        }
        if std::mem::take(&mut self.finish_requested) && self.settle.end() {
            self.close_turn(TurnOutcome::Cancelled, true, fx);
        }
    }

    pub(crate) fn tick(&mut self, now: Instant, fx: &mut Effects) {
        self.settle.tick(now);
        self.retry_window_tick(now, fx);
        self.sync_background(fx);
        self.settled(fx);
    }

    pub(crate) fn exited(&mut self, outcome: TurnOutcome, fx: &mut Effects) {
        self.exited = true;
        self.approvals.clear();
        self.questions.clear();
        self.shown = None;
        if self.settle.end() {
            self.close_turn(outcome, false, fx);
        }
        let now = Instant::now();
        let agents: Vec<String> = self
            .settle
            .agents()
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        for id in agents {
            let ended = NativeExecutionState::Interrupted;
            self.complete_agent(&id, "failed", ended, None, now, fx);
        }
    }

    fn settled(&mut self, fx: &mut Effects) {
        if let Some(outcome) = self.settle.take_finished() {
            self.close_turn(outcome, true, fx);
        }
    }

    fn close_turn(&mut self, outcome: TurnOutcome, completes: bool, fx: &mut Effects) {
        let turn = std::mem::take(&mut self.turn);
        self.retry_since = None;
        self.steered = false;
        self.wake_turn = false;
        if completes {
            fx.signals.push(event(HarnessEvent::MessageCompleted));
            fx.signals.push(event(HarnessEvent::ReasoningCompleted));
        }
        let outcome = match outcome {
            TurnOutcome::Completed if turn.compact && !turn.compaction_confirmed => {
                TurnOutcome::Failed {
                    message: UNCONFIRMED_COMPACTION.into(),
                    auth_required: false,
                    unavailable: None,
                }
            }
            other => other,
        };
        fx.signals.push(HarnessSignal::TurnSettled { outcome });
    }

    fn turn_event(&self, event: HarnessEvent, fx: &mut Effects) {
        if self.settle.is_active() {
            fx.signals.push(HarnessSignal::Event(event));
        }
    }

    pub(crate) fn line(&mut self, rec: &Value, now: Instant, fx: &mut Effects) {
        self.handle(rec, now, fx);
        self.sync_background(fx);
        self.settled(fx);
    }

    fn handle(&mut self, rec: &Value, now: Instant, fx: &mut Effects) {
        let kind = wire::kind(rec);
        if kind == Some("command_lifecycle") {
            if let (Some(id), Some(state)) = (
                wire::str_field(rec, "command_uuid"),
                wire::str_field(rec, "state"),
            ) {
                if matches!(
                    state,
                    "started" | "cancelled" | "refused" | "completed" | "discarded"
                ) {
                    self.pending_inputs.remove(id);
                }
                fx.signals.push(HarnessSignal::InputLifecycle {
                    id: id.into(),
                    state: state.into(),
                });
            }
            return;
        }
        if kind == Some("keep_alive") {
            return;
        }
        if let Some(id) = wire::control_cancel_id(rec) {
            self.withdraw(id, fx);
            return;
        }
        if let Some(request) = wire::parse_control_request(rec) {
            self.control_request(request, fx);
            return;
        }
        if let Some(reply) = wire::control_reply(rec)
            && self
                .context_probe
                .as_ref()
                .is_some_and(|probe| probe.id == reply.id)
        {
            self.context_answered(reply, fx);
        }
        let state = match (kind, wire::subtype(rec)) {
            (Some("system"), Some("session_state_changed")) => wire::str_field(rec, "state"),
            _ => None,
        };
        let starts = !self.settle.is_active()
            && !self.stopped_running
            && match state {
                Some(state) => state == "running",
                None => {
                    (!self.settle.state_reported() || self.cli_busy)
                        && kind == Some("system")
                        && wire::subtype(rec) == Some("init")
                        && !wire::is_subagent(rec)
                }
            };
        if let Some(state) = state {
            self.settle.reports_state();
            self.cli_busy = state != "idle";
            if state == "idle" {
                self.stopped_running = false;
            }
        }
        if starts {
            if self.suppress_wake {
                fx.writes.push(self.interrupt_line());
                tracing::info!(event = "harness.wake_suppressed", subsystem = "claude");
            } else {
                self.begin_wake(fx);
            }
        }
        if self.muted {
            if let Some(task) = wire::task_event(rec) {
                self.task(task, now, fx);
            }
            return;
        }
        if let Some(state) = state {
            self.settle.session_state(state);
            return;
        }
        if let Some(id) = wire::session_id(rec)
            && id != self.native_id
        {
            self.native_id = id.into();
            self.tasks.bind(id);
            fx.signals.push(HarnessSignal::Bound {
                resume: ResumeRef(id.into()),
                model: self.model.clone(),
                transcript: transcript_file(self.transcripts.as_deref(), id),
            });
        }
        let subagent = wire::is_subagent(rec);
        if wire::is_init(rec) {
            fx.ready = !subagent;
            if let Some(capabilities) = rec.get("capabilities").and_then(Value::as_array)
                && !capabilities.is_empty()
            {
                self.cancel_queued.store(
                    capabilities.iter().any(|c| c == CANCEL_QUEUED),
                    Ordering::Relaxed,
                );
            }
            if wire::subtype(rec) == Some("init") {
                if !subagent {
                    fx.signals.push(HarnessSignal::InputCapability {
                        supported: rec
                            .get("capabilities")
                            .and_then(Value::as_array)
                            .is_some_and(|caps| {
                                caps.iter().any(|cap| cap == "msg_lifecycle_v1")
                                    && caps.iter().any(|cap| cap == CANCEL_QUEUED)
                            }),
                    });
                    self.settle.init();
                    let model = wire::str_field(rec, "model").map(String::from);
                    if model != self.init_model {
                        self.init_model = model;
                        fx.writes.extend(self.ask_context(None));
                    }
                }
                self.claude_turn_started(fx);
            }
        }
        if kind == Some("control_response") {
            return;
        }
        if self.turn.compact && !matches!(kind, Some("system" | "result")) {
            return;
        }
        if let Some(task) = wire::task_event(rec) {
            self.task(task, now, fx);
            return;
        }
        if matches!(
            kind,
            Some("stream_event" | "assistant" | "user" | "result" | "tool_progress")
        ) {
            self.retry_since = None;
        }
        match kind {
            Some("tool_progress") => {
                if let Some(progress) = wire::tool_progress(rec) {
                    self.tool_progress(progress, fx);
                }
            }
            Some("stream_event") => {
                if !subagent {
                    self.claude_turn_started(fx);
                }
                self.stream_event(rec, subagent, fx);
            }
            Some("assistant") => {
                if !subagent {
                    self.claude_turn_started(fx);
                    if let Some(model) = rec
                        .pointer("/message/model")
                        .and_then(Value::as_str)
                        .filter(|model| *model != wire::SYNTHETIC_MODEL)
                    {
                        self.response_model = Some(model.into());
                    }
                }
                self.assistant(rec, subagent, fx);
            }
            Some("user") => self.user(rec, subagent, now, fx),
            Some("result") if !subagent => self.result(rec, now, fx),
            Some("rate_limit_event") => self.refused = limits::refused(rec),
            Some("system") => {
                if let Some(retry) = wire::api_retry(rec) {
                    self.api_retrying(&retry, now, fx);
                    return;
                }
                if wire::subtype(rec) == Some("compact_boundary")
                    && !subagent
                    && self.settle.is_active()
                {
                    fx.writes.extend(self.ask_context(None));
                }
                if let Some((text, compaction)) = wire::status_text(rec) {
                    if compaction {
                        self.turn.compaction_confirmed = true;
                        self.wake(fx);
                        self.objectives_generation += 1;
                        let derived = self
                            .objectives
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .derive();
                        fx.signals.extend(derived);
                    }
                    self.turn_event(HarnessEvent::Status { text }, fx);
                }
            }
            Some("result" | "auth_status") => {}
            Some(other) => tracing::debug!(
                event = "harness.line_ignored",
                subsystem = "claude",
                kind = other,
            ),
            None => tracing::debug!(event = "harness.line_untyped", subsystem = "claude"),
        }
    }

    fn claude_turn_started(&mut self, fx: &mut Effects) {
        if !self.settle.claude_turn_started() {
            return;
        }
        self.turn.text.clear();
        self.turn.reasoning.clear();
        self.turn.message_open = false;
        self.turn_event(HarnessEvent::MessageCompleted, fx);
        self.turn_event(HarnessEvent::ReasoningCompleted, fx);
        for text in std::mem::take(&mut self.turn.task_notes) {
            self.turn_event(HarnessEvent::Status { text }, fx);
        }
        self.sync_background(fx);
    }

    fn withdraw(&mut self, id: &str, fx: &mut Effects) {
        if let Some(at) = self.approvals.iter().position(|known| known.id == id) {
            self.approvals.remove(at);
            self.turn_event(
                HarnessEvent::ApprovalResolved {
                    request_id: RequestId(id.into()),
                    decision: ApprovalDecision::Cancelled,
                },
                fx,
            );
        }
        if let Some(at) = self.questions.iter().position(|q| q.id == id) {
            self.questions.remove(at);
            let mut out = Vec::new();
            self.resolve_question(id, QuestionDecision::Cancelled, &mut out);
            self.extend_turn(out, fx);
        }
    }

    fn resolve_question(
        &mut self,
        id: &str,
        decision: QuestionDecision,
        out: &mut Vec<HarnessSignal>,
    ) {
        if self.shown.as_deref() == Some(id) {
            self.shown = None;
            out.push(event(HarnessEvent::QuestionResolved {
                request_id: RequestId(id.into()),
                decision,
            }));
        }
        self.show_next_question(out);
    }

    fn show_next_question(&mut self, out: &mut Vec<HarnessSignal>) {
        if self.muted || self.cancelled || self.shown.is_some() {
            return;
        }
        if let Some(next) = self.questions.first() {
            self.shown = Some(next.id.clone());
            out.push(event(next.asked.clone()));
        }
    }

    fn extend_turn(&self, signals: Vec<HarnessSignal>, fx: &mut Effects) {
        if self.settle.is_active() {
            fx.signals.extend(signals);
        }
    }
}

fn event(event: HarnessEvent) -> HarnessSignal {
    HarnessSignal::Event(event)
}

fn native_agent(task_id: &str, agent: &Agent, state: NativeExecutionState) -> HarnessSignal {
    HarnessSignal::NativeAgent(NativeAgentObservation {
        key: task_id.to_owned(),
        parent_key: agent.parent.clone(),
        call_id: agent.tool_use_id.clone(),
        name: Some(agent.description.clone()),
        agent_type: None,
        model: None,
        effort: agent.effort.clone(),
        profile: if agent.backgrounded {
            NativeControlProfile::StopOnly
        } else {
            NativeControlProfile::ReadOnly
        },
        execution: Some(NativeExecutionObservation {
            key: execution_key(task_id, agent),
            state,
        }),
        interactions: Vec::new(),
    })
}

fn execution_key(task_id: &str, agent: &Agent) -> String {
    agent
        .run_id
        .as_ref()
        .or(agent.tool_use_id.as_ref())
        .cloned()
        .unwrap_or_else(|| task_id.to_owned())
}

fn ended_state(status: &str) -> NativeExecutionState {
    match status {
        "completed" => NativeExecutionState::Settled,
        "killed" | "stopped" => NativeExecutionState::Stopped,
        _ => NativeExecutionState::Failed,
    }
}

fn agent_events(events: Vec<HarnessEvent>, fx: &mut Effects) {
    fx.signals.extend(events.into_iter().map(event));
}

fn skipped_question(input: &Value) -> Value {
    wire::permission_result(
        &PermissionDecision::Deny {
            message: Some(questions::SKIPPED_MESSAGE.into()),
        },
        input,
    )
}

fn spaced(kind: &str) -> String {
    let mut out = String::with_capacity(kind.len());
    for c in kind.chars() {
        if matches!(c, '_' | '-') {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn transcript_file(folder: Option<&Path>, id: &str) -> Option<PathBuf> {
    folder.map(|folder| folder.join(format!("{id}.jsonl")))
}

mod requests;

mod retry;

mod messages;

mod tasks;

#[cfg(test)]
mod tests;
