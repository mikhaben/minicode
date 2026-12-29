use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_agents::ledger::Ledger;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{
    Admission, CallEnd, ControlOutcome, EditReceipt, ExitReceipt, GateCall, Harness,
    HarnessDescriptor, HarnessError, HarnessId, HarnessSession, InputWrite, InteractionReply,
    NativeAgentControl, OpenRequest, OpenedSession, ParkReceipt, ResumeRef, SessionControl,
    SteerInput, SteerOutcome, TurnConfig, TurnInput, UserQuestionReply,
};
use minicode_integrations::{claude, codex};
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, EnvMap, lock};
use minicode_protocol::checkpoints::CheckpointStatus;
use minicode_protocol::sessions::{
    AgentMessageKind, Block, QueuePause, QueueStatus, RequestId, Session, SessionStatus,
};
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_sessions::ports::{CheckpointChanged, CheckpointHooks};
use minicode_testkit::ScriptedHarness;
use minicode_testkit::scenario::{LOG_ENV, SCENARIO_ENV, read_log};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::super::super::{Fixture, Wiring, start_with};
use super::*;
use crate::support::FAKE;
use crate::support::fake::stdin;

mod cases;

const SESSION_ID: &str = "11111111-1111-4111-8111-111111111111";
const MODEL: &str = "claude-sonnet-5";

struct SafeInputGate {
    calls: AtomicUsize,
    holds: Mutex<VecDeque<(CancellationToken, CancellationToken)>>,
}

impl SafeInputGate {
    fn new(holds: Vec<(CancellationToken, CancellationToken)>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            holds: Mutex::new(holds.into()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

struct GatedClaudeHarness {
    inner: Arc<dyn Harness>,
    gate: Arc<SafeInputGate>,
}

#[async_trait]
impl Harness for GatedClaudeHarness {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.inner.descriptor()
    }

    fn safe_input(&self) -> bool {
        self.inner.safe_input()
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let mut opened = self.inner.open(req).await?;
        opened.session = Arc::new(GatedClaudeSession {
            inner: opened.session,
            gate: Arc::clone(&self.gate),
        });
        Ok(opened)
    }
}

struct GatedClaudeSession {
    inner: Arc<dyn HarnessSession>,
    gate: Arc<SafeInputGate>,
}

#[async_trait]
impl HarnessSession for GatedClaudeSession {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.inner.submit(input).await
    }

    async fn submit_with_stop(&self, input: TurnInput, stop: CancellationToken) -> Admission {
        self.inner.submit_with_stop(input, stop).await
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        self.inner.steer(input).await
    }

    async fn safe_input(&self, id: String, input: SteerInput) -> InputWrite {
        self.gate.calls.fetch_add(1, Ordering::SeqCst);
        let hold = lock(&self.gate.holds).pop_front();
        if let Some((entered, release)) = hold {
            entered.cancel();
            release.cancelled().await;
        }
        self.inner.safe_input(id, input).await
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.inner.interrupt().await
    }

    async fn interrupt_work(&self, run_id: Option<&str>) -> Result<(), HarnessError> {
        self.inner.interrupt_work(run_id).await
    }

    fn validate_answer(
        &self,
        request: &RequestId,
        reply: &UserQuestionReply,
    ) -> Result<(), HarnessError> {
        self.inner.validate_answer(request, reply)
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        self.inner.respond(request, reply).await
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        self.inner.control(op).await
    }

    async fn park(&self) -> ParkReceipt {
        self.inner.park().await
    }

    async fn close(&self) -> ExitReceipt {
        self.inner.close().await
    }

    fn replaces_process(&self, config: &TurnConfig, instructions: Option<&str>) -> bool {
        self.inner.replaces_process(config, instructions)
    }

    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        self.inner.native_agents()
    }
}

struct GatedSettleCheckpoints {
    target: Arc<Mutex<Option<String>>>,
    hold_first: AtomicBool,
    entered: CancellationToken,
    release: CancellationToken,
    tx: broadcast::Sender<CheckpointChanged>,
}

