use minicode_harness::shared::background;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::api::SUMMARIZE_TIMEOUT;
use super::catalog::Windows;
use super::permissions;
use super::protocol::{
    HIDDEN_AGENTS, ModelSlug, Part, aggregate_metrics, child_session, context_used, event_session,
    merge_text, permission_title, session_error, string, strings, todo_items, tool_detail,
    tool_kind, tool_preview, tool_title, turn_metrics,
};
use super::questions;
use minicode_display::tool_title::{ToolTitle, compose_tool_title};
use minicode_harness::api::tool_preview::{extract_shell_command, extract_skill_name};
use minicode_harness::api::{
    HarnessEvent, HarnessSignal, NativeAgentObservation, NativeExecutionObservation,
    NativeInteractionObservation, NativeRefusal, QuestionDecision, TurnOutcome, UserQuestionReply,
};
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, FallbackReason, NativeControlProfile, NativeExecutionState,
    NativeInteractionKind, RequestId, RuntimeMode, ToolPreview, TurnMetrics, UserQuestion, Wake,
    WakeReason,
};

const SUBAGENT_BACKLOG_PARTS: usize = 64;
const SUBAGENT_BACKLOG_SESSIONS: usize = 32;

pub(crate) const STALL: Duration = Duration::from_secs(60);

const LOST_BACKGROUND: &str =
    "Minicode lost its connection to OpenCode while this subagent ran, so its result is not shown.";

const STALL_HINT: &str = "The model provider is likely unreachable or rejecting requests.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnKind {
    Prompt,
    Compact,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub model: ModelSlug,
    pub agent: String,
    pub variant: Option<String>,
    pub mode: RuntimeMode,
}

#[derive(Debug, Clone)]
pub(crate) enum Pending {
    Approval,
    Question(Vec<UserQuestion>, Option<String>),
}

