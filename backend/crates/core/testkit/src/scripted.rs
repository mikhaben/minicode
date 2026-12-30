use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use super::scenario::SCENARIO_ENV;
use minicode_harness::api::{
    Admission, BinarySpec, Capabilities, CatalogContext, Continuity, ControlOutcome, EditGateSlot,
    EditReceipt, ExitReceipt, FreshReason, GateCall, Harness, HarnessDescriptor, HarnessError,
    HarnessEvent, HarnessId, HarnessSession, HarnessSignal, InPlaceFields, InputWrite,
    InteractionReply, ModelCatalog, ModelRules, NativeAdmission, NativeAgentControl,
    NativeAgentOperation, NativeAgentPolicy, NativeCommand, NativeCommands, NativeRefusal,
    OpenRequest, OpenedSession, ParkReceipt, ResumeRef, SIGNAL_CHANNEL_CAPACITY, SessionControl,
    SteerInput, SteerOutcome, TextRunRequest, TextRunSignal, TextRunSpec, TextRunner, TurnConfig,
    TurnInput, TurnOutcome,
};
use minicode_kernel::lock;
use minicode_protocol::sessions::{NativeControlProfile, RequestId, RuntimeMode};

const SIGKILL: i32 = 9;

#[derive(Debug, Clone)]
#[allow(
    clippy::large_enum_variant,
    reason = "a test script holds a few dozen steps, and `Emit` stays unboxed so scripts read plainly"
)]
pub enum ScriptStep {
    Submit(Admission),
    Emit(HarnessSignal),
    Wait(Gate),
    EditBefore(GateCall),
    EditAfter {
        call_id: String,
        receipts: Vec<EditReceipt>,
    },
    Respond,
    Interrupt,
    Steer(SteerOutcome),
    Control(Result<ControlOutcome, HarnessError>),
    Native(NativeAdmission),
    SafeInput,
    SafeInputReply(InputWrite),
    SafeInputDelayed {
        gate: Gate,
        outcome: InputWrite,
    },
    SafeInputLifecycle {
        first: String,
        gate: Option<Gate>,
        then: Option<String>,
    },
    Flood,
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
    },
    LoseResume(FreshReason),
}

#[derive(Debug, Clone)]
#[allow(
    clippy::large_enum_variant,
    reason = "a test script holds a few steps, and `Emit` stays unboxed so scripts read plainly"
)]
pub enum TextStep {
    Emit(TextRunSignal),
    Wait(Gate),
    Linger,
    Return(Result<String, HarnessError>),
}

#[derive(Debug, Clone)]
#[allow(
    clippy::large_enum_variant,
    reason = "a test records a few dozen calls, and `Open` stays unboxed so tests match it plainly"
)]
pub enum Call {
    Open(OpenRequest),
    Submit {
        session: usize,
        input: TurnInput,
    },
    Steer {
        session: usize,
        input: SteerInput,
    },
    Interrupt {
        session: usize,
    },
    Respond {
        session: usize,
        request: RequestId,
        reply: InteractionReply,
    },
    Control {
        session: usize,
        op: SessionControl,
    },
    Native {
        session: usize,
        op: NativeAgentOperation,
    },
    SafeInput {
        session: usize,
        id: String,
        input: SteerInput,
    },
    Close {
        session: usize,
    },
    Park {
        session: usize,
    },
    TextRun(TextRunRequest),
}

#[derive(Debug, Clone, Default)]
pub struct Gate(CancellationToken);

impl Gate {
    pub fn release(&self) {
        self.0.cancel();
    }

    pub async fn released(&self) {
        self.0.cancelled().await;
    }
}

#[derive(Clone)]
pub struct ScriptedHarness {
    descriptor: HarnessDescriptor,
    script: Vec<ScriptStep>,
    scenarios: BTreeMap<String, Vec<ScriptStep>>,
    emits_exited: bool,
    text_script: Option<Vec<TextStep>>,
    park_ref: Option<(ResumeRef, bool)>,
    refuses_interrupts: bool,
    respond_error: Option<HarnessError>,
    safe_input: bool,
    open_error: Option<HarnessError>,
    idle_owner: minicode_harness::api::IdleCompactionOwner,
    maintenance_epoch: String,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    calls: Mutex<Vec<Call>>,
    open_gate: Mutex<Option<Gate>>,
    submit_gate: Mutex<Option<Gate>>,
    control_gate: Mutex<Option<Gate>>,
    park_gate: Mutex<Option<Gate>>,
    panic_submits: AtomicBool,
    queued: Mutex<VecDeque<Vec<ScriptStep>>>,
    queued_text: Mutex<VecDeque<Vec<TextStep>>>,
    opened: AtomicUsize,
    maintenance_generation: AtomicUsize,
}

