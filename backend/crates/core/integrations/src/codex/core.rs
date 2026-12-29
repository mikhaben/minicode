use minicode_harness::shared::background;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

mod direct;
#[path = "core_notification.rs"]
mod notification;

use super::approvals::{self, Decision, Kind};
use super::protocol::{self, Terminal, TerminalChange, TurnStatus, str_field};
use super::questions;
use super::subagents::{Child, MAX_PENDING_SUBAGENT, Subagents};
use minicode_harness::api::{
    GeneratedImage, HarnessError, HarnessEvent, HarnessSignal, NativeAgentObservation,
    NativeExecutionObservation, NativeInteractionObservation, QuestionDecision, ResumeRef,
    SavedImage, TurnConfig, TurnOutcome, UserQuestionReply,
};
use minicode_harness::shared::jsonrpc::RpcId;
use minicode_kernel::now_ms;
use minicode_protocol::sessions::{
    ApprovalDecision, NativeControlProfile, NativeInteractionKind, RequestId, RuntimeMode,
    UserQuestion, Wake, WakeReason,
};

const BACKGROUND_COMMAND: &str = "Background command";

const METHOD_NOT_FOUND: i64 = -32601;

pub(crate) const STOP_TIMEOUT: Duration = Duration::from_secs(10);

const ACTIVITY_REPORT_EVERY: Duration = Duration::from_secs(60);

const DELIVERY_UNCERTAIN: &str = "Codex Stop (delivery uncertain)";

const NO_NATIVE_COMPLETION: &str = "Codex Stop (no native completion)";

#[derive(Default)]
pub(crate) struct Effects {
    pub out: Vec<Out>,
    pub writes: Vec<Write>,
    pub interrupts: Vec<(String, String)>,
    pub root_interrupt: Option<(u64, String, String)>,
}

impl Effects {
    fn signal(&mut self, event: HarnessEvent) {
        self.out.push(Out::Signal(HarnessSignal::Event(event)));
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "almost every item is a signal; boxing it would allocate per signal to shrink the rare image"
)]
pub(crate) enum Out {
    Signal(HarnessSignal),
    Image(ImageJob),
}

pub(crate) enum Write {
    Respond(RpcId, Value),
    Error(RpcId, i64, String),
}

pub(crate) struct ImageJob {
    pub seq: u64,
    pub item_id: String,
    pub name: String,
    pub alt: Option<String>,
    pub data: String,
}

struct PendingApproval {
    request: RequestId,
    rpc: RpcId,
    thread: String,
    turn: Option<String>,
    kind: Kind,
    title: String,
    command: Option<String>,
    native: bool,
}

struct PendingQuestion {
    request: RequestId,
    rpc: RpcId,
    thread: String,
    turn: Option<String>,
    call_id: Option<String>,
    title: String,
    questions: Vec<UserQuestion>,
    blocking: bool,
    auto_resolve: Option<Duration>,
    shown: bool,
    deadline: Option<Instant>,
    native: bool,
}

struct Turn {
    seq: u64,
    compact: bool,
    runtime_mode: RuntimeMode,
    native: Option<String>,
    started: bool,
    cancelled: bool,
    interrupt_waits: bool,
    retrying: bool,
    usage_limited: bool,
    account_block: Option<minicode_protocol::accounts::UsageFailureReason>,
    reported_error: Option<String>,
    assistant: HashMap<String, String>,
    reasoning: HashMap<String, String>,
    images: HashSet<String>,
    calls: HashSet<String>,
    paths: HashMap<String, Vec<PathBuf>>,
    usage: protocol::TurnUsage,
    input_kept: bool,
    worked: bool,
}

impl Turn {
    fn note_refusal(
        &mut self,
        usage_limited: bool,
        account_block: Option<minicode_protocol::accounts::UsageFailureReason>,
    ) {
        self.usage_limited |= usage_limited;
        self.account_block = self.account_block.or(account_block);
    }