impl GatedSettleCheckpoints {
    fn new(
        target: Arc<Mutex<Option<String>>>,
        entered: CancellationToken,
        release: CancellationToken,
    ) -> Arc<Self> {
        let (tx, _) = broadcast::channel(8);
        Arc::new(Self {
            target,
            hold_first: AtomicBool::new(true),
            entered,
            release,
            tx,
        })
    }
}

#[async_trait]
impl CheckpointHooks for GatedSettleCheckpoints {
    async fn ensure(&self, _session_id: &str, _cwd: &Path) -> Result<Option<String>, BackendError> {
        Ok(None)
    }

    async fn gate_before(
        &self,
        _session_id: &str,
        _cwd: &Path,
        _call: GateCall,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    async fn gate_granted(
        &self,
        _session_id: &str,
        _cwd: &Path,
        _call_id: &str,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    async fn gate_after(
        &self,
        _session_id: &str,
        _cwd: &Path,
        _call_id: &str,
        _receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    async fn gate_closed(
        &self,
        _session_id: &str,
        _cwd: &Path,
        _call_id: &str,
        _end: CallEnd,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    async fn gate_receipts(
        &self,
        _session_id: &str,
        _cwd: &Path,
        _receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    async fn settle(
        &self,
        session_id: &str,
        _cwd: &Path,
        _edited: Vec<String>,
    ) -> Result<Option<String>, BackendError> {
        let matches = lock(&self.target).as_deref() == Some(session_id);
        if matches && self.hold_first.swap(false, Ordering::SeqCst) {
            self.entered.cancel();
            self.release.cancelled().await;
        }
        Ok(None)
    }

    async fn status(
        &self,
        _session_id: &str,
        _cwd: &str,
    ) -> Result<CheckpointStatus, BackendError> {
        Ok(CheckpointStatus::default())
    }

    fn changes(&self) -> broadcast::Receiver<CheckpointChanged> {
        self.tx.subscribe()
    }

    async fn ids(&self) -> Result<Vec<String>, BackendError> {
        Ok(Vec::new())
    }

    async fn forget(&self, _session_id: &str) -> Result<(), BackendError> {
        Ok(())
    }
}

struct ClaudeLauncher {
    claude: Arc<dyn Harness>,
    child: ScriptedHarness,
    scenario: PathBuf,
    log: PathBuf,
    env: EnvMap,
    state_dir: PathBuf,
}

impl SessionLauncher for ClaudeLauncher {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        if id == claude::ID {
            Some(Arc::clone(&self.claude))
        } else if id == codex::ID {
            Some(Arc::new(self.child.clone()))
        } else {
            None
        }
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![Arc::clone(&self.claude), Arc::new(self.child.clone())]
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        _owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let request = if session.harness == claude::ID {
            let mut env = self.env.clone();
            env.0.insert(
                SCENARIO_ENV.into(),
                self.scenario.as_os_str().to_os_string(),
            );
            env.0
                .insert(LOG_ENV.into(), self.log.as_os_str().to_os_string());
            OpenRequest {
                resume,
                ..crate::support::requests::open_request(
                    &session.id,
                    PathBuf::from(&session.cwd),
                    PathBuf::from(FAKE),
                    env,
                    TurnConfig {
                        model: Some(MODEL.into()),
                        model_settings: session.model_settings.clone(),
                        runtime_mode: session.runtime_mode,
                    },
                    self.state_dir.clone(),
                )
            }
        } else {
            OpenRequest {
                resume,
                ..crate::support::requests::open_request(
                    &session.id,
                    PathBuf::from(&session.cwd),
                    PathBuf::from("scripted"),
                    EnvMap::default(),
                    TurnConfig::default(),
                    self.state_dir.clone(),
                )
            }
        };
        async move { Ok(request) }.boxed()
    }

    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        let applied = AppliedConfig {
            account: None,
            grant: false,
            user_hooks: false,
            disable_builtin_subagents: false,
            cwd: PathBuf::from(&session.cwd),
        };
        async move { Ok(applied) }.boxed()
    }
}

fn claude_turns_scenario(turns: usize, pause_first: &str) -> Vec<Value> {
    let mut lines = vec![
        json!({"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}),
        json!({"emit": {"type": "control_response", "response": {"subtype": "success", "request_id": "mc_1", "response": {}}}}),
        json!({"expect_stdin": {"type": "user"}}),
        json!({"emit": {"type": "system", "subtype": "init", "session_id": SESSION_ID, "model": MODEL, "capabilities": ["msg_lifecycle_v1", "interrupt_cancel_queued_v1"]}}),
        json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "running", "session_id": SESSION_ID}}),
        json!({"emit": {"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_1"}}}}),
        json!({"emit": {"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Working"}}}}),
        json!({"pause": pause_first}),
        json!({"emit": {"type": "result", "subtype": "success", "is_error": false, "session_id": SESSION_ID, "usage": {"input_tokens": 5, "output_tokens": 2}}}),
        json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "idle", "session_id": SESSION_ID}}),
    ];
    for turn in 2..=turns {
        lines.extend([
            json!({"expect_stdin": {"type": "user"}}),
            json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "running", "session_id": SESSION_ID}}),
            json!({"emit": {"type": "stream_event", "event": {"type": "message_start", "message": {"id": format!("msg_{turn}")}}}}),
            json!({"emit": {"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": format!("Handled {turn}")}}}}),
            json!({"emit": {"type": "result", "subtype": "success", "is_error": false, "session_id": SESSION_ID, "usage": {"input_tokens": 5, "output_tokens": 2}}}),
            json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "idle", "session_id": SESSION_ID}}),
        ]);
    }
    lines
}

