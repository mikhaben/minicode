use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::Value;
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::api::{
    PromptBody, Reconciliation, RevertOutcome, STEER_ID_PREFIX, describe, is_definite,
    is_not_found, is_unsupported, session_directory, session_id,
};
use super::catalog::{Windows, chosen_variant};
use super::events::{Ending, Out, Pending, Settings, Stream, TurnKind};
use super::protocol::{ModelSlug, prompt_parts};
use super::questions::v2_answers;
use super::server::{self, SERVER_START_TIMEOUT};
use super::v2::V2;
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, EditGateSlot, ExitReceipt, FreshReason, HarnessError,
    HarnessEvent, HarnessSession, HarnessSignal, InputWrite, InteractionReply, NativeAction,
    NativeAdmission, NativeAgentControl, NativeAgentOperation, NativeRefusal, OpenRequest,
    OpenedSession, PermissionDecision, ResumeRef, SIGNAL_CHANNEL_CAPACITY, SessionControl,
    SteerInput, SteerOutcome, TurnConfig, TurnInput, UserQuestionReply, apply_grant_env,
    is_auth_failure,
};
use minicode_harness::shared::driver::{self, Codec, Driven, Outlet, sleep_until};
use minicode_harness::shared::http_sse::{HttpError, SseStream};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, LineReader};
use minicode_harness::shared::output_tail::{Tail, exit_detail};
use minicode_harness::shared::sse::SseEvent;
use minicode_platform::process::ExitInfo;
use minicode_protocol::sessions::RequestId;

pub(crate) const RECONNECT_DELAY: Duration = Duration::from_millis(250);

pub(crate) const SSE_RECONNECTS: u32 = 40;

const RECOVERY_ATTEMPTS: u32 = 3;

const RECOVERY_BUDGET: Duration = Duration::from_secs(30);

const STREAM_ENDED: &str = "OpenCode event stream ended unexpectedly.";

const MODEL_REQUIRED: &str =
    "OpenCode models use provider/model ids. Wait for the catalog to load, then pick a model.";

const ROUTE_FAILED: &str = "Could not route OpenCode event";

const NOT_RUNNING: &str = "OpenCode is not running";
const BUSY: &str = "OpenCode is already running a turn";

pub(crate) fn settings(config: &TurnConfig) -> Result<Settings, String> {
    let model = config
        .model
        .as_deref()
        .and_then(ModelSlug::parse)
        .ok_or_else(|| MODEL_REQUIRED.to_owned())?;
    let chosen = config
        .model_settings
        .get("agent")
        .map(|agent| agent.trim())
        .filter(|agent| !agent.is_empty());
    let agent = chosen.unwrap_or("build");
    Ok(Settings {
        model,
        agent: agent.to_owned(),
        variant: chosen_variant(config.model_settings.get("variant").map(String::as_str)),
        mode: config.runtime_mode,
    })
}

struct Ready {
    session: String,
    continuity: Continuity,
    notice: Option<String>,
    stream: SseStream,
}

struct Shared {
    core: Mutex<Core>,
    client: V2,
    input_gate: AsyncMutex<()>,
    session: String,
    wake: Notify,
    stop: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    lookups: mpsc::UnboundedSender<Resolved>,
    edits: EditGateSlot,
    _checkpoints: Option<super::gates::CheckpointPlugin>,
}

struct Core {
    objectives: minicode_harness::shared::objectives::Objectives,
    stream: Stream,
    queue: VecDeque<HarnessSignal>,
    exited: bool,
    resync_on_accept: Option<u64>,
    revision: u64,
    resync_id: u64,
    pending_lookups: usize,
    recovered: bool,
}

struct ResyncPoint {
    seq: Option<u64>,
    revision: u64,
    id: u64,
    steers: Vec<String>,
    start: Option<String>,
    full: bool,
    waiting: Vec<String>,
    agents: Vec<String>,
}

enum Resolved {
    Found {
        seq: Option<u64>,
        parents: Vec<(String, Option<String>)>,
        frame: Value,
    },
    Failed {
        seq: Option<u64>,
        message: String,
    },
}