impl State {
    fn record(&self, call: Call) {
        lock(&self.calls).push(call);
    }
}

fn set_gate(slot: &Mutex<Option<Gate>>) -> Gate {
    let gate = Gate(CancellationToken::new());
    *lock(slot) = Some(gate.clone());
    gate
}

async fn wait_gate(gate: Option<Gate>) {
    if let Some(gate) = gate {
        gate.0.cancelled().await;
    }
}

impl ScriptedHarness {
    pub fn new(script: Vec<ScriptStep>) -> Self {
        Self {
            descriptor: HarnessDescriptor {
                id: HarnessId::new("claude"),
                display_name: "Scripted".into(),
                binary: BinarySpec {
                    name: "scripted",
                    also: &[],
                    version_names_itself: false,
                    markers: &[],
                    package_names: &[],
                    help_markers: &[],
                },
                models: ModelRules::default(),
                account_provider: None,
                account_folder: None,
                login_place: None,
                capabilities: Capabilities {
                    steer: true,
                    compact: true,
                    access_modes: vec![
                        RuntimeMode::Supervised,
                        RuntimeMode::AutoAcceptEdits,
                        RuntimeMode::Auto,
                        RuntimeMode::FullAccess,
                    ],
                    rewind: true,
                    native_commands: true,
                    raw_slash_commands: false,
                    rewind_by_turn_id: false,
                    user_hooks: false,
                    builtin_subagents: false,
                },
                access_fallbacks: Vec::new(),
                in_place: InPlaceFields::default(),
                text_runs: None,
                update: None,
                native_agents: NativeAgentPolicy {
                    profiles: &[
                        NativeControlProfile::StopOnly,
                        NativeControlProfile::RunningSteer,
                        NativeControlProfile::DirectConversation,
                    ],
                    reporter: minicode_protocol::sessions::NativeReporter::Harness,
                },
            },
            script,
            scenarios: BTreeMap::new(),
            emits_exited: true,
            text_script: None,
            park_ref: None,
            refuses_interrupts: false,
            respond_error: None,
            safe_input: false,
            open_error: None,
            idle_owner: minicode_harness::api::IdleCompactionOwner::Host,
            maintenance_epoch: minicode_kernel::SessionId::new().0,
            state: Arc::default(),
        }
    }

    pub fn maintenance_stamp(&self) -> String {
        format!(
            "{}:{}",
            self.maintenance_epoch,
            self.state.maintenance_generation.load(Ordering::SeqCst)
        )
    }

    pub fn change_maintenance_provenance(&self) {
        self.state
            .maintenance_generation
            .fetch_add(1, Ordering::SeqCst);
    }

    pub fn with_idle_compaction_owner(
        mut self,
        owner: minicode_harness::api::IdleCompactionOwner,
    ) -> Self {
        self.idle_owner = owner;
        self
    }

    pub fn with_open_error(mut self, error: HarnessError) -> Self {
        self.open_error = Some(error);
        self
    }

    pub fn with_park_ref(mut self, resume: ResumeRef, empty: bool) -> Self {
        self.park_ref = Some((resume, empty));
        self
    }

    pub fn with_refused_interrupts(mut self) -> Self {
        self.refuses_interrupts = true;
        self
    }

    pub fn with_respond_error(mut self, error: HarnessError) -> Self {
        self.respond_error = Some(error);
        self
    }

    pub fn with_safe_input(mut self) -> Self {
        self.safe_input = true;
        self
    }

    pub fn with_daemon_reported_stops(mut self) -> Self {
        self.descriptor.native_agents.reporter =
            minicode_protocol::sessions::NativeReporter::Daemon;
        self
    }

