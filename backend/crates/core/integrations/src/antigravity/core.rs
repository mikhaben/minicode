use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use super::acp::{self, SessionConfig, str_field};
use super::core_ask::{
    Ask, PendingWarning, continuing_error, lost_model_error, remote_failure,
    remote_failure_with_warning, terminal_warning_error,
};
use super::elicitation::{self, Form};
use super::quota;
use minicode_harness::api::{
    HarnessError, HarnessEvent, HarnessSignal, InteractionReply, PermissionDecision,
    QuestionDecision, TurnOutcome, UserQuestionReply,
};
use minicode_harness::shared::jsonrpc::{RpcError, RpcId};
use minicode_protocol::sessions::{
    ApprovalDecision, FallbackReason, RequestId, RuntimeMode, UserQuestion,
};

#[path = "core_compact.rs"]
mod compact;
#[path = "core_tools.rs"]
mod tools;

use tools::ToolCall;

pub(super) const BUSY: &str = "Antigravity is already running a turn";

pub(super) const STOP_TIMEOUT: Duration = Duration::from_secs(10);

const NO_STOP_REPLY: &str = "Antigravity Stop (no reply to the stopped prompt)";

const OUT_OF_CAPACITY: &str = "Antigravity's model is out of server capacity right now (MODEL_CAPACITY_EXHAUSTED). This is Google's capacity, not your account's quota.";

#[derive(Debug)]
struct Turn {
    seq: u64,
    prompts: Vec<Prompt>,
    acked: bool,
    cancelled: bool,
    message: bool,
    reasoning: bool,
    limit: Option<LimitReset>,
    lost_model: bool,
    out_of_capacity: bool,
    pending_warning: Option<PendingWarning>,
    usage: acp::TurnUsage,
    compaction_reply: Option<String>,
}

#[derive(Debug)]
struct Prompt {
    rpc: u64,
    run_id: Option<String>,
}

#[derive(Debug)]
pub(super) struct Admitting {
    pub run_id: Option<String>,
    pub stopped: bool,
}

#[derive(Debug)]
enum LimitReset {
    Unknown,
    Known,
}

#[derive(Debug)]
struct Waiting {
    rpc: RpcId,
    call_id: Option<String>,
    ask: Ask,
}

#[derive(Debug)]
pub(super) struct Reply {
    pub rpc: RpcId,
    pub answer: Value,
    pub approval: Option<(String, bool)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum TurnState {
    Waiting,
    Acked,
    Gone,
    Refused(HarnessError),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum PermissionReply {
    Answer(Value),
    Asked,
}

#[derive(Debug)]
pub(super) struct Core {
    pub session: Option<String>,
    pub config: SessionConfig,
    pub runtime_mode: RuntimeMode,
    pub muted: bool,
    pub admitting: Option<Admitting>,
    pub conversing: bool,
    compacted: bool,
    workspace: PathBuf,
    turn: Option<Turn>,
    refused: Option<(u64, HarnessError)>,
    waiting: BTreeMap<String, Waiting>,
    process_tag: String,
    next_request: u64,
    next_turn: u64,
    last_acked: u64,
    tools: HashMap<String, ToolCall>,
    stop_deadline: Option<(u64, Instant)>,
    outbox: Vec<HarnessSignal>,
}

impl Core {
    pub(super) fn new(runtime_mode: RuntimeMode, workspace: PathBuf) -> Core {
        Core {
            session: None,
            config: SessionConfig::default(),
            runtime_mode,
            muted: false,
            admitting: None,
            conversing: false,
            compacted: false,
            workspace,
            turn: None,
            refused: None,
            waiting: BTreeMap::new(),
            process_tag: uuid::Uuid::now_v7().simple().to_string(),
            next_request: 0,
            next_turn: 0,
            last_acked: 0,
            tools: HashMap::new(),
            stop_deadline: None,
            outbox: Vec::new(),
        }
    }

    pub(super) fn bind(&mut self, session: String, model: Option<String>, notice: Option<String>) {
        self.outbox.insert(
            0,
            HarnessSignal::Bound {
                resume: minicode_harness::api::ResumeRef(session.clone()),
                model,
                transcript: None,
            },
        );
        if let Some(message) = notice {
            self.outbox.push(HarnessSignal::Event(HarnessEvent::Error {
                message,
                continues: true,
                auth_required: false,
                unavailable: None,
            }));
        }
        self.session = Some(session);
        self.report_idle();
    }

    fn report_idle(&mut self) {
        self.outbox.push(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        });
    }

    pub(super) fn push(&mut self, signal: HarnessSignal) {
        self.outbox.push(signal);
    }

    pub(super) fn take_outbox(&mut self) -> Vec<HarnessSignal> {
        std::mem::take(&mut self.outbox)
    }

    pub(super) fn busy(&self) -> bool {
        self.turn.is_some()
    }

    pub(super) fn begin(&mut self) -> u64 {
        self.next_turn += 1;
        self.turn = Some(Turn {
            seq: self.next_turn,
            prompts: Vec::new(),
            acked: false,
            cancelled: false,
            message: false,
            reasoning: false,
            limit: None,
            lost_model: false,
            out_of_capacity: false,
            pending_warning: None,
            usage: acp::TurnUsage::default(),
            compaction_reply: None,
        });
        self.next_turn
    }

    pub(super) fn prompting(&mut self, seq: u64, rpc: u64, run_id: String) {
        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) {
            turn.prompts.push(Prompt {
                rpc,
                run_id: Some(run_id),
            });
        }
    }