    fn note_progress(&mut self, method: &str, params: &Value) {
        let input =
            params.get("item").and_then(|item| str_field(item, "type")) == Some("userMessage");
        match method {
            "item/started" if input => {}
            "item/completed" if input => {
                self.worked |= self.input_kept;
                self.input_kept = true;
            }
            "turn/plan/updated" => self.worked = true,
            _ => self.worked |= method.starts_with("item/"),
        }
    }

    fn unanswered(&self) -> bool {
        self.input_kept && !self.worked && !self.compact
    }
}

struct Stopping {
    seq: u64,
    native: Option<String>,
    terminals: Vec<Terminal>,
    completed: bool,
    deadline: Option<Instant>,
    cleaned: bool,
}

#[derive(Clone, Copy)]
enum Role {
    Assistant,
    Reasoning,
}

pub(crate) struct Core {
    thread: String,
    pub(super) inputs: super::inputs::Inputs,
    bound: bool,
    cwd: PathBuf,
    text_run: bool,
    question_bound: Duration,
    turn: Option<Turn>,
    stopping: Option<Stopping>,
    pub(crate) failure: Option<HarnessError>,
    turn_seq: u64,
    pub(crate) exited: bool,
    approvals: Vec<PendingApproval>,
    questions: VecDeque<PendingQuestion>,
    outbox: Vec<HarnessSignal>,
    interrupted: HashSet<String>,
    stopped_children: HashMap<(String, String), u64>,
    finishing: Vec<u64>,
    rate_limits: HashMap<String, (Value, Value)>,
    thread_total: Option<f64>,
    subagents: Subagents,
    direct: HashMap<String, direct::Pending>,
    pub(super) instructions: Option<String>,
    instructions_compacted: bool,
    pub(crate) objectives: minicode_harness::shared::objectives::Objectives,
    terminals: Vec<(u64, Terminal)>,
    background: (Vec<String>, usize),
    reported_execution: Vec<String>,
    execution_reported: bool,
    activity_reported: Option<Instant>,
    pub(crate) suppress_wake: bool,
    runtime_mode: RuntimeMode,
    known_turns: HashSet<String>,
    native_sent: HashMap<String, NativeAgentObservation>,
}

impl Core {
    pub(crate) fn enqueue(&mut self, signal: HarnessSignal) {
        self.outbox.push(signal);
    }
    pub(crate) fn new(cwd: PathBuf, text_run: bool, question_bound: Duration) -> Self {
        Self {
            thread: String::new(),
            inputs: Default::default(),
            bound: false,
            cwd,
            text_run,
            question_bound,
            turn: None,
            stopping: None,
            failure: None,
            turn_seq: 0,
            exited: false,
            approvals: Vec::new(),
            questions: VecDeque::new(),
            outbox: Vec::new(),
            interrupted: HashSet::new(),
            stopped_children: HashMap::new(),
            finishing: Vec::new(),
            rate_limits: HashMap::new(),
            thread_total: None,
            subagents: Subagents::default(),
            direct: HashMap::new(),
            instructions: None,
            instructions_compacted: false,
            objectives: Default::default(),
            terminals: Vec::new(),
            background: (Vec::new(), 0),
            reported_execution: Vec::new(),
            execution_reported: false,
            activity_reported: None,
            suppress_wake: false,
            runtime_mode: RuntimeMode::Supervised,
            known_turns: HashSet::new(),
            native_sent: HashMap::new(),
        }
    }

    pub(crate) fn thread(&self) -> &str {
        &self.thread
    }

    pub(crate) fn bind(
        &mut self,
        thread: String,
        model: Option<String>,
        transcript: Option<PathBuf>,
        notice: Option<String>,
    ) {
        let mut first = vec![HarnessSignal::Bound {
            resume: ResumeRef(thread.clone()),
            model,
            transcript,
        }];
        first.extend(notice.map(|message| {
            HarnessSignal::Event(HarnessEvent::Error {
                message,
                continues: true,
                auth_required: false,
                unavailable: None,
            })
        }));
        first.append(&mut self.outbox);
        self.outbox = first;
        self.thread = thread;
        self.bound = true;
    }

    pub(crate) fn take_outbox(&mut self) -> Vec<HarnessSignal> {
        if !self.bound {
            return Vec::new();
        }
        std::mem::take(&mut self.outbox)
    }