#[derive(Default)]
pub(crate) struct Out {
    pub signals: Vec<HarnessSignal>,
    pub replies: Vec<(String, &'static str)>,
    pub lookups: Vec<(String, Value)>,
    pub declined: Vec<String>,
    pub abort: bool,
    pub withdrawn: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    Idle,
    Done,
    Cancelled,
    Failed(String),
    Unauthorized(String),
    QuotaExceeded(String, Option<i64>),
    AccountBlocked(String, minicode_protocol::accounts::UsageFailureReason),
    Unavailable(String, FallbackReason),
}

fn unavailable(kind: &str) -> Option<FallbackReason> {
    match kind {
        "provider.internal" => Some(FallbackReason::Overloaded),
        "provider.transport" | "provider.timeout" => Some(FallbackReason::Unreachable),
        "provider.rate-limit" => Some(FallbackReason::RateLimited),
        "provider.no-route" => Some(FallbackReason::ModelUnavailable),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Assistant,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deadline {
    Stall,
    Compaction,
}

struct Turn {
    seq: u64,
    kind: TurnKind,
    settings: Settings,
    accepted: bool,
    held: Vec<HarnessSignal>,
    ended: Option<Ending>,
    tools: HashSet<String>,
    metrics: BTreeMap<String, TurnMetrics>,
    deadline: Option<(Instant, Deadline)>,
    heard: bool,
    steers: HashSet<String>,
    steer_requests: HashSet<String>,
    retrying: bool,
    prompt: Option<String>,
}

impl Turn {
    fn new(seq: u64, kind: TurnKind, settings: Settings, accepted: bool) -> Turn {
        Turn {
            seq,
            kind,
            settings,
            accepted,
            held: Vec::new(),
            ended: None,
            tools: HashSet::new(),
            metrics: BTreeMap::new(),
            deadline: None,
            heard: accepted,
            steers: HashSet::new(),
            steer_requests: HashSet::new(),
            retrying: false,
            prompt: None,
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct BackgroundAgent {
    call: String,
    child: Option<String>,
    execution: Option<String>,
}

#[derive(Debug, Clone)]
struct NativeChild {
    call: String,
    key: String,
    started: Option<u64>,
    continuous: bool,
    name: Option<String>,
    agent_type: Option<String>,
    state: NativeExecutionState,
}

#[derive(Debug, Clone)]
struct NativeRequest {
    child: String,
    pending: Pending,
    title: String,
    command: Option<String>,
}

enum Ancestry {
    Descendant,
    Unrelated,
    Unknown(String),
}

pub(crate) struct Stream {
    root: String,
    parents: HashMap<String, Option<String>>,
    roles: HashMap<String, Role>,
    parts: HashMap<String, Part>,
    emitted: HashMap<String, String>,
    pub(super) subagents: HashMap<String, String>,
    subagent_models: HashMap<String, String>,
    backlog: HashMap<String, VecDeque<Part>>,
    backlog_order: VecDeque<String>,
    requests: HashSet<String>,
    pending: HashMap<String, Pending>,
    questions: VecDeque<String>,
    shown: Option<String>,
    turn: Option<Turn>,
    inputs: HashMap<String, String>,
    next_seq: u64,
    last_settings: Option<Settings>,
    windows: Windows,
    pub(super) background: BTreeMap<String, (String, bool)>,
    reported_background: (Vec<String>, usize),
    reported_execution: Vec<String>,
    execution_reported: bool,
    execution_known: bool,
    gap: u64,
    natives: BTreeMap<String, NativeChild>,
    native_requests: BTreeMap<String, NativeRequest>,
    native_sent: HashMap<String, NativeAgentObservation>,
    stopping: HashSet<String>,
    native_profile: NativeControlProfile,
    direct_inputs: HashMap<String, direct::Input>,
}

impl Stream {
    pub(crate) fn new(root: &str) -> Stream {
        Stream {
            root: root.to_owned(),
            parents: HashMap::new(),
            roles: HashMap::new(),
            parts: HashMap::new(),
            emitted: HashMap::new(),
            subagents: HashMap::new(),
            subagent_models: HashMap::new(),
            backlog: HashMap::new(),
            backlog_order: VecDeque::new(),
            requests: HashSet::new(),
            pending: HashMap::new(),
            questions: VecDeque::new(),
            shown: None,
            turn: None,
            inputs: HashMap::new(),
            next_seq: 0,
            last_settings: None,
            windows: Windows::default(),
            background: BTreeMap::new(),
            reported_background: (Vec::new(), 0),
            reported_execution: Vec::new(),
            execution_reported: false,
            execution_known: true,
            gap: 0,
            natives: BTreeMap::new(),
            native_requests: BTreeMap::new(),
            native_sent: HashMap::new(),
            stopping: HashSet::new(),
            native_profile: NativeControlProfile::ReadOnly,
            direct_inputs: HashMap::new(),
        }
    }

    pub(crate) fn with_native_stop(mut self, supported: bool) -> Stream {
        if supported {
            self.native_profile = NativeControlProfile::StopOnly;
        }
        self
    }

    pub(crate) fn with_windows(mut self, windows: Windows) -> Stream {
        self.windows = windows;
        self
    }

    pub(crate) fn busy(&self) -> bool {
        self.turn.is_some()
    }

    pub(crate) fn idle_compaction_ready(&self) -> bool {
        !self.busy()
            && self.inputs.is_empty()
            && self.execution_known
            && self.background.is_empty()
            && self.pending.is_empty()
            && self.questions.is_empty()
            && self.backlog.is_empty()
    }

    pub(crate) fn execution_snapshot(&self, known: bool) -> HarnessSignal {
        HarnessSignal::ExecutionState {
            running: self.reported_execution.clone(),
            agents: self.background_agents(),
            known: known && self.execution_known,
        }
    }

    pub(crate) fn background_agents(&self) -> Vec<String> {
        self.background
            .iter()
            .filter(|(_, (_, agent))| *agent)
            .map(|(call, _)| call.clone())
            .collect()
    }

    pub(crate) fn running(&self) -> Option<&Settings> {
        self.turn
            .as_ref()
            .filter(|turn| turn.accepted && turn.kind == TurnKind::Prompt)
            .map(|turn| &turn.settings)
    }

    pub(crate) fn accepted(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| turn.accepted)
    }

    pub(crate) fn current(&self) -> Option<u64> {
        self.turn.as_ref().map(|turn| turn.seq)
    }

    pub(crate) fn knows(&self, session: &str) -> bool {
        session == self.root || self.parents.contains_key(session)
    }

    pub(crate) fn record_parents(&mut self, parents: Vec<(String, Option<String>)>) {
        self.parents.extend(parents);
    }

    pub(crate) fn begin(&mut self, kind: TurnKind, settings: Settings) -> u64 {
        self.next_seq += 1;
        self.last_settings = Some(settings.clone());
        self.turn = Some(Turn::new(self.next_seq, kind, settings, false));
        self.next_seq
    }

    pub(crate) fn accept(&mut self, seq: u64, now: Instant, out: &mut Out) -> bool {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) else {
            return false;
        };
        turn.accepted = true;
        turn.deadline = match turn.kind {
            TurnKind::Prompt if turn.heard => None,
            TurnKind::Prompt => Some((now + STALL, Deadline::Stall)),
            TurnKind::Compact => Some((now + SUMMARIZE_TIMEOUT, Deadline::Compaction)),
        };
        out.signals.append(&mut turn.held);
        let ended = turn.ended.take();
        self.sync_background(out);
        if let Some(ending) = ended {
            self.end_turn(ending, out);
        }
        true
    }

    pub(crate) fn prompt_named(&mut self, seq: u64, prompt: Option<String>) {
        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) {
            turn.prompt = prompt;
        }
    }

    pub(crate) fn prompt(&self) -> Option<String> {
        self.turn.as_ref().and_then(|turn| turn.prompt.clone())
    }

    pub(crate) fn maybe_descendant(&self, session: &str) -> bool {
        !matches!(self.ancestry(session), Ancestry::Unrelated)
    }

    pub(crate) fn waiting_requests(&self) -> Vec<String> {
        self.pending
            .keys()
            .chain(self.native_requests.keys())
            .cloned()
            .collect()
    }

    pub(crate) fn withdraw_unlisted(
        &mut self,
        known: &[String],
        listed: &HashSet<String>,
        out: &mut Out,
    ) {
        for id in known.iter().filter(|id| !listed.contains(*id)) {
            let request_id = RequestId(id.clone());
            match self.pending.remove(id) {
                Some(Pending::Approval) => self.emit(
                    HarnessEvent::ApprovalResolved {
                        request_id,
                        decision: ApprovalDecision::Cancelled,
                    },
                    out,
                ),
                Some(Pending::Question(..)) => self.emit(
                    HarnessEvent::QuestionResolved {
                        request_id,
                        decision: QuestionDecision::Cancelled,
                    },
                    out,
                ),
                None => {
                    self.native_requests.remove(id);
                }
            }
        }
        self.show_next(out);
        self.sync_native(out);
    }

    pub(crate) fn observed_agents(&self) -> Vec<BackgroundAgent> {
        self.background_agents()
            .into_iter()
            .map(|call| {
                let child = self
                    .subagents
                    .iter()
                    .find(|(_, owner)| **owner == call)
                    .map(|(id, _)| id.clone());
                let execution = child.as_deref().and_then(|id| self.child_execution(id));
                BackgroundAgent {
                    call,
                    child,
                    execution,
                }
            })
            .collect()
    }

    pub(crate) fn reconcile_agents(
        &mut self,
        known: &[BackgroundAgent],
        descendants: &[String],
        complete: bool,
        out: &mut Out,
    ) -> bool {
        let mut lost = false;
        let mut fresh = true;
        for agent in self.observed_agents() {
            if agent
                .child
                .as_ref()
                .is_some_and(|child| descendants.contains(child))
            {
                continue;
            }
            if !known.contains(&agent) {
                fresh = false;
                continue;
            }
            if !complete {
                continue;
            }
            let call = &agent.call;
            let Some((title, _)) = self.background.get(call).cloned() else {
                continue;
            };
            self.emit_row(
                call,
                HarnessEvent::ToolUpdated {
                    call_id: call.clone(),
                    title: Some(title),
                    kind: Some("agent".into()),
                    status: Some("failed".into()),
                    detail: Some(LOST_BACKGROUND.into()),
                    preview: None,
                    paths: Vec::new(),
                    agent_model: None,
                },
                out,
            );
            self.background.remove(call);
            lost = true;
            if let Some(native) = agent.child.and_then(|child| self.natives.get_mut(&child)) {
                native.state = if self.stopping.contains(&native.key) {
                    NativeExecutionState::Stopped
                } else {
                    NativeExecutionState::Interrupted
                };
            }
        }
        if lost {
            self.sync_native(out);
            self.sync_background(out);
            if self.turn.is_none() {
                self.forget_parts();
            }
        }
        fresh
    }

    pub(crate) fn execution_recovered(&mut self, descendants: &[String], out: &mut Out) {
        for (child, native) in &mut self.natives {
            if !native.state.live() && !descendants.contains(child) {
                native.continuous = true;
            }
        }
        self.sync_native(out);
        let untracked = descendants.iter().any(|session| {
            !self.subagents.contains_key(session) && self.native_owner(session).is_none()
        });
        if untracked {
            return;
        }
        self.execution_known = true;
        out.signals.push(self.execution_snapshot(true));
    }

    pub(crate) fn refuse(&mut self, seq: u64) {
        if self.current() == Some(seq) {
            self.turn = None;
        }
    }

    pub(crate) fn begin_steer(&mut self, id: String) -> Option<(u64, Settings)> {
        let settings = self.running()?.clone();
        let turn = self.turn.as_mut()?;
        turn.steer_requests.insert(id.clone());
        turn.steers.insert(id);
        Some((turn.seq, settings))
    }

    pub(crate) fn begin_input(
        &mut self,
        native_id: String,
        host_id: String,
    ) -> Option<(u64, Settings)> {
        let running = self.begin_steer(native_id.clone())?;
        self.inputs.insert(native_id, host_id);
        Some(running)
    }

    pub(crate) fn input_admitted(&self, native_id: &str, out: &mut Out) {
        if let Some(id) = self.inputs.get(native_id) {
            out.signals.push(HarnessSignal::InputLifecycle {
                id: id.clone(),
                state: "queued".into(),
            });
        }
    }

    fn resolve_input(&mut self, native_id: &str, state: &str, out: &mut Out) {
        if let Some(id) = self.inputs.remove(native_id) {
            out.signals.push(HarnessSignal::InputLifecycle {
                id,
                state: state.into(),
            });
        }
    }

    pub(crate) fn steer_answered(&mut self, seq: u64, id: &str) {
        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) {
            turn.steer_requests.remove(id);
        }
    }

    pub(crate) fn resync_ready(&self) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.accepted && turn.steer_requests.is_empty())
    }