async fn real_claude_engine(
    turns: usize,
    pause_first: &str,
    gate: Arc<SafeInputGate>,
    child: ScriptedHarness,
    checkpoints: Option<Arc<dyn CheckpointHooks>>,
) -> (Engine, PathBuf, PathBuf) {
    let fixture = Fixture::with_agents().await;
    let scenario = fixture.sandbox.root().join("claude-late-boundary.jsonl");
    let body = claude_turns_scenario(turns, pause_first)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&scenario, body).unwrap();
    let log = fixture.sandbox.root().join("claude-late-boundary.log");
    let pause_dir = fixture.sandbox.root().join("pause");
    std::fs::create_dir_all(&pause_dir).unwrap();
    let mut env = fixture.sandbox.env();
    env.0.insert("MINICODE_TEST".into(), "1".into());
    env.0
        .insert("MINICODE_TEST_PAUSE".into(), pause_first.into());
    env.0.insert(
        "MINICODE_TEST_ROOT".into(),
        fixture.sandbox.root().as_os_str().to_os_string(),
    );
    let claude_harness: Arc<dyn Harness> = Arc::new(GatedClaudeHarness {
        inner: Arc::from(claude::harness()),
        gate,
    });
    let launcher = Arc::new(ClaudeLauncher {
        claude: claude_harness,
        child: child.clone(),
        scenario,
        log: log.clone(),
        env,
        state_dir: fixture.sandbox.root().join("harness"),
    });
    let started = start_with(
        &fixture,
        launcher,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            checkpoints,
            ..Wiring::default()
        },
    )
    .await;
    let engine = Engine {
        fixture,
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        harness: child,
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    (engine, pause_dir, log)
}