    fn post(&mut self, event: HarnessEvent) {
        self.outbox.push(HarnessSignal::Event(event));
    }

    fn session_event(&mut self, event: HarnessEvent, fx: &mut Effects) {
        if self.bound {
            fx.signal(event);
        } else {
            self.post(event);
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.turn.is_some()
    }

    pub(crate) fn idle_compaction_ready(&self) -> bool {
        self.bound
            && !self.exited
            && !self.busy()
            && self.failure.is_none()
            && self.stopping.is_none()
            && self.approvals.is_empty()
            && self.questions.is_empty()
            && self.finishing.is_empty()
            && self.subagents.running_ids().is_empty()
            && self.terminals.is_empty()
    }

    pub(crate) fn begin_turn(&mut self, compact: bool, config: &TurnConfig) -> u64 {
        let seq = self.open_turn(compact, config.runtime_mode);
        if let Some(event) = self.background_change() {
            self.post(event);
        }
        seq
    }

    fn open_turn(&mut self, compact: bool, runtime_mode: RuntimeMode) -> u64 {
        self.turn_seq += 1;
        self.runtime_mode = runtime_mode;
        self.turn = Some(Turn {
            seq: self.turn_seq,
            compact,
            runtime_mode,
            native: None,
            started: false,
            cancelled: false,
            interrupt_waits: false,
            retrying: false,
            usage_limited: false,
            account_block: None,
            reported_error: None,
            assistant: HashMap::new(),
            reasoning: HashMap::new(),
            images: HashSet::new(),
            calls: HashSet::new(),
            paths: HashMap::new(),
            usage: protocol::TurnUsage::default(),
            input_kept: false,
            worked: false,
        });
        self.turn_seq
    }

    fn background_change(&mut self) -> Option<HarnessEvent> {
        let agents = self.subagents.running_titles().into_iter();
        let commands = self.terminals.iter().map(|(_, terminal)| {
            let command = terminal.command.as_deref().unwrap_or(BACKGROUND_COMMAND);
            (command.to_owned(), false)
        });
        let now = background::titles(
            self.turn.is_some(),
            agents.map(|title| (title, true)).chain(commands),
        );
        let (tasks, agents) = background::changed(&mut self.background, now)?;
        Some(HarnessEvent::BackgroundUpdated { tasks, agents })
    }

    fn sync_background(&mut self, fx: &mut Effects) {
        self.execution_state(fx, false);
        if let Some(event) = self.background_change() {
            self.session_event(event, fx);
        }
    }

    fn execution_state(&mut self, fx: &mut Effects, activity: bool) {
        let agents = self.subagents.running_ids();
        let mut running = agents.clone();
        running.extend(
            self.terminals
                .iter()
                .map(|(_, terminal)| format!("terminal:{}:{}", terminal.thread, terminal.process)),
        );
        running.sort();
        if activity
            || running != self.reported_execution
            || self.failure.is_some()
            || (!self.execution_reported && !self.busy())
        {
            self.execution_reported = true;
            self.reported_execution.clone_from(&running);
            fx.out.push(Out::Signal(HarnessSignal::ExecutionState {
                running,
                agents,
                known: self.failure.is_none(),
            }));
        }
    }

    fn activity(&mut self, fx: &mut Effects) {
        let now = Instant::now();
        if self
            .activity_reported
            .is_some_and(|at| now < at + ACTIVITY_REPORT_EVERY)
        {
            return;
        }
        self.activity_reported = Some(now);
        self.execution_state(fx, true);
    }

    fn live_terminal(&self, params: &Value) -> bool {
        let thread = str_field(params, "threadId").unwrap_or(&self.thread);
        str_field(params, "itemId").is_some_and(|item| {
            self.terminals
                .iter()
                .any(|(_, terminal)| terminal.thread == thread && terminal.item == item)
        })
    }

    pub(crate) fn instructions_to_restore(&mut self, next: Option<&str>) -> Option<String> {
        let compacted = std::mem::take(&mut self.instructions_compacted);
        let next = next.filter(|text| !text.is_empty())?;
        (compacted && self.instructions.as_deref() == Some(next)).then(|| next.to_owned())
    }

    pub(crate) fn instructions_sent(&mut self, instructions: Option<String>) {
        self.instructions = instructions;
    }

    pub(crate) fn accepted(
        &mut self,
        seq: u64,
        native: Option<&str>,
    ) -> Option<(u64, String, String)> {
        let mut fx = Effects::default();
        if let Some(native) = native {
            self.name_turn(seq, native, &mut fx);
        }
        self.keep(fx.out);
        fx.root_interrupt
    }

    pub(crate) fn abort_turn(&mut self, seq: u64) {
        if self.turn.as_ref().is_some_and(|t| t.seq == seq) {
            self.turn = None;
        }
    }

    fn keep(&mut self, out: Vec<Out>) {
        for item in out {
            if let Out::Signal(signal) = item {
                self.outbox.push(signal);
            }
        }
    }

    fn name_turn(&mut self, seq: u64, native: &str, fx: &mut Effects) {
        let thread = self.thread.clone();
        let Some(turn) = self.turn.as_mut().filter(|t| t.seq == seq) else {
            return;
        };
        if turn.native.is_some() {
            return;
        }
        turn.native = Some(native.to_owned());
        self.known_turns.insert(native.to_owned());
        if turn.interrupt_waits {
            turn.interrupt_waits = false;
            if let Some(stopping) = self.stopping.as_mut() {
                stopping.native = Some(native.to_owned());
            }
            self.interrupted.insert(native.to_owned());
            fx.root_interrupt = Some((seq, thread, native.to_owned()));
            return;
        }
        if !turn.compact && !turn.cancelled && !turn.started {
            turn.started = true;
            fx.signal(HarnessEvent::TurnStarted {
                provider_turn_id: native.to_owned(),
            });
        }
    }

    pub(crate) fn steerable(&self) -> Result<(String, String), String> {
        let Some(turn) = self.turn.as_ref().filter(|t| !t.cancelled) else {
            return Err("no running turn to steer".into());
        };
        if turn.compact {
            return Err("a compaction can't be steered".into());
        }
        match &turn.native {
            Some(native) => Ok((self.thread.clone(), native.clone())),
            None => Err("Codex hasn't named the running turn yet".into()),
        }
    }

    pub(crate) fn cancel(&mut self, now: Instant) -> Option<Interrupt> {
        let thread = self.thread.clone();
        let turn = self.turn.as_mut().filter(|t| !t.cancelled)?;
        turn.cancelled = true;
        self.suppress_wake = true;
        self.subagents.suppress_all();
        self.stopping = Some(Stopping {
            seq: turn.seq,
            native: turn.native.clone(),
            terminals: std::mem::take(&mut self.terminals)
                .into_iter()
                .map(|(_, terminal)| terminal)
                .collect(),
            completed: false,
            deadline: Some(now + STOP_TIMEOUT),
            cleaned: false,
        });
        let root = match &turn.native {
            Some(native) => {
                self.interrupted.insert(native.clone());
                Some((turn.seq, thread, native.clone()))
            }
            None => {
                turn.interrupt_waits = true;
                None
            }
        };
        let children = self.interrupt_children();
        for signal in self.withdraw_requests() {
            self.outbox.push(signal);
        }
        Some(Interrupt { root, children })
    }

    fn interrupt_children(&mut self) -> Vec<(String, String)> {
        let children = self.subagents.interrupts();
        let seq = self
            .stopping
            .as_ref()
            .map_or(self.turn_seq, |stop| stop.seq);
        for child in &children {
            self.stopped_children.insert(child.clone(), seq);
        }
        children
    }

    fn withdraw_requests(&mut self) -> Vec<HarnessSignal> {
        let mut out = Vec::new();
        for mut approval in std::mem::take(&mut self.approvals) {
            let moves =
                !approval.native && self.live_child(&approval.thread, approval.turn.as_deref());
            if !approval.native {
                out.push(HarnessSignal::Event(HarnessEvent::ApprovalResolved {
                    request_id: approval.request.clone(),
                    decision: ApprovalDecision::Cancelled,
                }));
            }
            if approval.native || moves {
                approval.native = true;
                self.approvals.push(approval);
            }
        }
        for mut question in std::mem::take(&mut self.questions) {
            let moves =
                !question.native && self.live_child(&question.thread, question.turn.as_deref());
            if !question.native && question.shown {
                out.push(HarnessSignal::Event(HarnessEvent::QuestionResolved {
                    request_id: question.request.clone(),
                    decision: QuestionDecision::Cancelled,
                }));
            }
            if question.native || moves {
                question.native = true;
                question.shown = true;
                question.deadline = None;
                self.questions.push_back(question);
            }
        }
        let mut fx = Effects::default();
        self.emit_native(&mut fx);
        out.extend(signals(fx));
        out
    }

    fn live_child(&self, thread: &str, turn: Option<&str>) -> bool {
        !self.exited && thread != self.thread && self.owns(thread, turn)
    }

    pub(crate) fn stop_background(&mut self) -> (Interrupt, Vec<Terminal>) {
        self.suppress_wake = true;
        self.subagents.suppress_all();
        let interrupt = Interrupt {
            root: None,
            children: self.interrupt_children(),
        };
        let terminals = self
            .terminals
            .iter()
            .map(|(_, terminal)| terminal.clone())
            .collect();
        (interrupt, terminals)
    }

    pub(crate) fn terminal_stopped(&mut self, terminal: &Terminal) {
        let before = self.terminals.len();
        self.terminals.retain(|(_, known)| {
            known.thread != terminal.thread
                || known.item != terminal.item
                || known.process != terminal.process
        });
        if before != self.terminals.len() && terminal.thread == self.thread && self.suppress_wake {
            tracing::info!(event = "harness.wake_suppressed", subsystem = "codex");
        }
        let mut fx = Effects::default();
        self.sync_background(&mut fx);
        self.outbox.extend(signals(fx));
    }

    pub(crate) fn take_terminals(&mut self, seq: u64) -> Vec<Terminal> {
        self.stopping
            .as_mut()
            .filter(|turn| turn.seq == seq)
            .map(|turn| std::mem::take(&mut turn.terminals))
            .unwrap_or_default()
    }

    pub(crate) fn stop_phase(&mut self, seq: u64, now: Instant) {
        if let Some(stopping) = self.stopping.as_mut().filter(|stop| stop.seq == seq) {
            stopping.deadline = Some(now + STOP_TIMEOUT);
        }
    }

    pub(crate) fn stop_acknowledged(&mut self, seq: u64) {
        if let Some(stopping) = self.stopping.as_mut().filter(|stop| stop.seq == seq) {
            stopping.deadline = None;
        }
    }

    pub(crate) fn stop_cleaned(&mut self, seq: u64, now: Instant) -> bool {
        let Some(stopping) = self
            .stopping
            .as_mut()
            .filter(|stop| stop.seq == seq && stop.terminals.is_empty() && stop.deadline.is_none())
        else {
            return false;
        };
        stopping.deadline = Some(now + STOP_TIMEOUT);
        stopping.cleaned = true;
        true
    }

    pub(crate) fn stop_completed(&self, seq: u64) -> Option<bool> {
        self.stopping
            .as_ref()
            .filter(|stop| stop.seq == seq)
            .map(|stop| stop.completed)
    }

    pub(crate) fn stop_failed(&mut self, seq: u64, message: String) {
        if self.stopping.as_ref().is_some_and(|stop| stop.seq == seq) {
            self.failure = Some(HarnessError::Protocol { message });
        }
    }

    pub(crate) fn stopped(&mut self, seq: u64, notices: Vec<String>) -> bool {
        let Some(stopping) = self.stopping.as_mut().filter(|stop| stop.seq == seq) else {
            return true;
        };
        if !stopping.completed || !stopping.terminals.is_empty() {
            return false;
        }
        stopping.deadline = None;
        if self.turn.as_ref().is_some_and(|turn| turn.seq == seq) {
            for message in notices {
                self.post(HarnessEvent::Error {
                    message,
                    continues: true,
                    auth_required: false,
                    unavailable: None,
                });
            }
        }
        self.finishing.push(seq);
        true
    }

    pub(crate) fn wake(&mut self, fx: &mut Effects) {
        for seq in std::mem::take(&mut self.finishing) {
            if self.turn.as_ref().is_some_and(|t| t.seq == seq) {
                self.stopping = None;
                self.close_turn(TurnOutcome::Cancelled, fx);
            }
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.questions
            .iter()
            .find(|q| !q.native)
            .filter(|q| q.shown)
            .and_then(|q| q.deadline)
            .into_iter()
            .chain(self.stopping.as_ref().and_then(|stop| stop.deadline))
            .min()
    }

    pub(crate) fn tick(&mut self, now: Instant, fx: &mut Effects) {
        if let Some(stop) = self.stopping.as_mut()
            && stop.deadline.is_some_and(|at| at <= now)
        {
            stop.deadline = None;
            let cleaned = stop.cleaned;
            let error = HarnessError::TimedOut {
                what: if cleaned {
                    NO_NATIVE_COMPLETION
                } else {
                    DELIVERY_UNCERTAIN
                },
                after: STOP_TIMEOUT,
            };
            if cleaned {
                self.post(HarnessEvent::Error {
                    message: error.to_string(),
                    continues: true,
                    auth_required: false,
                    unavailable: None,
                });
            }
            self.failure = Some(error);
        }
        let due = self.questions.iter().position(|q| !q.native).filter(|at| {
            let q = &self.questions[*at];
            q.shown && q.deadline.is_some_and(|at| at <= now)
        });
        let Some(question) = due.and_then(|at| self.questions.remove(at)) else {
            return;
        };
        fx.writes
            .push(Write::Respond(question.rpc, questions::skipped()));
        self.turn_event(
            HarnessEvent::QuestionResolved {
                request_id: question.request,
                decision: QuestionDecision::Skipped,
            },
            fx,
        );
        self.show_question(fx);
    }

    pub(crate) fn exited(&mut self, outcome: TurnOutcome, fx: &mut Effects) {
        self.exited = true;
        self.direct.clear();
        if let Some(turn) = &self.turn {
            let outcome = if turn.cancelled && !matches!(outcome, TurnOutcome::FailedBy { .. }) {
                TurnOutcome::Cancelled
            } else {
                outcome
            };
            self.close_turn(outcome, fx);
        }
        self.approvals.clear();
        self.questions.clear();
        self.stopping = None;
    }

    fn native_observations(&self) -> Vec<NativeAgentObservation> {
        self.subagents
            .native()
            .into_iter()
            .map(|(thread, child)| {
                let approvals = self
                    .approvals
                    .iter()
                    .filter(|approval| approval.native && approval.thread == thread)
                    .map(|approval| NativeInteractionObservation {
                        request_id: approval.request.clone(),
                        kind: NativeInteractionKind::Approval,
                        title: approval.title.clone(),
                        command: approval.command.clone(),
                        questions: Vec::new(),
                    });
                let questions = self
                    .questions
                    .iter()
                    .filter(|question| question.native && question.thread == thread)
                    .map(|question| NativeInteractionObservation {
                        request_id: question.request.clone(),
                        kind: NativeInteractionKind::Question,
                        title: question.title.clone(),
                        command: None,
                        questions: question.questions.clone(),
                    });
                let interactions = approvals.chain(questions).collect();
                NativeAgentObservation {
                    name: child
                        .call
                        .as_deref()
                        .and_then(|call| self.subagents.row_title(call))
                        .map(str::to_owned),
                    key: thread,
                    parent_key: child.parent,
                    call_id: child.call,
                    agent_type: None,
                    model: None,
                    effort: None,
                    profile: if child.direct {
                        NativeControlProfile::DirectConversation
                    } else {
                        NativeControlProfile::StopOnly
                    },
                    execution: child
                        .turn
                        .map(|(key, state)| NativeExecutionObservation { key, state }),
                    interactions,
                }
            })
            .collect()
    }

    fn emit_native(&mut self, fx: &mut Effects) {
        for observation in self.native_observations() {
            if self.native_sent.get(&observation.key) == Some(&observation) {
                continue;
            }
            self.native_sent
                .insert(observation.key.clone(), observation.clone());
            fx.out
                .push(Out::Signal(HarnessSignal::NativeAgent(observation)));
        }
    }

    pub(crate) fn stop_child(&mut self, thread: &str, turn: &str) -> bool {
        if self.exited || self.subagents.running_turn(thread) != Some(turn) {
            return false;
        }
        self.subagents.mark_interrupted(thread, turn);
        true
    }

    fn running(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| !t.cancelled)
    }

    fn turn_event(&mut self, event: HarnessEvent, fx: &mut Effects) {
        let Some(turn) = self.turn.as_mut().filter(|t| !t.cancelled) else {
            return;
        };
        if let HarnessEvent::ToolStarted { call_id, .. }
        | HarnessEvent::ToolUpdated { call_id, .. } = &event
        {
            turn.calls.insert(call_id.clone());
        }
        fx.signal(event);
    }

    fn close_turn(&mut self, outcome: TurnOutcome, fx: &mut Effects) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let event = |fx: &mut Effects, event| fx.signal(event);
        if let Some(reason) = turn.account_block.filter(|_| !turn.cancelled) {
            event(fx, HarnessEvent::AccountBlocked { reason });
        } else if turn.usage_limited && !turn.cancelled {
            let windows = self.rate_limits.values().flat_map(|(p, s)| [p, s]);
            let (resets_at, window) = protocol::exhausted_window(windows);
            event(fx, HarnessEvent::UsageLimited { resets_at, window });
        }
        if turn.retrying {
            event(fx, HarnessEvent::RetryUpdated { text: None });
        }
        for signal in self.withdraw_requests() {
            fx.out.push(Out::Signal(signal));
        }
        for row in self.subagents.end_turn() {
            event(fx, row);
        }
        if outcome == TurnOutcome::Cancelled {
            event(fx, HarnessEvent::MessageCompleted);
            event(fx, HarnessEvent::ReasoningCompleted);
        }
        self.inputs.settle(fx);
        self.sync_background(fx);
        fx.out
            .push(Out::Signal(HarnessSignal::TurnSettled { outcome }));
    }
}