impl Shared {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn act<R>(self: &Arc<Self>, f: impl FnOnce(&mut Stream, &mut Out) -> R) -> R {
        let mut out = Out::default();
        let result = {
            let mut core = self.core();
            let result = f(&mut core.stream, &mut out);
            core.revision += 1;
            if !out.lookups.is_empty() {
                core.pending_lookups += out.lookups.len();
                out.signals.push(core.stream.execution_snapshot(false));
            }
            if !core.exited {
                core.queue.extend(out.signals.drain(..));
            }
            result
        };
        self.wake.notify_one();
        self.effects(out);
        result
    }

    fn begin(&self, kind: TurnKind, settings: Settings) -> Result<u64, String> {
        let mut core = self.core();
        if core.exited || self.stop.is_cancelled() {
            return Err(NOT_RUNNING.into());
        }
        if core.stream.busy() {
            return Err(BUSY.into());
        }
        core.revision += 1;
        Ok(core.stream.begin(kind, settings))
    }

    fn accepted(self: &Arc<Self>, seq: u64, prompt: Option<String>) -> Admission {
        self.core().stream.prompt_named(seq, prompt);
        if self.act(|stream, out| stream.accept(seq, Instant::now(), out)) {
            let resync = self
                .core()
                .resync_on_accept
                .take_if(|pending| *pending == seq)
                .is_some();
            if resync {
                self.resync();
            }
            return Admission::Accepted;
        }
        Admission::Unknown {
            reason: "OpenCode stopped while the prompt was sent".into(),
        }
    }

    fn unadmitted(&self, seq: u64, reason: String, definite: bool) -> Admission {
        self.core().stream.refuse(seq);
        self.stop.cancel();
        if definite {
            Admission::rejected(reason)
        } else {
            Admission::Unknown { reason }
        }
    }

    fn route_failed(self: &Arc<Self>, seq: Option<u64>, message: &str) {
        let Some(seq) = seq else {
            return;
        };
        let message = format!("{ROUTE_FAILED}: {message}");
        self.act(|stream, out| stream.end_seq(seq, Ending::Failed(message), out));
    }

    fn reply_failed(self: &Arc<Self>, error: &HttpError) -> HarnessError {
        let message = describe(error);
        let seq = self.core().stream.current();
        self.route_failed(seq, &message);
        HarnessError::Protocol { message }
    }

    fn on_event(self: &Arc<Self>, event: &SseEvent) {
        let Ok(frame) = serde_json::from_str::<Value>(&event.data) else {
            tracing::warn!(
                event = "harness.frame_not_json",
                subsystem = "opencode",
                outcome = "skipped",
                error_kind = "line.not_json",
                bytes = event.data.len() as u64,
            );
            return;
        };
        let frames = self.client.normalize(frame);
        self.act(|stream, out| {
            for frame in &frames {
                stream.frame(frame, out);
            }
        });
    }