    pub fn with_text_runs(mut self, spec: TextRunSpec, script: Vec<TextStep>) -> Self {
        self.descriptor.text_runs = Some(spec);
        self.text_script = Some(script);
        self
    }

    pub fn then_text(self, script: Vec<TextStep>) -> Self {
        lock(&self.state.queued_text).push_back(script);
        self
    }

    pub fn with_descriptor(mut self, descriptor: HarnessDescriptor) -> Self {
        self.descriptor = descriptor;
        self
    }

    pub fn with_account_provider(mut self, provider: &'static str) -> Self {
        self.descriptor.account_provider = Some(provider);
        self
    }

    pub fn scenario(mut self, name: impl Into<String>, script: Vec<ScriptStep>) -> Self {
        self.scenarios.insert(name.into(), script);
        self
    }

    pub fn then(self, script: Vec<ScriptStep>) -> Self {
        lock(&self.state.queued).push_back(script);
        self
    }

    pub fn without_exited(mut self) -> Self {
        self.emits_exited = false;
        self
    }

    pub fn gate_opens(&self) -> Gate {
        set_gate(&self.state.open_gate)
    }

    pub fn gate_submits(&self) -> Gate {
        set_gate(&self.state.submit_gate)
    }

    pub fn gate_controls(&self) -> Gate {
        set_gate(&self.state.control_gate)
    }

    pub fn panic_submits(&self) {
        self.state.panic_submits.store(true, Ordering::SeqCst);
    }

    pub fn gate_parks(&self) -> Gate {
        set_gate(&self.state.park_gate)
    }

    pub fn calls(&self) -> Vec<Call> {
        lock(&self.state.calls).clone()
    }

    fn script_for(&self, req: &OpenRequest) -> Result<Vec<ScriptStep>, HarnessError> {
        let Some(name) = req.env.0.get(OsStr::new(SCENARIO_ENV)) else {
            let queued = lock(&self.state.queued).pop_front();
            return Ok(queued.unwrap_or_else(|| self.script.clone()));
        };
        let name = name.to_string_lossy();
        self.scenarios
            .get(name.as_ref())
            .cloned()
            .ok_or_else(|| HarnessError::Spawn {
                message: format!("no scripted scenario named {name:?}"),
            })
    }
}

#[async_trait]
impl Harness for ScriptedHarness {
    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        self.idle_owner
    }

    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn safe_input(&self) -> bool {
        self.safe_input
    }

    async fn catalog(&self, _ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        Ok(Vec::new())
    }

    fn commands(&self) -> Option<&dyn NativeCommands> {
        Some(self)
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        self.text_script.as_ref().map(|_| self as &dyn TextRunner)
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let index = self.state.opened.fetch_add(1, Ordering::SeqCst);
        self.state.record(Call::Open(req.clone()));
        let gate = lock(&self.state.open_gate).take();
        wait_gate(gate).await;
        if let Some(error) = &self.open_error {
            return Err(error.clone());
        }
        let mut script = VecDeque::from(self.script_for(&req)?);

        let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
        let lost = match script.front() {
            Some(ScriptStep::LoseResume(reason)) => {
                let reason = *reason;
                script.pop_front();
                Some(reason)
            }
            _ => None,
        };
        let continuity = match (&req.resume, &req.fork_from, lost) {
            (None, None, _) => Continuity::FirstStart,
            (Some(_), _, None) | (None, Some(_), None) => Continuity::Resumed,
            (Some(ResumeRef(lost)), _, Some(_)) if req.resume_required => {
                return Err(HarnessError::ConversationLost {
                    message: format!("the scripted harness has no conversation {lost} to resume"),
                });
            }
            (Some(_), _, Some(reason)) | (None, Some(_), Some(reason)) => {
                Continuity::Fresh { reason }
            }
        };
        let resume = match (&req.resume, continuity) {
            (Some(resume), Continuity::Resumed) => resume.clone(),
            _ => ResumeRef(
                req.new_session_id
                    .clone()
                    .unwrap_or_else(|| format!("scripted-{index}")),
            ),
        };
        signals
            .try_send(HarnessSignal::Bound {
                resume,
                model: req.config.model.clone(),
                transcript: None,
            })
            .map_err(|_| HarnessError::Closed)?;
        while let Some(ScriptStep::Emit(signal)) = script.front() {
            if signals.try_send(signal.clone()).is_err() {
                break;
            }
            script.pop_front();
        }

        let (submits, submits_rx) = mpsc::unbounded_channel();
        let (steers, steers_rx) = mpsc::unbounded_channel();
        let (responds, responds_rx) = mpsc::unbounded_channel();
        let (interrupts, interrupts_rx) = mpsc::unbounded_channel();
        let (controls, controls_rx) = mpsc::unbounded_channel();
        let (natives, natives_rx) = mpsc::unbounded_channel();
        let (safe_inputs, safe_inputs_rx) = mpsc::unbounded_channel();
        let (exit, exit_rx) = watch::channel(None);
        let close = CancellationToken::new();
        let driver = Driver {
            signals,
            submits: submits_rx,
            steers: steers_rx,
            responds: responds_rx,
            interrupts: interrupts_rx,
            controls: controls_rx,
            natives: natives_rx,
            safe_inputs: safe_inputs_rx,
            terminate: req.terminate.clone(),
            close: close.clone(),
            exit,
            emits_exited: self.emits_exited,
            open_turns: 0,
            edits: req.edits.clone(),
        };
        tokio::spawn(driver.run(script));

        Ok(OpenedSession {
            session: Arc::new(ScriptedSession {
                index,
                state: Arc::clone(&self.state),
                park_ref: self.park_ref.clone(),
                refuses_interrupts: self.refuses_interrupts,
                respond_error: self.respond_error.clone(),
                submits,
                steers,
                responds,
                interrupts,
                controls,
                natives,
                safe_inputs,
                close,
                exit: exit_rx,
                model: req.config.model.clone(),
            }),
            signals: signals_rx,
            process: None,
            continuity,
        })
    }
}