fn turn_scoped(method: &str) -> bool {
    method.starts_with("item/")
        || method.starts_with("turn/")
        || matches!(
            method,
            "error" | "thread/tokenUsage/updated" | "serverRequest/resolved"
        )
}

fn update_terminals(terminals: &mut Vec<Terminal>, change: TerminalChange) {
    match change {
        TerminalChange::Started(terminal) => {
            if !terminals
                .iter()
                .any(|t| t.thread == terminal.thread && t.item == terminal.item)
            {
                terminals.push(terminal);
            }
        }
        TerminalChange::Ended { thread, item } => {
            terminals.retain(|t| !(t.thread == thread && t.item == item));
        }
    }
}

pub(crate) struct Interrupt {
    pub root: Option<(u64, String, String)>,
    pub children: Vec<(String, String)>,
}

fn duplicate_agent_row(event: &HarnessEvent) -> bool {
    match event {
        HarnessEvent::ToolStarted { kind, status, .. }
        | HarnessEvent::ToolUpdated { kind, status, .. } => {
            kind.as_deref() == Some("agent") && status.as_deref() != Some("failed")
        }
        _ => false,
    }
}

fn signals(fx: Effects) -> Vec<HarnessSignal> {
    fx.out
        .into_iter()
        .filter_map(|out| match out {
            Out::Signal(signal) => Some(signal),
            Out::Image(_) => None,
        })
        .collect()
}

fn request_key(id: &RpcId) -> RequestId {
    RequestId(match id {
        RpcId::Num(n) => n.to_string(),
        RpcId::Str(s) => s.clone(),
    })
}

fn rpc_id(value: &Value) -> Option<RpcId> {
    match value {
        Value::Number(n) => n.as_i64().map(RpcId::Num),
        Value::String(s) => Some(RpcId::Str(s.clone())),
        _ => None,
    }
}

mod notifications;

mod requests;

#[cfg(test)]
mod tests;
