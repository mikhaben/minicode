use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};

use super::protocol::{self, Delta, UiRequest, str_field, strip_ansi};
use super::subagents::{
    BackgroundSubagent, background_completions, background_launch, background_stop_result,
    subagent_events,
};
use super::tools;
use minicode_harness::api::QuestionDecision;
use minicode_harness::api::{
    HarnessError, HarnessEvent, HarnessSignal, NativeAgentObservation, NativeExecutionObservation,
    NativeRefusal, TurnOutcome,
};
use minicode_kernel::now_ms;
use minicode_protocol::sessions::{
    ApprovalDecision, NativeControlProfile, NativeExecutionState, RequestId, UserQuestion,
    UserQuestionOption, Wake, WakeReason,
};
use minicode_protocol::sessions::{FallbackReason, TurnMetrics};

pub(super) enum Op {
    Flush,
    Idle {
        seq: u64,
        generation: u64,
        busy: Option<bool>,
    },
    Stats {
        seq: u64,
        generation: u64,
        context: Option<(Option<u64>, Option<u64>)>,
    },
    PromptAck {
        seq: u64,
        command_only: bool,
    },
    InputAdmitted {
        id: String,
    },
    Finish {
        seq: u64,
        outcome: TurnOutcome,
    },
    Compacted {
        seq: u64,
        result: Result<Value, String>,
    },
    Emit(Vec<HarnessEvent>),
    EmitAny(Vec<HarnessEvent>),
    DialogExpired {
        id: String,
    },
}

const IDLE_CONFIRM_ATTEMPTS: u32 = 3;

pub(super) enum Task {
    ConfirmIdle {
        seq: u64,
        generation: u64,
    },
    Stats {
        seq: u64,
        generation: u64,
    },
    Abort,
    DialogTimeout {
        id: String,
        after: Duration,
    },
    Gate {
        op: minicode_harness::shared::gate_ops::GateOp,
        reply: Value,
    },
}

#[derive(Default)]
pub(super) struct Effects {
    pub(super) writes: Vec<Value>,
    pub(super) tasks: Vec<Task>,
    pub(super) acked: Option<u64>,
    pub(super) finished: Option<u64>,
    pub(super) lost: Option<HarnessError>,
}

struct Tool {
    name: String,
    input: Map<String, Value>,
    partial: String,
    title: String,
    finished: bool,
}

struct PendingBackgroundStop {
    run_id: String,
    request_id: Option<String>,
    outcome: Option<Result<(), String>>,
}

pub(super) struct Turn {
    pub(super) seq: u64,
    pub(super) compact: bool,
    pub(super) cancelled: bool,
    shown: bool,
    settling: bool,
    resettle: bool,
    settle_when_idle: bool,
    idle_failures: u32,
    retrying: bool,
    generation: u64,
    saw_activity: bool,
    prose: BTreeMap<(u64, bool), String>,
    message_open: bool,
    error: Option<String>,
    failure: Option<String>,
    unavailable: Option<FallbackReason>,
    aborted: bool,
    spent: protocol::TurnSpent,
    tools: HashMap<String, Tool>,
    tool_index: HashMap<i64, String>,
    sent_context: Option<(Option<u64>, Option<u64>)>,
    sent_metrics: Option<TurnMetrics>,
}

impl Turn {
    fn new(seq: u64, compact: bool) -> Self {
        Self {
            seq,
            compact,
            cancelled: false,
            shown: false,
            settling: false,
            resettle: false,
            settle_when_idle: false,
            idle_failures: 0,
            retrying: false,
            generation: 0,
            saw_activity: false,
            prose: BTreeMap::new(),
            message_open: false,
            error: None,
            failure: None,
            aborted: false,
            spent: protocol::TurnSpent::default(),
            tools: HashMap::new(),
            tool_index: HashMap::new(),
            sent_context: None,
            sent_metrics: None,
            unavailable: None,
        }
    }
}

pub(super) struct Core {
    pub(super) objectives: Arc<Mutex<minicode_harness::shared::objectives::Objectives>>,
    pub(super) objectives_generation: u64,
    pub(super) bound: bool,
    outbox: Vec<HarnessSignal>,
    pub(super) session_id: String,
    pub(super) session_file: Option<PathBuf>,
    pub(super) model: Option<String>,
    pub(super) context_window: Option<u64>,
    pub(super) thinking: Option<String>,
    seq: u64,
    pub(super) turn: Option<Turn>,
    muted: bool,
    pub(super) suppress_wake: bool,
    compacting: bool,
    manual_compacting: Option<u64>,
    waiting: HashMap<String, UiRequest>,
    background_subagents: BTreeMap<String, BackgroundSubagent>,
    pending_background_stop: Option<PendingBackgroundStop>,
    unknown_execution: bool,
    unresolved_steers: HashSet<String>,
    pub(super) retained_untracked: bool,
    steers: Vec<String>,
    admitted_steers: HashSet<String>,
    execution_snapshot: Option<(Vec<String>, bool)>,
    pub(super) activity_generation: u64,
    pub(super) exited: bool,
    pub(super) exit_message: Option<String>,
    pub(super) retired: bool,
    pub(super) wrote: bool,
}