    pub(crate) fn pending_steers(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .turn
            .iter()
            .flat_map(|turn| turn.steers.iter().cloned())
            .collect();
        ids.sort();
        ids
    }

    pub(crate) fn pending_inputs(&self) -> Vec<String> {
        self.pending_steers()
            .into_iter()
            .filter(|id| self.inputs.contains_key(id))
            .collect()
    }

    pub(crate) fn reconcile(
        &mut self,
        seq: u64,
        delivered: &[String],
        status: Value,
        out: &mut Out,
    ) {
        let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| turn.seq == seq && turn.accepted)
        else {
            return;
        };
        for id in delivered {
            turn.steers.remove(id);
        }
        for id in delivered {
            self.resolve_input(id, "started", out);
        }
        if status.get("type").and_then(Value::as_str) == Some("idle") && !self.pending.is_empty() {
            out.abort = true;
            self.end(
                Ending::Failed(
                    "OpenCode resync reported idle while a permission or question is unresolved."
                        .into(),
                ),
                out,
            );
            return;
        }
        self.resync(seq, status, out);
    }

    pub(crate) fn refuse_steer(&mut self, seq: u64, id: &str, out: &mut Out) {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) else {
            return;
        };
        turn.steer_requests.remove(id);
        if !turn.steers.remove(id) {
            return;
        }
        if turn.steers.is_empty()
            && let Some(ending) = turn.ended.take()
        {
            self.end_turn(ending, out);
        }
    }

    pub(crate) fn end_seq(&mut self, seq: u64, ending: Ending, out: &mut Out) {
        if self.current() == Some(seq) {
            self.end(ending, out);
        }
    }

    pub(crate) fn end(&mut self, ending: Ending, out: &mut Out) {
        match self.turn.as_mut() {
            None => {}
            Some(turn)
                if !turn.accepted
                    || (matches!(ending, Ending::Idle | Ending::Done)
                        && !turn.steers.is_empty()) =>
            {
                turn.ended.get_or_insert(ending);
            }
            Some(_) => self.end_turn(ending, out),
        }
    }

    pub(crate) fn exit(&mut self, ending: Ending, out: &mut Out) {
        if self.accepted() {
            self.end_turn(ending, out);
        }
        self.turn = None;
        self.background.clear();
        self.forget_parts();
        self.pending.clear();
        self.questions.clear();
        self.shown = None;
        self.natives.clear();
        self.direct_inputs.clear();
        self.native_requests.clear();
        self.native_sent.clear();
        self.stopping.clear();
        self.sync_background(out);
    }

    fn end_turn(&mut self, ending: Ending, out: &mut Out) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let streamed = matches!(ending, Ending::Idle | Ending::Cancelled);
        if streamed {
            out.signals
                .push(HarnessSignal::Event(HarnessEvent::MessageCompleted));
            out.signals
                .push(HarnessSignal::Event(HarnessEvent::ReasoningCompleted));
        }
        let outcome = match ending {
            Ending::Idle | Ending::Done => TurnOutcome::Completed,
            Ending::Cancelled => TurnOutcome::Cancelled,
            Ending::Failed(message) => TurnOutcome::failed(message),
            Ending::Unavailable(message, reason) => {
                TurnOutcome::failed(message).with_unavailable(Some(reason))
            }
            Ending::Unauthorized(message) => TurnOutcome::Failed {
                message,
                auth_required: true,
                unavailable: None,
            },
            Ending::QuotaExceeded(message, retry_after_ms) => {
                let resets_at =
                    retry_after_ms.map(|ms| minicode_kernel::now_ms().saturating_add(ms));
                out.signals
                    .push(HarnessSignal::Event(HarnessEvent::UsageLimited {
                        resets_at,
                        window: None,
                    }));
                TurnOutcome::Failed {
                    message,
                    auth_required: false,
                    unavailable: None,
                }
            }
            Ending::AccountBlocked(message, reason) => {
                out.signals
                    .push(HarnessSignal::Event(HarnessEvent::AccountBlocked {
                        reason,
                    }));
                TurnOutcome::failed(message).with_unavailable(Some(FallbackReason::Billing))
            }
        };
        let mut withdrawn: Vec<String> = turn.steers.into_iter().collect();
        withdrawn.sort();
        if !matches!(outcome, TurnOutcome::Cancelled) {
            for native_id in &withdrawn {
                if let Some(id) = self.inputs.get(native_id) {
                    out.signals.push(HarnessSignal::InputLifecycle {
                        id: id.clone(),
                        state: "completed".into(),
                    });
                }
            }
        }
        out.withdrawn.extend(withdrawn);
        for native in self.natives.values_mut() {
            if native.state.live() && !self.background.contains_key(&native.call) {
                native.state = NativeExecutionState::Interrupted;
            }
        }
        self.sync_native(out);
        self.forget_parts();
        self.sync_background(out);
        out.signals.push(HarnessSignal::TurnSettled { outcome });
    }

    pub(crate) fn execution_disconnected(&mut self, out: &mut Out) {
        self.execution_known = false;
        self.gap += 1;
        if self.native_profile == NativeControlProfile::DirectConversation {
            for native in self.natives.values_mut() {
                native.continuous = false;
            }
            self.sync_native(out);
        }
        out.signals.push(HarnessSignal::ExecutionState {
            running: self.reported_execution.clone(),
            agents: self.background_agents(),
            known: false,
        });
    }

    fn sync_background(&mut self, out: &mut Out) {
        let mut running: Vec<_> = self.background.keys().cloned().collect();
        running.sort();
        if running != self.reported_execution || (!self.execution_reported && !self.busy()) {
            self.execution_reported = true;
            self.reported_execution.clone_from(&running);
            out.signals.push(HarnessSignal::ExecutionState {
                running,
                agents: self.background_agents(),
                known: self.execution_known,
            });
        }
        let now = background::titles(self.turn.is_some(), self.background.values().cloned());
        if let Some((tasks, agents)) = background::changed(&mut self.reported_background, now) {
            out.signals
                .push(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
                    tasks,
                    agents,
                }));
        }
    }

    fn forget_parts(&mut self) {
        if !self.background.is_empty() {
            let background = &self.background;
            self.subagents
                .retain(|_, call| background.contains_key(call));
            let subagents = &self.subagents;
            self.subagent_models
                .retain(|child, _| subagents.contains_key(child));
            return;
        }
        self.roles.clear();
        self.parts.clear();
        self.emitted.clear();
        self.subagents.clear();
        self.subagent_models.clear();
        self.backlog.clear();
        self.backlog_order.clear();
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.turn
            .as_ref()
            .and_then(|turn| turn.deadline)
            .map(|(at, _)| at)
    }

    pub(crate) fn tick(&mut self, now: Instant, out: &mut Out) {
        let Some((at, which)) = self.turn.as_ref().and_then(|turn| turn.deadline) else {
            return;
        };
        if now < at {
            return;
        }
        let message = match which {
            Deadline::Stall => {
                out.abort = true;
                let ms = STALL.as_millis();
                format!(
                    "OpenCode sent nothing for the prompt. {STALL_HINT} opencode_stall_ms={ms}, asked for {ms}"
                )
            }
            Deadline::Compaction => {
                let ms = SUMMARIZE_TIMEOUT.as_millis();
                format!(
                    "OpenCode's compaction didn't finish: summarize_ms={ms}, still running after {ms} ms"
                )
            }
        };
        self.end(Ending::Failed(message), out);
    }

    pub(crate) fn resync(&mut self, seq: u64, status: Value, out: &mut Out) {
        if self.current() != Some(seq) || !self.accepted() {
            return;
        }
        self.status(&json!({"status": status}), out);
    }

    fn emit(&mut self, event: HarnessEvent, out: &mut Out) {
        match self.turn.as_mut() {
            Some(turn) if turn.accepted => out.signals.push(HarnessSignal::Event(event)),
            Some(turn) => turn.held.push(HarnessSignal::Event(event)),
            None => {}
        }
    }
}