fn system_error_texts(value: &HostSession) -> Vec<&str> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) => Some(system.text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_outcome_that_narrowly_misses_a_settling_turn_reaches_parent_without_refusal_pause()
{
    let pause_name = "claude.late.before_settle";
    let write_entered = CancellationToken::new();
    let write_release = CancellationToken::new();
    let settle_entered = CancellationToken::new();
    let settle_release = CancellationToken::new();
    let gate = SafeInputGate::new(vec![(write_entered.clone(), write_release.clone())]);
    let child_harness = codex(vec![
        submit(),
        delta("Child 1 finished"),
        completed(),
        submit(),
        delta("Child 2 finished"),
        completed(),
    ]);
    let settle_target = Arc::new(Mutex::new(None));
    let (engine, pause_dir, log) = real_claude_engine(
        3,
        pause_name,
        Arc::clone(&gate),
        child_harness,
        Some(GatedSettleCheckpoints::new(
            Arc::clone(&settle_target),
            settle_entered.clone(),
            settle_release.clone(),
        )),
    )
    .await;

    let parent = engine.create("create-parent").await;
    *lock(&settle_target) = Some(parent.clone());
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent turn running", |value| {
            value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|b| matches!(&**b, Block::Assistant(a) if a.text.contains("Working")))
        })
        .await;

    delegate(&engine, &parent, &worker, "first-work", "Do work 1").await;
    write_entered.cancelled().await;

    let reached = pause_dir.join(format!("{pause_name}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    std::fs::write(pause_dir.join(format!("{pause_name}.release")), b"").unwrap();
    settle_entered.cancelled().await;

    write_release.cancel();
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    loop {
        let pending_deliveries = engine
            .fixture
            .rows(&format!(
                "SELECT coalesce(json_array_length(body, '$.queuedDeliveries'), 0) \
                 FROM sessions WHERE id = '{parent}'"
            ))
            .await;
        if pending_deliveries[0][0].as_deref() == Some("0") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "safe input custody did not clear before settle"
        );
        tokio::task::yield_now().await;
    }
    barrier(&engine).await;
    let during_settle = engine
        .until(&parent, "session state after missed boundary", |_| true)
        .await;
    assert_eq!(
        system_error_texts(&during_settle),
        Vec::<&str>::new(),
        "missed boundary before write must not persist an error block"
    );
    assert_ne!(during_settle.session.queue_pause, Some(QueuePause::Refused));
    assert_ne!(
        during_settle.session.queue_status,
        Some(QueueStatus::Paused)
    );
    assert_eq!(gate.calls(), 1, "must not resend-loop on the closed turn");

    delegate(&engine, &parent, &worker, "second-work", "Do work 2").await;
    engine
        .until(&parent, "second outcome queued behind first", |value| {
            value.session.queued_messages.len() == 2
        })
        .await;
    assert_eq!(
        gate.calls(),
        1,
        "later outcome must not loop on closed turn"
    );

    settle_release.cancel();
    let done = engine
        .until(
            &parent,
            "both outcomes delivered automatically after settle",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.is_empty()
                    && requests(value).len() == 2
            },
        )
        .await;
    assert_eq!(requests(&done), ["first-work", "second-work"]);
    assert_eq!(
        messages(&done)
            .iter()
            .filter(|m| m.kind == AgentMessageKind::Outcome)
            .count(),
        2
    );
    assert!(system_error_texts(&done).is_empty());
    assert_eq!(done.session.queue_pause, None);

    let recorded = read_log(&log).expect("fake claude log");
    assert!(
        stdin(&recorded)
            .iter()
            .all(|line| line["priority"] != "next"),
        "missed input must not have been written to Claude stdin"
    );
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_outcome_that_misses_a_settled_turn_drains_without_stalling() {
    let pause_name = "claude.late.after_settle";
    let write_entered = CancellationToken::new();
    let write_release = CancellationToken::new();
    let gate = SafeInputGate::new(vec![(write_entered.clone(), write_release.clone())]);
    let child_harness = codex(vec![submit(), delta("Child finished"), completed()]);
    let (engine, pause_dir, log) =
        real_claude_engine(2, pause_name, Arc::clone(&gate), child_harness, None).await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent turn running", |value| {
            value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|b| matches!(&**b, Block::Assistant(a) if a.text.contains("Working")))
        })
        .await;

    delegate(&engine, &parent, &worker, "after-settle-work", "Do work").await;
    write_entered.cancelled().await;

    let reached = pause_dir.join(format!("{pause_name}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    std::fs::write(pause_dir.join(format!("{pause_name}.release")), b"").unwrap();

    let settled_waiting = engine
        .until(
            &parent,
            "turn 1 settled while safe_input write is still in flight",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.len() == 1
            },
        )
        .await;
    assert_eq!(settled_waiting.session.queue_pause, None);

    write_release.cancel();
    let done = engine
        .until(
            &parent,
            "outcome drained automatically once write reported boundary closed",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.is_empty()
                    && requests(value) == ["after-settle-work"]
            },
        )
        .await;
    assert!(system_error_texts(&done).is_empty());
    assert_eq!(done.session.queue_pause, None);
    assert_eq!(gate.calls(), 1);

    let recorded = read_log(&log).expect("fake claude log");
    assert!(
        stdin(&recorded)
            .iter()
            .all(|line| line["priority"] != "next"),
        "missed input must not have been written to Claude stdin"
    );
    engine.stop().await;
}