impl Core {
    pub(super) fn accept_objectives(
        &mut self,
        seq: u64,
        generation: u64,
        delivery: minicode_harness::shared::objectives::Delivery,
    ) {
        if !self.retired
            && !self.exited
            && self.seq == seq
            && self.objectives_generation == generation
        {
            let signal = self
                .objectives
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .accepted(delivery);
            self.push(signal);
        }
    }
    pub(super) fn new() -> Self {
        Self {
            objectives: Arc::default(),
            objectives_generation: 0,
            bound: false,
            outbox: Vec::new(),
            session_id: String::new(),
            session_file: None,
            model: None,
            context_window: None,
            thinking: None,
            seq: 0,
            turn: None,
            muted: false,
            suppress_wake: false,
            compacting: false,
            manual_compacting: None,
            waiting: HashMap::new(),
            background_subagents: BTreeMap::new(),
            pending_background_stop: None,
            unknown_execution: false,
            unresolved_steers: HashSet::new(),
            retained_untracked: false,
            steers: Vec::new(),
            admitted_steers: HashSet::new(),
            execution_snapshot: None,
            activity_generation: 0,
            exited: false,
            exit_message: None,
            retired: false,
            wrote: false,
        }
    }

    pub(super) fn adopt(&mut self, id: String, state: protocol::SessionState) {
        self.session_id = id;
        self.session_file = state.session_file;
        if state.model.is_some() {
            self.model = state.model;
        }
        if state.context_window.is_some() {
            self.context_window = state.context_window;
        }
        if state.thinking.is_some() {
            self.thinking = state.thinking;
        }
    }

    pub(super) fn bind(&mut self, opening: Vec<HarnessSignal>) {
        self.outbox.splice(0..0, opening);
        self.bound = true;
    }

    pub(super) fn take_outbox(&mut self) -> Vec<HarnessSignal> {
        if self.bound {
            if !self.outbox.is_empty() {
                self.report_execution();
            }
            std::mem::take(&mut self.outbox)
        } else {
            Vec::new()
        }
    }

    fn report_execution(&mut self) {
        if self.exited {
            return;
        }
        let running: Vec<_> = self.background_subagents.keys().cloned().collect();
        let known = self.idle_compaction_ready();
        if self.execution_snapshot.as_ref() != Some(&(running.clone(), known)) {
            self.execution_snapshot = Some((running.clone(), known));
            self.outbox.push(HarnessSignal::ExecutionState {
                agents: running.clone(),
                running,
                known,
            });
        }
    }

    pub(super) fn begin(&mut self, compact: bool) -> u64 {
        self.seq += 1;
        self.turn = Some(Turn::new(self.seq, compact));
        self.muted = false;
        if compact {
            self.manual_compacting = Some(self.seq);
        }
        self.seq
    }

    pub(super) fn abandon(&mut self, seq: u64, reason: &str, fx: &mut Effects) {
        let Some(turn) = self.turn.as_ref().filter(|turn| turn.seq == seq) else {
            return;
        };
        if turn.shown {
            let outcome = failed(reason.to_owned());
            self.close_turn(outcome, fx);
        } else {
            self.turn = None;
            if self.manual_compacting == Some(seq) {
                self.manual_compacting = None;
            }
        }
    }