    fn resync(self: &Arc<Self>) {
        let point = {
            let mut core = self.core();
            let seq = core.stream.current();
            match seq {
                Some(_) if !core.stream.resync_ready() => {
                    core.resync_on_accept = seq;
                    return;
                }
                None if core.recovered => return,
                _ => {}
            }
            core.resync_id += 1;
            ResyncPoint {
                seq,
                revision: core.revision,
                id: core.resync_id,
                steers: core.stream.pending_steers(),
                start: core.stream.prompt(),
                full: !core.recovered,
                waiting: core.stream.waiting_requests(),
                agents: core.stream.background_agents(),
            }
        };
        let shared = self.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                () = shared.stop.cancelled() => return,
                result = shared.recover(&point) => result,
            };
            if shared.resynced(&point, result) {
                shared.resync();
            }
        });
    }

    async fn recover(&self, point: &ResyncPoint) -> Result<Reconciliation, HttpError> {
        match tokio::time::timeout(RECOVERY_BUDGET, self.recovery_reads(point)).await {
            Ok(result) => result,
            Err(_) => {
                let ms = RECOVERY_BUDGET.as_millis();
                Err(HttpError::Io(format!(
                    "OpenCode's recovery reads didn't finish: opencode_recovery_ms={ms}, asked for {ms}"
                )))
            }
        }
    }

    async fn recovery_reads(&self, point: &ResyncPoint) -> Result<Reconciliation, HttpError> {
        let mut failures = 0;
        let api = &self.client;
        let mut found = if point.steers.is_empty() {
            self.retrying(&mut failures, || {
                api.reconcile(&self.session, &point.steers)
            })
            .await?
        } else {
            api.reconcile(&self.session, &point.steers).await?
        };
        let idle = found.status.get("type").and_then(Value::as_str) == Some("idle");
        if !point.full && !idle {
            return Ok(found);
        }
        let (descendants, placed) = self
            .retrying(&mut failures, || self.descendants(&found.active))
            .await?;
        found.active = descendants;
        let start = point.start.as_deref();
        found.recovery = self
            .retrying(&mut failures, || {
                api.recover(&self.session, start, &found.active)
            })
            .await?;
        found.recovery.complete &= placed;
        Ok(found)
    }

    async fn retrying<T, F: Future<Output = Result<T, HttpError>>>(
        &self,
        failures: &mut u32,
        read: impl Fn() -> F,
    ) -> Result<T, HttpError> {
        loop {
            let error = match read().await {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            *failures += 1;
            tracing::warn!(
                event = "harness.status_resync_failed",
                subsystem = "opencode",
                outcome = "retrying",
            );
            if *failures >= RECOVERY_ATTEMPTS {
                return Err(HttpError::Io(format!(
                    "{}: opencode_recovery_attempts={RECOVERY_ATTEMPTS}, asked for {}",
                    describe(&error),
                    RECOVERY_ATTEMPTS + 1
                )));
            }
            tokio::time::sleep(RECONNECT_DELAY).await;
        }
    }

    async fn descendants(&self, active: &[String]) -> Result<(Vec<String>, bool), HttpError> {
        let mut placed = true;
        for session in active {
            if self.core().stream.knows(session) {
                continue;
            }
            match self.ancestors(session.clone()).await {
                Ok(parents) => self.core().stream.record_parents(parents),
                Err(error) if is_unsupported(&error) => placed = false,
                Err(error) => return Err(error),
            }
        }
        let core = self.core();
        let descendants = active
            .iter()
            .filter(|session| core.stream.maybe_descendant(session))
            .cloned()
            .collect();
        Ok((descendants, placed))
    }

    fn resynced(
        self: &Arc<Self>,
        point: &ResyncPoint,
        result: Result<Reconciliation, HttpError>,
    ) -> bool {
        let mut out = Out::default();
        let again = {
            let mut core = self.core();
            if core.exited || self.stop.is_cancelled() || core.resync_id != point.id {
                return false;
            }
            let current = core.stream.current();
            if current != point.seq {
                return !core.recovered && (point.seq.is_none() || current.is_none());
            }
            let again = core.revision != point.revision;
            match result {
                Ok(mut found) => {
                    self.apply_recovery(&mut core, point, &mut found, &mut out);
                    if !again && let Some(seq) = point.seq {
                        self.apply_status(&mut core, seq, point, found, &mut out);
                    }
                }
                Err(_) if again && !point.steers.is_empty() => {}
                Err(error) => {
                    tracing::warn!(
                        event = "harness.status_resync_failed",
                        subsystem = "opencode",
                        outcome = "gave up",
                    );
                    if let Some(seq) = point.seq {
                        let doing = if point.steers.is_empty() {
                            "recover OpenCode's state after its event stream dropped"
                        } else {
                            "reconcile OpenCode input"
                        };
                        out.abort = true;
                        core.stream.end_seq(
                            seq,
                            Ending::Failed(format!("Could not {doing}: {}", describe(&error))),
                            &mut out,
                        );
                    }
                }
            }
            core.revision += 1;
            if !out.lookups.is_empty() {
                core.pending_lookups += out.lookups.len();
                out.signals.push(core.stream.execution_snapshot(false));
            }
            core.queue.extend(out.signals.drain(..));
            again
        };
        self.wake.notify_one();
        self.effects(out);
        again
    }

    fn apply_recovery(
        &self,
        core: &mut Core,
        point: &ResyncPoint,
        found: &mut Reconciliation,
        out: &mut Out,
    ) {
        for frame in std::mem::take(&mut found.recovery.frames) {
            for mapped in self.client.normalize_recovered(frame) {
                core.stream.frame(&mapped, out);
            }
        }
        core.recovered = true;
        if found.recovery.complete {
            core.stream
                .withdraw_unlisted(&point.waiting, &found.recovery.listed, out);
            core.stream.settle_lost(&point.agents, &found.active, out);
            core.stream.execution_recovered(&found.active, out);
        }
    }

    fn apply_status(
        &self,
        core: &mut Core,
        seq: u64,
        point: &ResyncPoint,
        found: Reconciliation,
        out: &mut Out,
    ) {
        let idle = found.status.get("type").and_then(Value::as_str) == Some("idle");
        let unmarked = found.recovery.unmarked.filter(|_| found.recovery.complete);
        let outcome = found.recovery.outcome.or(unmarked).filter(|_| idle);
        let status = if outcome.is_some() {
            serde_json::json!({"type": "running"})
        } else {
            found.status
        };
        if point.steers.is_empty() {
            core.stream.resync(seq, status, out);
        } else {
            core.stream.reconcile(seq, &found.delivered, status, out);
        }
        for frame in outcome.into_iter().flat_map(|o| self.client.normalize(o)) {
            core.stream.frame(&frame, out);
        }
    }

    fn steer_answered(self: &Arc<Self>, seq: u64, id: &str) {
        self.act(|stream, _| stream.steer_answered(seq, id));
        let resync = self
            .core()
            .resync_on_accept
            .take_if(|pending| *pending == seq)
            .is_some();
        if resync {
            self.resync();
        }
    }

    fn effects(self: &Arc<Self>, out: Out) {
        let seq = self.core().stream.current();
        for (request, reply) in out.replies {
            let shared = self.clone();
            tokio::spawn(async move {
                if let Err(error) = shared.client.reply_permission(&request, reply).await {
                    shared.route_failed(seq, &describe(&error));
                }
            });
        }
        for request in out.declined {
            let shared = self.clone();
            tokio::spawn(async move {
                if let Err(error) = shared.client.reject_question(&request).await {
                    shared.route_failed(seq, &describe(&error));
                }
            });
        }
        for (session, frame) in out.lookups {
            let shared = self.clone();
            tokio::spawn(async move {
                let resolved = shared.lookup(session, frame, seq).await;
                let _ = shared.lookups.send(resolved);
            });
        }
        if out.abort || !out.withdrawn.is_empty() {
            let (abort, withdrawn) = (out.abort, out.withdrawn);
            let shared = self.clone();
            tokio::spawn(async move {
                shared.withdraw(&withdrawn).await;
                if abort {
                    let _ = shared.client.abort(&shared.session).await;
                    shared.stop.cancel();
                }
            });
        }
    }

    async fn withdraw(&self, steers: &[String]) {
        for steer in steers {
            if self.client.withdraw(&self.session, steer).await.is_err() {
                tracing::warn!(
                    event = "harness.steer_withdraw_unconfirmed",
                    subsystem = "opencode",
                    outcome = "unconfirmed; OpenCode may deliver the steer with the next prompt",
                );
            }
        }
    }

    async fn lookup(&self, session: String, frame: Value, seq: Option<u64>) -> Resolved {
        match self.ancestors(session).await {
            Ok(parents) => Resolved::Found {
                seq,
                parents,
                frame,
            },
            Err(error) => Resolved::Failed {
                seq,
                message: describe(&error),
            },
        }
    }

    async fn ancestors(
        &self,
        mut session: String,
    ) -> Result<Vec<(String, Option<String>)>, HttpError> {
        let mut parents = Vec::new();
        loop {
            let info = self.client.get_session(&session).await?;
            let parent = info
                .get("parentID")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
                .map(str::to_owned);
            parents.push((session.clone(), parent.clone()));
            match parent {
                Some(parent)
                    if !self.core().stream.knows(&parent)
                        && !parents.iter().any(|(known, _)| *known == parent) =>
                {
                    session = parent;
                }
                _ => return Ok(parents),
            }
        }
    }

    fn resolved(self: &Arc<Self>, resolved: Resolved) {
        self.resolve_frame(resolved);
        let mut core = self.core();
        core.pending_lookups = core.pending_lookups.saturating_sub(1);
        if !core.exited {
            let signal = core.stream.execution_snapshot(core.pending_lookups == 0);
            core.queue.push_back(signal);
        }
        drop(core);
        self.wake.notify_one();
    }

    fn resolve_frame(self: &Arc<Self>, resolved: Resolved) {
        match resolved {
            Resolved::Found {
                seq,
                parents,
                frame,
            } => {
                let current = self.core().stream.current();
                if current.is_some() && current != seq {
                    return;
                }
                self.act(|stream, out| {
                    stream.record_parents(parents);
                    stream.frame(&frame, out);
                });
            }
            Resolved::Failed { seq, message } => {
                self.act(|stream, out| stream.execution_disconnected(out));
                self.route_failed(seq, &message);
            }
        }
    }

    async fn compact(self: &Arc<Self>, config: &TurnConfig, idle: bool) -> Admission {
        let settings = match settings(config) {
            Ok(settings) => settings,
            Err(reason) => return Admission::rejected(reason),
        };
        let model = settings.model.clone();
        let begun = if idle {
            let mut core = self.core();
            if core.exited || core.pending_lookups != 0 || !core.stream.idle_compaction_ready() {
                Err("OpenCode execution is not quiescent".to_owned())
            } else {
                Ok(core.stream.begin(TurnKind::Compact, settings))
            }
        } else {
            self.begin(TurnKind::Compact, settings)
        };
        let seq = match begun {
            Ok(seq) => seq,
            Err(reason) => return Admission::rejected(reason),
        };
        match self.client.summarize(&self.session, &model).await {
            Ok(()) => self.accepted(seq, None),
            Err(error) => self.unadmitted(seq, describe(&error), is_definite(&error)),
        }
    }
}