    pub(super) fn steerable(&self) -> Result<String, &'static str> {
        let Some(session) = self.session.as_ref() else {
            return Err("Antigravity has no open session");
        };
        let Some(turn) = self.turn.as_ref() else {
            return Err("Antigravity is not running a turn");
        };
        if turn.cancelled {
            return Err("Antigravity is stopping the current turn");
        }
        if self.compacting() {
            return Err("Antigravity is compacting the conversation");
        }
        if !self.waiting.is_empty() {
            return Err("Antigravity is waiting for your reply before it can be steered");
        }
        Ok(session.clone())
    }

    pub(super) fn add_steer(&mut self, rpc: u64) {
        if let Some(turn) = self.turn.as_mut() {
            turn.prompts.push(Prompt { rpc, run_id: None });
        }
    }

    pub(super) fn prompting_run(&self, run_id: &str) -> bool {
        self.compacting()
            || self.turn.as_ref().is_some_and(|turn| {
                turn.prompts
                    .iter()
                    .any(|prompt| prompt.run_id.as_deref() == Some(run_id))
            })
    }

    pub(super) fn prompt_seq(&self, rpc: u64) -> Option<u64> {
        self.turn
            .as_ref()
            .filter(|turn| turn.prompts.iter().any(|prompt| prompt.rpc == rpc))
            .map(|turn| turn.seq)
    }

    pub(super) fn state(&mut self, seq: u64) -> TurnState {
        if let Some((refused, _)) = &self.refused
            && *refused == seq
        {
            let (_, error) = self.refused.take().expect("checked above");
            return TurnState::Refused(error);
        }
        match &self.turn {
            Some(turn) if turn.seq == seq && !turn.acked => TurnState::Waiting,
            _ if self.last_acked >= seq => TurnState::Acked,
            _ => TurnState::Gone,
        }
    }

    fn ack(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.acked = true;
            self.last_acked = self.last_acked.max(turn.seq);
            self.conversing = true;
        }
    }

    pub(super) fn withdraw(&mut self, seq: u64) {
        if self.turn.as_ref().is_some_and(|turn| turn.seq == seq) {
            self.turn = None;
        }
    }

    pub(super) fn update(&mut self, params: &Value, now: i64) {
        if self.muted || str_field(params, "sessionId") != self.session.as_deref() {
            return;
        }
        let Some(update) = params.get("update") else {
            return;
        };
        let kind = str_field(update, "sessionUpdate").unwrap_or_default();
        match kind {
            "tool_call" | "tool_call_update" => {
                self.tool(update);
                return;
            }
            "config_option_update" => {
                self.config.absorb(update);
                if self.turn.is_some() && !self.has_pending_warning() {
                    self.ack();
                }
                return;
            }
            "current_mode_update" => {
                if let Some(mode) = str_field(update, "currentModeId") {
                    self.config.mode_current(mode);
                }
                if self.turn.is_some() && !self.has_pending_warning() {
                    self.ack();
                }
                return;
            }
            _ => {}
        }
        if self.turn.is_none() {
            return;
        }
        if kind == "usage_update" {
            if !self.compacting() && !self.has_pending_warning() {
                let used = update.get("used").and_then(Value::as_u64);
                let window = update.get("size").and_then(Value::as_u64);
                self.event(HarnessEvent::Context { used, window });
            }
            return;
        }
        if kind == "agent_message_chunk" && !self.compacting() {
            if let Some(text) = acp::chunk_text(update) {
                if quota::is_retry_notice(text) {
                    return;
                }
                if let Some(body) = quota::terminal_error(text)
                    && quota::names_poisoned_conversation(body)
                {
                    if let Some(turn) = self.turn.as_mut() {
                        PendingWarning::record(&mut turn.pending_warning, text, body);
                    }
                    return;
                }
            }
        }
        self.ack();
        if self.compaction_takes(kind, update) {
            return;
        }
        match kind {
            "agent_message_chunk" => {
                let Some(text) = acp::chunk_text(update) else {
                    return;
                };
                if quota::is_notice(text) {
                    self.clear_pending_warning();
                    self.limited(quota::resets_at(text, now));
                    return;
                }
                if quota::executor_warning(text) && quota::names_capacity(text) {
                    self.clear_pending_warning();
                    self.out_of_capacity();
                    return;
                }
                if let Some(body) = quota::terminal_error(text) {
                    if let Some(turn) = self.turn.as_mut() {
                        PendingWarning::record(&mut turn.pending_warning, text, body);
                    }
                    return;
                }
                if text.is_empty() && self.has_pending_warning() {
                    return;
                }
                self.flush_pending_warning();
                self.end_reasoning();
                if let Some(turn) = self.turn.as_mut() {
                    turn.message = true;
                }
                self.event(HarnessEvent::MessageDelta {
                    text: text.to_owned(),
                });
            }
            "agent_thought_chunk" => {
                let Some(text) = acp::chunk_text(update) else {
                    return;
                };
                self.flush_pending_warning();
                self.end_message();
                if let Some(turn) = self.turn.as_mut() {
                    turn.reasoning = true;
                }
                self.event(HarnessEvent::ReasoningDelta {
                    text: text.to_owned(),
                });
            }
            "plan" => {
                if let Some(items) = acp::plan_items(update) {
                    self.flush_pending_warning();
                    self.event(HarnessEvent::TasksUpdated {
                        key: None,
                        explanation: None,
                        merge: false,
                        authoritative: true,
                        provider_session_id: None,
                        items,
                    });
                }
            }
            "notice" => {
                let text = [str_field(update, "title"), str_field(update, "description")]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                if quota::names_quota(&text) {
                    self.limited(quota::resets_at(&text, now));
                } else if quota::names_capacity(&text) {
                    self.out_of_capacity();
                }
            }
            _ => {}
        }
    }

    fn lost_model(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.lost_model = true;
        }
        if let Some(model) = self.config.model.as_mut() {
            model.current.clear();
        }
    }

    fn limited(&mut self, resets_at: Option<i64>) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.cancelled
            || matches!(turn.limit, Some(LimitReset::Known))
            || matches!(turn.limit, Some(LimitReset::Unknown)) && resets_at.is_none()
        {
            return;
        }
        turn.limit = Some(if resets_at.is_some() {
            LimitReset::Known
        } else {
            LimitReset::Unknown
        });
        self.event(HarnessEvent::UsageLimited {
            resets_at,
            window: None,
        });
    }

    fn out_of_capacity(&mut self) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.cancelled || std::mem::replace(&mut turn.out_of_capacity, true) {
            return;
        }
        self.event(HarnessEvent::Error {
            message: OUT_OF_CAPACITY.to_owned(),
            continues: true,
            auth_required: false,
            unavailable: Some(FallbackReason::Overloaded),
        });
    }

    fn has_pending_warning(&self) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.pending_warning.is_some())
    }

    fn clear_pending_warning(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.pending_warning = None;
        }
    }

    fn flush_pending_warning(&mut self) {
        if let Some(pending) = self.turn.as_mut().and_then(|t| t.pending_warning.take()) {
            self.end_reasoning();
            if let Some(turn) = self.turn.as_mut() {
                turn.message = true;
            }
            self.event(HarnessEvent::MessageDelta { text: pending.raw });
        }
    }

    fn end_message(&mut self) {
        if let Some(turn) = self.turn.as_mut()
            && std::mem::take(&mut turn.message)
        {
            self.event(HarnessEvent::MessageCompleted);
        }
    }

    fn end_reasoning(&mut self) {
        if let Some(turn) = self.turn.as_mut()
            && std::mem::take(&mut turn.reasoning)
        {
            self.event(HarnessEvent::ReasoningCompleted);
        }
    }

    fn event(&mut self, event: HarnessEvent) {
        self.outbox.push(HarnessSignal::Event(event));
    }

    pub(super) fn permission(&mut self, rpc: RpcId, params: &Value) -> PermissionReply {
        let tool = params.get("toolCall").unwrap_or(&Value::Null);
        let call_id = str_field(tool, "toolCallId");
        if !self.interaction_is_current(params, call_id) {
            return PermissionReply::Answer(acp::cancelled_outcome());
        }
        self.ack();
        self.flush_pending_warning();
        if acp::is_question(tool) {
            let Some(question) = acp::question(params) else {
                return PermissionReply::Answer(acp::cancelled_outcome());
            };
            let ask = Ask::Question {
                id: question.id.clone(),
                options: question
                    .options
                    .iter()
                    .map(|option| option.id.clone())
                    .collect(),
            };
            return self.ask_question(rpc, ask, Some(question.id.clone()), vec![question]);
        }
        let options = acp::permission_options(params);
        let kind = str_field(tool, "kind");
        let Some(allow) = acp::choose(&options, true) else {
            let title = str_field(tool, "title").unwrap_or("a tool");
            self.event(HarnessEvent::Error {
                message: format!(
                    "Antigravity offered no one-time Allow for {title:?}, only a lasting choice, so Minicode refused it. Minicode never grants a lasting permission."
                ),
                continues: true,
                auth_required: false,
                unavailable: None,
            });
            return PermissionReply::Answer(acp::cancelled_outcome());
        };
        let automatic = match self.runtime_mode {
            RuntimeMode::FullAccess => true,
            RuntimeMode::AutoAcceptEdits => acp::edits_inside(tool, &self.workspace),
            RuntimeMode::Supervised | RuntimeMode::Auto | RuntimeMode::Unknown => false,
        };
        if automatic {
            return PermissionReply::Answer(acp::selected(&allow.id));
        }
        self.end_message();
        self.end_reasoning();
        let request_id = self.next_request_id();
        self.event(HarnessEvent::ApprovalRequested {
            request_id: RequestId(request_id.clone()),
            title: str_field(tool, "title")
                .map(str::to_owned)
                .unwrap_or_else(|| "Antigravity asks to run a tool".to_owned()),
            kind: kind.map(str::to_owned),
            call_id: call_id.map(str::to_owned),
            preview: acp::approval_preview(tool),
        });
        self.waiting.insert(
            request_id,
            Waiting {
                rpc,
                call_id: call_id.map(str::to_owned),
                ask: Ask::Approval(options),
            },
        );
        PermissionReply::Asked
    }

    pub(super) fn elicitation(&mut self, rpc: RpcId, params: &Value) -> PermissionReply {
        let call_id = str_field(params, "toolCallId");
        if !self.interaction_is_current(params, call_id) {
            return PermissionReply::Answer(elicitation::cancelled());
        }
        let Some(form) = Form::parse(params) else {
            return PermissionReply::Answer(elicitation::cancelled());
        };
        let questions = form.questions();
        self.ack();
        self.flush_pending_warning();
        self.ask_question(rpc, Ask::Form(form), call_id.map(str::to_owned), questions)
    }

    fn interaction_is_current(&mut self, params: &Value, call_id: Option<&str>) -> bool {
        let Some(turn) = self.turn.as_ref().filter(|turn| !turn.cancelled) else {
            return false;
        };
        if str_field(params, "sessionId") != self.session.as_deref() {
            return false;
        }
        call_id.is_none_or(|id| {
            tools::is_child_call_id(id, self.session.as_deref())
                || self
                    .tools
                    .entry(id.to_owned())
                    .or_insert_with(|| ToolCall::new(turn.seq))
                    .turn
                    == turn.seq
        })
    }

    fn ask_question(
        &mut self,
        rpc: RpcId,
        ask: Ask,
        call_id: Option<String>,
        questions: Vec<UserQuestion>,
    ) -> PermissionReply {
        if self
            .waiting
            .values()
            .any(|waiting| matches!(waiting.ask, Ask::Question { .. } | Ask::Form(_)))
        {
            return PermissionReply::Answer(ask.cancelled());
        }
        self.end_message();
        self.end_reasoning();
        let request_id = self.next_request_id();
        self.event(HarnessEvent::QuestionAsked {
            request_id: RequestId(request_id.clone()),
            title: None,
            call_id: call_id.clone(),
            questions,
            auto_resolve_at: None,
        });
        self.waiting
            .insert(request_id, Waiting { rpc, call_id, ask });
        PermissionReply::Asked
    }

    fn next_request_id(&mut self) -> String {
        self.next_request += 1;
        format!("agy-{}-{}", self.process_tag, self.next_request)
    }

    fn waiting(&self, request_id: &RequestId) -> Result<&Waiting, HarnessError> {
        self.waiting
            .get(&request_id.0)
            .ok_or_else(|| HarnessError::Failed {
                message: format!(
                    "Antigravity has no open request {}; it may have ended",
                    request_id.0
                ),
            })
    }

    pub(super) fn validate_answer(
        &self,
        request_id: &RequestId,
        reply: &UserQuestionReply,
    ) -> Result<(), HarnessError> {
        self.waiting(request_id)?.ask.answer(reply).map(|_| ())
    }

    #[cfg(test)]
    pub(super) fn reply(
        &mut self,
        request_id: &RequestId,
        reply: &InteractionReply,
    ) -> Result<(RpcId, Value), HarnessError> {
        let out = self.reply_interaction(request_id, reply)?;
        Ok((out.rpc, out.answer))
    }

    pub(super) fn reply_interaction(
        &mut self,
        request_id: &RequestId,
        reply: &InteractionReply,
    ) -> Result<Reply, HarnessError> {
        let waiting = self.waiting(request_id)?;
        let (answer, event, approval) = match (&waiting.ask, reply) {
            (Ask::Approval(options), InteractionReply::Approval(decision)) => {
                let allow = matches!(decision, PermissionDecision::Allow);
                let (answer, decision) = match acp::choose(options, allow) {
                    Some(option) if allow => (acp::selected(&option.id), ApprovalDecision::Allow),
                    Some(option) => (acp::selected(&option.id), ApprovalDecision::Deny),
                    None if allow => (acp::cancelled_outcome(), ApprovalDecision::Cancelled),
                    None => (acp::cancelled_outcome(), ApprovalDecision::Deny),
                };
                let event = HarnessEvent::ApprovalResolved {
                    request_id: request_id.clone(),
                    decision,
                };
                let allowed = matches!(decision, ApprovalDecision::Allow);
                (
                    answer,
                    event,
                    waiting.call_id.clone().map(|id| (id, allowed)),
                )
            }
            (ask, InteractionReply::Answer(reply)) => {
                let (answer, decision) = ask.answer(reply)?;
                let event = HarnessEvent::QuestionResolved {
                    request_id: request_id.clone(),
                    decision,
                };
                (answer, event, None)
            }
            (Ask::Question { .. } | Ask::Form(_), InteractionReply::Approval(_)) => {
                return Err(HarnessError::Failed {
                    message: format!(
                        "Antigravity's request {} is a question; answer it with one of its choices",
                        request_id.0
                    ),
                });
            }
        };
        let waiting = self
            .waiting
            .remove(&request_id.0)
            .expect("the request was found above");
        self.event(event);
        Ok(Reply {
            rpc: waiting.rpc,
            answer,
            approval,
        })
    }

    pub(super) fn cancel(&mut self, now: Instant) -> Vec<(RpcId, Value)> {
        if let Some(turn) = self.turn.as_mut() {
            if !turn.cancelled {
                self.stop_deadline = Some((turn.seq, now + STOP_TIMEOUT));
            }
            turn.cancelled = true;
        }
        self.withdraw_requests()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.stop_deadline.map(|(_, at)| at)
    }

    pub(super) fn tick(&mut self, now: Instant) -> Option<HarnessError> {
        let (seq, at) = self.stop_deadline?;
        if at > now {
            return None;
        }
        self.stop_deadline = None;
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.seq == seq)
            .then_some(HarnessError::TimedOut {
                what: NO_STOP_REPLY,
                after: STOP_TIMEOUT,
            })
    }

    pub(super) fn stop_if_mode_unenforced(&mut self, now: Instant) -> Option<Vec<(RpcId, Value)>> {
        let running = self.turn.as_ref().is_some_and(|turn| !turn.cancelled);
        if !running
            || acp::mode_plan(self.config.mode.as_ref(), self.runtime_mode) == acp::ModePlan::Keep
        {
            return None;
        }
        let mode = self
            .config
            .mode
            .as_ref()
            .map_or_else(|| "none".to_owned(), |mode| mode.current.clone());
        self.event(HarnessEvent::Error {
            message: format!(
                "Antigravity switched to mode {mode:?}, which doesn't ask before acting, so Minicode stopped the turn."
            ),
            continues: true,
            auth_required: false,
            unavailable: None,
        });
        Some(self.cancel(now))
    }

    fn withdraw_requests(&mut self) -> Vec<(RpcId, Value)> {
        let waiting = std::mem::take(&mut self.waiting);
        waiting
            .into_iter()
            .map(|(request_id, waiting)| {
                let request_id = RequestId(request_id);
                self.event(match waiting.ask {
                    Ask::Approval(_) => HarnessEvent::ApprovalResolved {
                        request_id,
                        decision: ApprovalDecision::Cancelled,
                    },
                    Ask::Question { .. } | Ask::Form(_) => HarnessEvent::QuestionResolved {
                        request_id,
                        decision: QuestionDecision::Cancelled,
                    },
                });
                (waiting.rpc, waiting.ask.cancelled())
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn prompt_done(
        &mut self,
        seq: u64,
        result: Result<Value, RpcError>,
        now: i64,
    ) -> Vec<(RpcId, Value)> {
        self.finish_prompt(seq, None, result, now)
    }

    pub(super) fn prompt_done_rpc(
        &mut self,
        seq: u64,
        rpc: u64,
        result: Result<Value, RpcError>,
        now: i64,
    ) -> Vec<(RpcId, Value)> {
        self.finish_prompt(seq, Some(rpc), result, now)
    }

    fn finish_prompt(
        &mut self,
        seq: u64,
        rpc: Option<u64>,
        result: Result<Value, RpcError>,
        now: i64,
    ) -> Vec<(RpcId, Value)> {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.seq == seq) else {
            return Vec::new();
        };
        let was_steer = if let Some(rpc) = rpc {
            let Some(index) = turn.prompts.iter().position(|prompt| prompt.rpc == rpc) else {
                return Vec::new();
            };
            turn.prompts.remove(index).run_id.is_none()
        } else {
            turn.prompts.clear();
            false
        };
        let remaining = !turn.prompts.is_empty();
        let (acked, cancelled, lost_model) = (turn.acked, turn.cancelled, turn.lost_model);
        let pending_warning = turn.pending_warning.take();
        let metrics = result.as_ref().ok().and_then(|value| turn.usage.add(value));
        if remaining {
            if let Some(metrics) = metrics {
                self.ack();
                self.event(HarnessEvent::TurnMetrics(metrics));
            }
            if !cancelled {
                match result {
                    Ok(_) => {
                        if let Some(warning) = pending_warning {
                            let cause = if quota::executor_warning(&warning.raw)
                                && acp::names_lost_model(&warning.body)
                            {
                                self.lost_model();
                                lost_model_error()
                            } else {
                                terminal_warning_error(&warning.body)
                            };
                            self.event(continuing_error(cause));
                        }
                    }
                    Err(RpcError::Remote {
                        code,
                        message,
                        data,
                        ..
                    }) => {
                        let words = acp::error_words(&message, data.as_deref());
                        if quota::names_quota(&words) {
                            self.limited(quota::resets_at(&words, now));
                        } else if quota::names_capacity(&words) {
                            self.out_of_capacity();
                        } else if acp::names_lost_model(&words) {
                            self.lost_model();
                        } else if was_steer {
                            self.event(continuing_error(remote_failure(
                                code,
                                &message,
                                data.as_deref(),
                            )));
                        }
                    }
                    Err(_) => {}
                }
            }
            return Vec::new();
        }
        let outcome = match result {
            Ok(result) if str_field(&result, "stopReason") == Some("cancelled") => {
                TurnOutcome::Cancelled
            }
            Ok(_) if lost_model => TurnOutcome::failed_by(lost_model_error()),
            Ok(_) => match pending_warning {
                Some(warning) => {
                    if quota::executor_warning(&warning.raw) && acp::names_lost_model(&warning.body)
                    {
                        self.lost_model();
                        TurnOutcome::failed_by(lost_model_error())
                    } else {
                        let cause = terminal_warning_error(&warning.body);
                        if !acked && matches!(cause, HarnessError::ConversationLost { .. }) {
                            self.turn = None;
                            self.refused = Some((seq, cause));
                            return Vec::new();
                        }
                        TurnOutcome::failed_by(cause)
                    }
                }
                None => TurnOutcome::Completed,
            },
            Err(_) if cancelled => TurnOutcome::Cancelled,
            Err(RpcError::Remote {
                code,
                message,
                data,
                ..
            }) => {
                let words = acp::error_words(&message, data.as_deref());
                let quota = quota::names_quota(&words);
                let capacity = quota::names_capacity(&words);
                let cause = if acp::names_lost_model(&words) {
                    self.lost_model();
                    lost_model_error()
                } else {
                    remote_failure_with_warning(code, &message, data.as_deref(), pending_warning)
                };
                if !acked && !quota && !capacity {
                    self.turn = None;
                    self.refused = Some((seq, cause));
                    return Vec::new();
                }
                if quota {
                    self.ack();
                    self.limited(quota::resets_at(&words, now));
                    TurnOutcome::Failed {
                        message,
                        auth_required: false,
                        unavailable: Some(FallbackReason::UsageLimit),
                    }
                } else if capacity {
                    self.ack();
                    TurnOutcome::Failed {
                        message: format!("{OUT_OF_CAPACITY} agy said: {message}"),
                        auth_required: false,
                        unavailable: Some(FallbackReason::Overloaded),
                    }
                } else {
                    TurnOutcome::failed_by(cause)
                }
            }
            Err(_) => return Vec::new(),
        };
        self.ack();
        if let Some(metrics) = metrics {
            self.event(HarnessEvent::TurnMetrics(metrics));
        }
        let outcome = self.compaction_outcome(outcome);
        self.close_turn(outcome)
    }

    pub(super) fn exited(&mut self, outcome: TurnOutcome) {
        if self.turn.as_ref().is_some_and(|turn| !turn.acked) {
            self.turn = None;
            self.waiting.clear();
            return;
        }
        if self.turn.is_some() {
            let _ = self.close_turn(outcome);
        }
    }

    fn close_turn(&mut self, outcome: TurnOutcome) -> Vec<(RpcId, Value)> {
        let Some(seq) = self.turn.as_ref().map(|turn| turn.seq) else {
            return Vec::new();
        };
        let answers = self.withdraw_requests();
        self.end_message();
        self.end_reasoning();
        self.settle_open_tools(seq, &outcome);
        self.stop_deadline = None;
        self.turn = None;
        self.outbox.push(HarnessSignal::TurnSettled { outcome });
        self.report_idle();
        answers
    }
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "subagent_tests.rs"]
mod subagent_tests;

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tool_tests;

#[cfg(test)]
#[path = "error_tests.rs"]
mod error_tests;