#[async_trait]
impl NativeCommands for ScriptedHarness {
    async fn discover(&self, _ctx: CatalogContext) -> Result<Vec<NativeCommand>, HarnessError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl TextRunner for ScriptedHarness {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        self.state.record(Call::TextRun(req.clone()));
        let queued = lock(&self.state.queued_text).pop_front();
        let script = queued
            .or_else(|| self.text_script.clone())
            .unwrap_or_default();
        let cancel = req.cancel;
        for step in script {
            if cancel.is_cancelled() {
                return Err(HarnessError::Cancelled);
            }
            match step {
                TextStep::Emit(signal) => {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(HarnessError::Cancelled),
                        _ = signals.send(signal) => {}
                    }
                }
                TextStep::Wait(gate) => {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(HarnessError::Cancelled),
                        () = gate.0.cancelled() => {}
                    }
                }
                TextStep::Linger => {
                    let kept = signals.clone();
                    tokio::spawn(async move { kept.closed().await });
                }
                TextStep::Return(result) => return result,
            }
        }
        Err(HarnessError::Protocol {
            message: "the text run's script has no step for its end".into(),
        })
    }
}

type Reply<T> = oneshot::Sender<T>;
type SubmitRequest = (TurnInput, Reply<Admission>);
type SteerRequest = (SteerInput, Reply<Result<SteerOutcome, HarnessError>>);
type ControlRequest = (SessionControl, Reply<Result<ControlOutcome, HarnessError>>);
type NativeRequest = (NativeAgentOperation, Reply<NativeAdmission>);
type SafeInputRequest = (String, Reply<InputWrite>);

struct ScriptedSession {
    index: usize,
    state: Arc<State>,
    park_ref: Option<(ResumeRef, bool)>,
    refuses_interrupts: bool,
    respond_error: Option<HarnessError>,
    submits: mpsc::UnboundedSender<SubmitRequest>,
    steers: mpsc::UnboundedSender<SteerRequest>,
    responds: mpsc::UnboundedSender<()>,
    interrupts: mpsc::UnboundedSender<()>,
    controls: mpsc::UnboundedSender<ControlRequest>,
    natives: mpsc::UnboundedSender<NativeRequest>,
    safe_inputs: mpsc::UnboundedSender<SafeInputRequest>,
    close: CancellationToken,
    exit: watch::Receiver<Option<ExitReceipt>>,
    model: Option<String>,
}