    pub(super) fn live(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| !turn.cancelled)
    }

    pub(super) fn idle_compaction_ready(&self) -> bool {
        !self.exited
            && !self.unknown_execution
            && self.unresolved_steers.is_empty()
            && !self.retained_untracked
            && self.turn.is_none()
            && !self.compacting
            && self.manual_compacting.is_none()
            && self.waiting.is_empty()
            && self.background_subagents.is_empty()
            && self.pending_background_stop.is_none()
    }

    pub(super) fn invalidate_idle(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.generation += 1;
        }
    }

    pub(super) fn stop(&mut self, fx: &mut Effects) -> Option<u64> {
        let turn = self.turn.as_mut().filter(|turn| !turn.cancelled)?;
        turn.cancelled = true;
        let seq = turn.seq;
        self.muted = true;
        self.suppress_wake = true;
        let mut waiting: Vec<(String, UiRequest)> = self.waiting.drain().collect();
        waiting.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, request) in waiting {
            fx.writes.push(request.response(false, None));
            let request_id = RequestId(id);
            self.turn_event(match request {
                UiRequest::Confirm { .. } => HarnessEvent::ApprovalResolved {
                    request_id,
                    decision: ApprovalDecision::Cancelled,
                },
                _ => HarnessEvent::QuestionResolved {
                    request_id,
                    decision: QuestionDecision::Skipped,
                },
            });
        }
        Some(seq)
    }

    pub(super) fn take_waiting(&mut self, id: &str, approval: bool) -> Result<UiRequest, String> {
        match self.waiting.remove(id) {
            Some(request) if matches!(request, UiRequest::Confirm { .. }) == approval => {
                Ok(request)
            }
            Some(request) => {
                let what = if approval {
                    "is a question, not a permission request"
                } else {
                    "is a permission request, not a question"
                };
                self.waiting.insert(id.to_owned(), request);
                Err(format!("Pi's request {id} {what}"))
            }
            None => Err(format!("Pi has no pending request {id}")),
        }
    }

    fn push(&mut self, signal: HarnessSignal) {
        self.outbox.push(signal);
    }

    fn steer_started(&mut self, frame: &Value) {
        let Some(at) = self
            .steers
            .iter()
            .position(|id| super::steering::started(frame, id))
        else {
            return;
        };
        let id = self.steers.remove(at);
        self.unresolved_steers.remove(&id);
        self.admitted_steers.remove(&id);
        self.push(HarnessSignal::InputLifecycle {
            id,
            state: "started".into(),
        });
    }

    pub(super) fn steer_sent(&mut self, id: String) {
        self.unresolved_steers.insert(id.clone());
        self.steers.push(id);
    }

    pub(super) fn steer_refused(&mut self, id: &str) {
        self.steers.retain(|sent| sent != id);
        self.unresolved_steers.remove(id);
        self.admitted_steers.remove(id);
        self.report_execution();
    }

    pub(super) fn steer_admitted(&mut self, id: &str, answer: &Value) {
        let queued = answer.get("disposition").and_then(Value::as_str) == Some("queued");
        if queued && self.steers.iter().any(|sent| sent == id) {
            self.admitted_steers.insert(id.to_owned());
        }
    }

    pub(super) fn abort_answered(&mut self) {
        let admitted = std::mem::take(&mut self.admitted_steers);
        let (dropped, kept): (Vec<_>, Vec<_>) =
            self.steers.drain(..).partition(|id| admitted.contains(id));
        self.steers = kept;
        for id in dropped {
            self.unresolved_steers.remove(&id);
            self.push(HarnessSignal::InputLifecycle {
                id,
                state: "cancelled".into(),
            });
        }
    }

    pub(super) fn forget_steers(&mut self) {
        self.steers.clear();
        self.admitted_steers.clear();
    }

    fn turn_event(&mut self, event: HarnessEvent) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        turn.shown = true;
        self.push(HarnessSignal::Event(event));
    }

    fn durable_event(&mut self, event: HarnessEvent) {
        if let Some(turn) = self.turn.as_mut() {
            turn.shown = true;
        }
        self.push(HarnessSignal::Event(event));
    }

    pub(super) fn background_stop_ids(&mut self) -> Vec<String> {
        if self.background_subagents.is_empty() {
            return Vec::new();
        }
        self.suppress_wake = true;
        self.background_subagents.keys().cloned().collect()
    }

    pub(super) fn background_stop_failed(&mut self) {
        self.pending_background_stop = None;
        self.suppress_wake = false;
    }

    pub(super) fn native_stop(
        &self,
        run_id: &str,
        execution: &str,
    ) -> Result<(), (NativeRefusal, &'static str)> {
        let Some(agent) = self
            .background_subagents
            .get(run_id)
            .filter(|_| !self.exited)
        else {
            return Err((
                NativeRefusal::Unavailable,
                "Pi no longer runs that subagent",
            ));
        };
        if execution != run_id {
            return Err((NativeRefusal::Stale, "the subagent no longer runs that run"));
        }
        if agent.batch {
            return Err((
                NativeRefusal::Unsupported,
                "pi-subagents stops a batch only as a whole",
            ));
        }
        if self.turn.is_some() {
            return Err((
                NativeRefusal::Unsupported,
                "Pi takes a subagent's Stop only while its lead runs no turn",
            ));
        }
        Ok(())
    }

    fn native(&mut self, agent: &BackgroundSubagent, state: NativeExecutionState) {
        self.push(HarnessSignal::NativeAgent(NativeAgentObservation {
            key: agent.run_id.clone(),
            parent_key: None,
            call_id: Some(agent.call_id.clone()),
            name: Some(agent.title.clone()),
            agent_type: None,
            model: agent.model.clone(),
            effort: None,
            profile: if agent.batch {
                NativeControlProfile::ReadOnly
            } else {
                NativeControlProfile::StopOnly
            },
            execution: Some(NativeExecutionObservation {
                key: agent.run_id.clone(),
                state,
            }),
            interactions: Vec::new(),
        }));
    }

    pub(super) fn begin_background_stop_command(&mut self, run_id: &str) {
        self.pending_background_stop = Some(PendingBackgroundStop {
            run_id: run_id.to_owned(),
            request_id: None,
            outcome: None,
        });
    }

    pub(super) fn take_background_stop_result(
        &mut self,
        run_id: &str,
    ) -> Option<Result<(), String>> {
        let pending = self
            .pending_background_stop
            .take()
            .filter(|pending| pending.run_id == run_id)?;
        pending.outcome
    }

    fn live_turn(&mut self, seq: u64) -> Option<&mut Turn> {
        self.turn
            .as_mut()
            .filter(|turn| turn.seq == seq && !turn.cancelled)
    }

    pub(super) fn op(&mut self, op: Op, fx: &mut Effects) {
        match op {
            Op::Flush => {}
            Op::PromptAck { seq, command_only } => {
                if self
                    .live_turn(seq)
                    .is_some_and(|turn| command_only && !turn.saw_activity)
                {
                    self.settle(fx);
                }
            }
            Op::Idle {
                seq,
                generation,
                busy,
            } => {
                let compacting = self.compacting;
                let Some(turn) = self.live_turn(seq) else {
                    return;
                };
                if busy.is_some() {
                    turn.idle_failures = 0;
                }
                if generation != turn.generation {
                    turn.idle_failures = 0;
                    turn.resettle = false;
                    fx.tasks.push(Task::ConfirmIdle {
                        seq,
                        generation: turn.generation,
                    });
                } else if busy == Some(false) && !compacting && !turn.retrying {
                    turn.resettle = false;
                    fx.tasks.push(Task::Stats { seq, generation });
                } else if busy.is_none() && !compacting && !turn.retrying {
                    turn.resettle = false;
                    turn.idle_failures += 1;
                    if turn.idle_failures < IDLE_CONFIRM_ATTEMPTS {
                        fx.tasks.push(Task::ConfirmIdle { seq, generation });
                    } else {
                        fx.lost = Some(HarnessError::Protocol {
                            message: format!(
                                "Pi did not answer get_state after {IDLE_CONFIRM_ATTEMPTS} attempts"
                            ),
                        });
                    }
                } else if std::mem::take(&mut turn.resettle) {
                    fx.tasks.push(Task::ConfirmIdle { seq, generation });
                } else {
                    turn.settling = false;
                    turn.settle_when_idle = true;
                }
            }
            Op::Stats {
                seq,
                generation,
                context,
            } => {
                let Some(turn) = self.live_turn(seq) else {
                    return;
                };
                if generation != turn.generation || turn.resettle {
                    turn.resettle = false;
                    fx.tasks.push(Task::ConfirmIdle {
                        seq,
                        generation: turn.generation,
                    });
                    return;
                }
                self.flush_error();
                let ended = match self.live_turn(seq) {
                    Some(turn) if turn.aborted => None,
                    turn => Some(turn.and_then(|turn| {
                        let reason = turn.unavailable;
                        turn.failure.take().map(|failure| (failure, reason))
                    })),
                };
                let outcome = match ended {
                    None => TurnOutcome::Cancelled,
                    Some(None) => TurnOutcome::Completed,
                    Some(Some((failure, _))) if protocol::names_usage_limit(&failure) => {
                        self.turn_event(HarnessEvent::UsageLimited {
                            resets_at: None,
                            window: None,
                        });
                        failed(failure).with_unavailable(Some(FallbackReason::UsageLimit))
                    }
                    Some(Some((failure, reason))) => failed(failure).with_unavailable(reason),
                };
                if let Some((used, window)) = context {
                    self.turn_event(HarnessEvent::Context { used, window });
                }
                self.close_turn(outcome, fx);
            }
            Op::Finish { seq, outcome } => {
                if self.turn.as_ref().is_some_and(|turn| turn.seq == seq) {
                    self.close_turn(outcome, fx);
                }
            }
            Op::Compacted { seq, result } => {
                if self.manual_compacting == Some(seq) {
                    self.manual_compacting = None;
                }
                if self.live_turn(seq).is_none() {
                    return;
                }
                match result {
                    Ok(data) => {
                        let used =
                            protocol::count_field(&data, "estimatedTokensAfter").filter(|n| *n > 0);
                        if let Some(used) = used {
                            let window = self.context_window;
                            self.turn_event(HarnessEvent::Context {
                                used: Some(used),
                                window,
                            });
                        }
                        self.close_turn(TurnOutcome::Completed, fx);
                    }
                    Err(message) => self.close_turn(failed(message), fx),
                }
            }
            Op::InputAdmitted { id } => self.push(HarnessSignal::InputLifecycle {
                id,
                state: "admitted".into(),
            }),
            Op::Emit(events) => {
                for event in events {
                    self.turn_event(event);
                }
            }
            Op::EmitAny(events) => {
                for event in events {
                    self.push(HarnessSignal::Event(event));
                }
            }
            Op::DialogExpired { id } => {
                let Some(request) = self.waiting.remove(&id) else {
                    return;
                };
                let request_id = RequestId(id);
                self.turn_event(match request {
                    UiRequest::Confirm { .. } => HarnessEvent::ApprovalResolved {
                        request_id,
                        decision: ApprovalDecision::Cancelled,
                    },
                    _ => HarnessEvent::QuestionResolved {
                        request_id,
                        decision: QuestionDecision::Skipped,
                    },
                });
            }
        }
    }

    pub(super) fn exited(
        &mut self,
        stopped: bool,
        message: &str,
        failure: Option<HarnessError>,
        fx: &mut Effects,
    ) {
        self.exited = true;
        if let Some(turn) = &self.turn {
            let outcome = if let Some(error) = failure {
                TurnOutcome::failed_by(error)
            } else if stopped || turn.cancelled {
                TurnOutcome::Cancelled
            } else {
                failed(message.to_owned())
            };
            self.close_turn(outcome, fx);
        }
        self.waiting.clear();
        self.compacting = false;
        self.manual_compacting = None;
    }

    fn close_turn(&mut self, outcome: TurnOutcome, fx: &mut Effects) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        if !turn.compact && turn.message_open {
            self.push(HarnessSignal::Event(HarnessEvent::MessageCompleted));
            self.push(HarnessSignal::Event(HarnessEvent::ReasoningCompleted));
        }
        let mut waiting: Vec<(String, UiRequest)> = self.waiting.drain().collect();
        waiting.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, request) in waiting {
            fx.writes.push(request.response(false, None));
            let request_id = RequestId(id);
            self.push(HarnessSignal::Event(match request {
                UiRequest::Confirm { .. } => HarnessEvent::ApprovalResolved {
                    request_id,
                    decision: ApprovalDecision::Cancelled,
                },
                _ => HarnessEvent::QuestionResolved {
                    request_id,
                    decision: QuestionDecision::Cancelled,
                },
            }));
        }
        self.push(HarnessSignal::TurnSettled { outcome });
        fx.finished = Some(turn.seq);
    }
}