fn permission_preview(
    permission: &str,
    patterns: &[String],
    metadata: &Value,
) -> Option<ToolPreview> {
    let first = patterns.first();
    let mut state = metadata.as_object().cloned().unwrap_or_default();
    let input = match metadata.get("input") {
        Some(input) if !input.is_null() => input.clone(),
        _ => first.map_or(Value::Null, |path| json!({"path": path})),
    };
    state.insert("input".into(), input);
    let part = |state: Map<String, Value>| Part {
        id: String::new(),
        kind: "tool".into(),
        message: None,
        call: None,
        tool: Some(permission.to_owned()),
        text: None,
        ended: false,
        state: Value::Object(state),
    };
    tool_preview(&part(state)).or_else(|| {
        let path = first?;
        let input = json!({"path": path, "pattern": path});
        tool_preview(&part(Map::from_iter([("input".into(), input)])))
    })
}

fn tool_update(part: &Part, call: &str) -> HarnessEvent {
    let kind = tool_kind(part.tool.as_deref().unwrap_or("tool"));
    let preview = tool_preview(part);
    let title = tool_title(part, preview.as_ref());
    let failed = part.status() == "error";
    let detail = tool_detail(part).or_else(|| {
        failed.then(|| {
            if kind == "agent" {
                "Subagent failed.".to_owned()
            } else {
                "Tool failed.".to_owned()
            }
        })
    });
    let status = if failed { "failed" } else { part.status() };
    HarnessEvent::ToolUpdated {
        call_id: call.to_owned(),
        title: Some(title),
        kind: Some(kind),
        status: Some(status.to_owned()),
        detail,
        preview,
        paths: Vec::new(),
        agent_model: None,
    }
}

mod direct;
mod frames;
mod refusals;

mod requests;

#[cfg(test)]
mod tests;