impl ScriptedSession {
    fn exited(&self) -> bool {
        self.exit.borrow().is_some()
    }

    async fn stop(&self) -> ExitReceipt {
        self.close.cancel();
        let mut exit = self.exit.clone();
        let receipt = exit.wait_for(Option::is_some).await.map(|receipt| *receipt);
        receipt.ok().flatten().unwrap_or(ExitReceipt {
            code: None,
            signal: None,
        })
    }
}

fn exited_admission() -> Admission {
    Admission::Rejected {
        reason: "the scripted harness exited".into(),
        cause: None,
    }
}

async fn ask<Q, R>(
    to: &mpsc::UnboundedSender<(Q, Reply<R>)>,
    request: Q,
    closed: impl FnOnce() -> R,
) -> R {
    let (reply, answer) = oneshot::channel();
    if to.send((request, reply)).is_err() {
        return closed();
    }
    answer.await.unwrap_or_else(|_| closed())
}

#[async_trait]
impl NativeAgentControl for ScriptedSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        self.state.record(Call::Native {
            session: self.index,
            op: op.clone(),
        });
        ask(&self.natives, op, || NativeAdmission::Refused {
            reason: NativeRefusal::Unavailable,
            message: "the scripted harness exited".into(),
        })
        .await
    }
}

#[async_trait]
impl HarnessSession for ScriptedSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.state.record(Call::Submit {
            session: self.index,
            input: input.clone(),
        });
        let gate = lock(&self.state.submit_gate).clone();
        let admission = ask(&self.submits, input, exited_admission).await;
        wait_gate(gate).await;
        assert!(
            !self.state.panic_submits.load(Ordering::SeqCst),
            "the scripted submit panics, as a test asked"
        );
        admission
    }

    async fn safe_input(&self, id: String, input: SteerInput) -> InputWrite {
        self.state.record(Call::SafeInput {
            session: self.index,
            id: id.clone(),
            input,
        });
        ask(&self.safe_inputs, id, || InputWrite::Unknown {
            reason: "the scripted harness exited".into(),
        })
        .await
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        self.state.record(Call::Steer {
            session: self.index,
            input: input.clone(),
        });
        let gate = lock(&self.state.control_gate).clone();
        let outcome = ask(&self.steers, input, || Err(HarnessError::Closed)).await;
        wait_gate(gate).await;
        outcome
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.state.record(Call::Interrupt {
            session: self.index,
        });
        if self.refuses_interrupts {
            return Err(HarnessError::Protocol {
                message: "the scripted harness refuses interrupts".into(),
            });
        }
        if self.exited() || self.interrupts.send(()).is_err() {
            return Err(HarnessError::Closed);
        }
        Ok(())
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        self.state.record(Call::Respond {
            session: self.index,
            request,
            reply,
        });
        if let Some(error) = &self.respond_error {
            return Err(error.clone());
        }
        if self.exited() || self.responds.send(()).is_err() {
            return Err(HarnessError::Closed);
        }
        Ok(())
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        self.state.record(Call::Control {
            session: self.index,
            op: op.clone(),
        });
        let gate = lock(&self.state.control_gate).clone();
        let outcome = ask(&self.controls, op, || Err(HarnessError::Closed)).await;
        wait_gate(gate).await;
        outcome
    }

    async fn close(&self) -> ExitReceipt {
        self.state.record(Call::Close {
            session: self.index,
        });
        self.stop().await
    }

    fn replaces_process(&self, config: &TurnConfig, _instructions: Option<&str>) -> bool {
        config.model != self.model
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        Some(self)
    }

    async fn park(&self) -> ParkReceipt {
        self.state.record(Call::Park {
            session: self.index,
        });
        let gate = lock(&self.state.park_gate).clone();
        wait_gate(gate).await;
        let (resume, empty) = match &self.park_ref {
            Some((resume, empty)) => (Some(resume.clone()), *empty),
            None => (None, false),
        };
        ParkReceipt {
            exit: self.stop().await,
            resume,
            empty,
        }
    }
}

mod driver;
use driver::Driver;

#[cfg(test)]
mod tests;