pub(crate) struct OpenCodeSession {
    shared: Arc<Shared>,
    _stop_on_drop: DropGuard,
}

#[async_trait]
impl NativeAgentControl for OpenCodeSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        if op.action != NativeAction::Stop {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "OpenCode offers no direct input to this subagent".into(),
            };
        }
        let shared = &self.shared;
        if !shared.client.native_stop_supported() {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "this OpenCode version has no qualified subagent Stop".into(),
            };
        }
        {
            let mut core = shared.core();
            let taken = if core.exited || shared.stop.is_cancelled() {
                Err(NativeRefusal::Unavailable)
            } else {
                core.stream.stop_native(&op.agent_key, &op.execution_key)
            };
            if let Err(reason) = taken {
                let message = match reason {
                    NativeRefusal::Stale => "the subagent no longer runs that task",
                    _ => "OpenCode no longer runs that subagent",
                };
                return NativeAdmission::Refused {
                    reason,
                    message: message.into(),
                };
            }
        }
        match shared.client.abort(&op.agent_key).await {
            Ok(true) => NativeAdmission::Accepted,
            Ok(false) => {
                shared.core().stream.stop_refused(&op.execution_key);
                NativeAdmission::Refused {
                    reason: NativeRefusal::Stale,
                    message: "OpenCode reported no active execution to interrupt.".into(),
                }
            }
            Err(error) if is_definite(&error) => {
                shared.core().stream.stop_refused(&op.execution_key);
                NativeAdmission::Refused {
                    reason: NativeRefusal::Unavailable,
                    message: format!("OpenCode didn't take the Stop: {}", describe(&error)),
                }
            }
            Err(error) => NativeAdmission::Uncertain {
                message: format!("OpenCode didn't answer the Stop: {}", describe(&error)),
            },
        }
    }
}