fn question(
    request_id: RequestId,
    title: String,
    allow_custom: bool,
    options: &[String],
    auto_resolve_at: Option<i64>,
) -> HarnessEvent {
    HarnessEvent::QuestionAsked {
        questions: vec![UserQuestion {
            id: request_id.0.clone(),
            header: None,
            prompt: title.clone(),
            multi_select: false,
            allow_custom,
            options: options
                .iter()
                .enumerate()
                .map(|(index, label)| UserQuestionOption {
                    id: index.to_string(),
                    label: strip_ansi(label),
                    description: None,
                })
                .collect(),
        }],
        request_id,
        title: Some(title),
        call_id: None,
        auto_resolve_at,
    }
}

pub(super) fn answer_value(
    request: &UiRequest,
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
) -> Option<String> {
    match request {
        UiRequest::Select { id, options, .. } => {
            let chosen = answers.get(id)?.first()?;
            if chosen.is_empty() || !chosen.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            options.get(chosen.parse::<usize>().ok()?).cloned()
        }
        UiRequest::Text { id, .. } => custom.get(id).cloned(),
        UiRequest::Confirm { .. } | UiRequest::Show { .. } => None,
    }
}

pub(super) fn failed(message: String) -> TurnOutcome {
    TurnOutcome::Failed {
        auth_required: protocol::asks_sign_in(&message),
        message,
        unavailable: None,
    }
}

mod frames;

mod tool_frames;

#[cfg(test)]
mod tests;