#[async_trait]
impl HarnessSession for OpenCodeSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        let shared = &self.shared;
        let _gate = shared.input_gate.lock().await;
        let settings = match settings(&input.config) {
            Ok(settings) => settings,
            Err(reason) => return Admission::rejected(reason),
        };
        let parts = match prompt_parts(&input.text, &input.attachments) {
            Ok(parts) => parts,
            Err(error) => return Admission::rejected_by(error),
        };
        if parts.is_empty() {
            return Admission::rejected("the prompt is empty");
        }
        let body = PromptBody {
            session: shared.session.clone(),
            model: settings.model.clone(),
            agent: Some(settings.agent.clone()),
            variant: settings.variant.clone(),
            parts,
        };
        let (mode, agent) = (settings.mode, settings.agent.clone());
        let seq = match shared.begin(TurnKind::Prompt, settings) {
            Ok(seq) => seq,
            Err(reason) => return Admission::rejected(reason),
        };
        let api = &shared.client;
        if let Err(error) = api.set_policy(&shared.session, mode, &agent).await {
            let reason = format!(
                "OpenCode didn't take the access policy: {}",
                describe(&error)
            );
            return shared.unadmitted(seq, reason, true);
        }
        let delivery = shared
            .core()
            .objectives
            .change(&input.text, input.objectives.as_deref());
        let objectives = delivery.as_ref().map(|_| input.objectives.as_deref());
        match api
            .prompt(body, input.instructions.as_deref(), objectives)
            .await
        {
            Ok(prompt) => {
                if let Some(delivery) = delivery {
                    let mut core = shared.core();
                    let signal = core.objectives.accepted(delivery);
                    core.queue.push_back(signal);
                    shared.wake.notify_one();
                }
                shared.accepted(seq, prompt)
            }
            Err(error) => shared.unadmitted(seq, describe(&error), is_definite(&error)),
        }
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        let shared = &self.shared;
        let _gate = shared.input_gate.lock().await;
        let parts = prompt_parts(&input.text, &input.attachments)?;
        if parts.is_empty() {
            return Ok(Admission::rejected("the steer is empty"));
        }
        let inbox_id = format!("{STEER_ID_PREFIX}{}", uuid::Uuid::new_v4());
        let running = {
            let mut core = shared.core();
            if core.exited || shared.stop.is_cancelled() {
                return Ok(Admission::rejected(NOT_RUNNING));
            }
            core.revision += 1;
            core.stream.begin_steer(inbox_id.clone())
        };
        let Some((seq, settings)) = running else {
            return Ok(Admission::rejected("no running turn to steer"));
        };
        let body = PromptBody {
            session: shared.session.clone(),
            model: settings.model,
            agent: Some(settings.agent),
            variant: settings.variant,
            parts,
        };
        let outcome = match shared.client.steer(body, &inbox_id).await {
            Ok(()) => Admission::Accepted,
            Err(error) if is_definite(&error) => {
                shared.act(|stream, out| stream.refuse_steer(seq, &inbox_id, out));
                Admission::rejected(describe(&error))
            }
            Err(error) => Admission::Unknown {
                reason: describe(&error),
            },
        };
        shared.steer_answered(seq, &inbox_id);
        Ok(outcome)
    }

    async fn safe_input(&self, id: String, input: SteerInput) -> InputWrite {
        let shared = &self.shared;
        let _gate = shared.input_gate.lock().await;
        if !shared.client.safe_input_supported() {
            return InputWrite::Refused {
                reason: "this OpenCode version has no qualified safe-input contract".into(),
            };
        }
        let parts = match prompt_parts(&input.text, &input.attachments) {
            Ok(parts) => parts,
            Err(error) => {
                return InputWrite::Refused {
                    reason: error.to_string(),
                };
            }
        };
        if parts.is_empty() {
            return InputWrite::Refused {
                reason: "the input is empty".into(),
            };
        }
        let native_id = format!("{STEER_ID_PREFIX}{id}");
        let running = {
            let mut core = shared.core();
            if core.exited || shared.stop.is_cancelled() {
                return InputWrite::Refused {
                    reason: NOT_RUNNING.into(),
                };
            }
            core.revision += 1;
            core.stream.begin_input(native_id.clone(), id)
        };
        let Some((seq, settings)) = running else {
            return InputWrite::Refused {
                reason: "no running turn to receive input".into(),
            };
        };
        let body = PromptBody {
            session: shared.session.clone(),
            model: settings.model,
            agent: Some(settings.agent),
            variant: settings.variant,
            parts,
        };
        let outcome = match shared.client.admit_input(body, &native_id).await {
            Ok(()) => {
                shared.act(|stream, out| stream.input_admitted(&native_id, out));
                InputWrite::Written
            }
            Err(error) => InputWrite::Unknown {
                reason: describe(&error),
            },
        };
        shared.steer_answered(seq, &native_id);
        if matches!(outcome, InputWrite::Unknown { .. }) {
            shared.resync();
        }
        outcome
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        Some(self)
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        let shared = &self.shared;
        let _gate = shared.input_gate.lock().await;
        let children = {
            let mut core = shared.core();
            super::background::between_turns(core.exited, &mut core.stream)?
        };
        if let Some(children) = children {
            return super::background::stop(&shared.client, children).await;
        }
        let (waiting, withdrawn) = shared.act(|stream, out| {
            let waiting = stream.refuse_waiting(out);
            stream.end(Ending::Cancelled, out);
            (waiting, std::mem::take(&mut out.withdrawn))
        });
        let api = &shared.client;
        for (request, pending) in waiting {
            let _ = match pending {
                Pending::Approval => api.reply_permission(&request, "cancel").await,
                Pending::Question(..) => api.reject_question(&request).await,
            };
        }
        shared.withdraw(&withdrawn).await;
        let _ = api.abort(&shared.session).await;
        shared.stop.cancel();
        Ok(())
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        let shared = &self.shared;
        if shared.core().exited {
            return Err(HarnessError::Closed);
        }
        let protocol = |message: String| HarnessError::Protocol { message };
        let api = &shared.client;
        let sent = match reply {
            InteractionReply::Approval(decision) => {
                let allow = matches!(decision, PermissionDecision::Allow);
                let reply = shared
                    .act(|stream, out| stream.resolve_approval(&request.0, allow, out))
                    .map_err(protocol)?;
                if allow
                    && let Some(edits) = &shared.edits
                    && let Some(call) = api.permission_call(&request.0)
                {
                    edits.granted(&call).await;
                }
                api.reply_permission(&request.0, reply).await
            }
            InteractionReply::Answer(answer) => {
                let asked = shared
                    .act(|stream, out| stream.resolve_question(&request.0, &answer, out))
                    .map_err(protocol)?;
                match &answer {
                    UserQuestionReply::Skipped => api.reject_question(&request.0).await,
                    UserQuestionReply::Answered { answers, custom } => {
                        let answers = v2_answers(&asked, answers, custom);
                        api.reply_question(&request.0, answers).await
                    }
                }
            }
        };
        sent.map_err(|error| shared.reply_failed(&error))
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        match op {
            SessionControl::Compact { config, .. } => Ok(ControlOutcome::Compaction(
                self.shared.compact(&config, false).await,
            )),
            SessionControl::IdleCompact { config, .. } => Ok(ControlOutcome::Compaction(
                self.shared.compact(&config, true).await,
            )),
            SessionControl::Rewind { .. } => self.rewind().await,
            op @ SessionControl::KeepQuestionOpen { .. } => Err(HarnessError::Unsupported {
                operation: op.name(),
            }),
        }
    }

    async fn close(&self) -> ExitReceipt {
        let shared = &self.shared;
        let _gate = shared.input_gate.lock().await;
        let inputs = shared.core().stream.pending_inputs();
        shared.withdraw(&inputs).await;
        let running = {
            let core = shared.core();
            !core.exited && core.stream.busy()
        };
        if running {
            let _ = shared.client.abort(&shared.session).await;
        }
        shared.stop.cancel();
        let mut exit = shared.exit.clone();
        let receipt = exit.wait_for(Option::is_some).await.ok().and_then(|e| *e);
        receipt.unwrap_or(ExitReceipt {
            code: None,
            signal: None,
        })
    }
}

impl OpenCodeSession {
    async fn rewind(&self) -> Result<ControlOutcome, HarnessError> {
        let shared = &self.shared;
        {
            let core = shared.core();
            if core.exited {
                return Err(HarnessError::Closed);
            }
            if core.stream.busy() {
                return Err(HarnessError::Protocol {
                    message: "Stop the current turn before editing the last message".into(),
                });
            }
        }
        let api = &shared.client;
        let protocol = |error: &HttpError| HarnessError::Protocol {
            message: describe(error),
        };
        let message = api
            .last_user_message(&shared.session)
            .await
            .map_err(|e| protocol(&e))?
            .ok_or_else(|| HarnessError::Protocol {
                message: "OpenCode did not expose the last user message".into(),
            })?;
        match api
            .revert(&shared.session, &message)
            .await
            .map_err(|e| protocol(&e))?
        {
            RevertOutcome::Done => Ok(ControlOutcome::Rewound { resume: None }),
            RevertOutcome::Uncertain { reason } => Ok(ControlOutcome::RewindUncertain { reason }),
        }
    }
}

mod codec;
use codec::*;

mod opening;
pub(crate) use opening::*;

#[cfg(test)]
mod tests;
