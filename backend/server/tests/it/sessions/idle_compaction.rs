use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{
    Admission, ControlOutcome, Harness, HarnessSignal, OpenRequest, ResumeRef, SessionControl,
};
use minicode_kernel::error::BackendError;
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    Block, Compaction, CompactionOrigin, Session, SessionStatus, SessionsCreate, SessionsDraft,
    SessionsUsageLimitUpdate,
};
use minicode_protocol::settings::SettingChange;
use minicode_protocol::{HarnessId, Method};
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_sessions::park::HARNESS_IDLE_PARK;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Wiring, completed, opens, run, saved_at, start_with};

mod adapters;
mod custody;
mod eligibility;
mod list_state;
mod native;
mod pi;
mod reopen;
mod scheduling;

const START: i64 = 1_800_000_000_000;
const FIFTY_MINUTES: i64 = 50 * 60 * 1000;
const RECHECK: Duration = minicode_sessions::core::usage_resume::RECHECK;

fn quiescent() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::ExecutionState {
        running: Vec::new(),
        agents: Vec::new(),
        known: true,
    })
}

fn first_turn() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        completed(),
        quiescent(),
    ]
}

fn compact_count(harness: &ScriptedHarness) -> usize {
    harness
        .calls()
        .iter()
        .filter(|call| {
            matches!(
                call,
                Call::Control {
                    op: SessionControl::IdleCompact { .. },
                    ..
                }
            )
        })
        .count()
}

async fn barrier(engine: &Engine) {
    assert!(
        engine
            .command(
                SessionsUsageLimitUpdate::NAME,
                "barrier",
                json!({"sessionId":"absent", "resumeAtReset":true})
            )
            .await
            .is_err()
    );
}

async fn fire(engine: &Engine, clock: &ManualClock, at: i64) {
    clock.set_ms(at);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    barrier(engine).await;
}

struct SignaledHarness {
    inner: Arc<dyn Harness>,
    signals: tokio::sync::watch::Sender<()>,
}

#[async_trait::async_trait]
impl Harness for SignaledHarness {
    fn descriptor(&self) -> &minicode_harness::api::HarnessDescriptor {
        self.inner.descriptor()
    }
    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        self.inner.idle_compaction_owner()
    }
    fn safe_input(&self) -> bool {
        self.inner.safe_input()
    }
    fn retain_steer(&self) -> bool {
        self.inner.retain_steer()
    }
    async fn open(
        &self,
        request: OpenRequest,
    ) -> Result<minicode_harness::api::OpenedSession, minicode_harness::api::HarnessError> {
        let mut opened = self.inner.open(request).await?;
        let (send, receive) =
            tokio::sync::mpsc::channel(minicode_harness::api::SIGNAL_CHANNEL_CAPACITY);
        let signals = self.signals.clone();
        tokio::spawn(async move {
            while let Some(signal) = opened.signals.recv().await {
                signals.send_replace(());
                if send.send(signal).await.is_err() {
                    break;
                }
            }
        });
        opened.signals = receive;
        Ok(opened)
    }
}

async fn observed_engine(
    fixture: Fixture,
    harness: ScriptedHarness,
    clock: &ManualClock,
) -> (Engine, tokio::sync::watch::Receiver<()>) {
    observed_wired(fixture, harness, clock, Wiring::default()).await
}

async fn observed_wired(
    fixture: Fixture,
    harness: ScriptedHarness,
    clock: &ManualClock,
    wiring: Wiring,
) -> (Engine, tokio::sync::watch::Receiver<()>) {
    let (signals, observed) = tokio::sync::watch::channel(());
    let launcher = Arc::new(DelayedLauncher {
        base: super::Launcher {
            harness: harness.clone(),
            also: Vec::new(),
            state_dir: fixture.sandbox.root().join("harness"),
        },
        harness: Arc::new(SignaledHarness {
            inner: Arc::new(harness.clone()),
            signals,
        }),
    });
    let started = start_with(&fixture, launcher, clock.clock(), wiring).await;
    (
        Engine {
            fixture,
            harness,
            fence: started.fence,
            clients: started.clients,
            paths: started.paths,
            module: started.module,
            organization: started.organization,
            workers: started.workers,
        },
        observed,
    )
}

async fn signaled_calls(
    engine: &Engine,
    observed: &mut tokio::sync::watch::Receiver<()>,
    what: &str,
    ready: impl Fn(&[Call]) -> bool,
) {
    let (expire, mut expired) = tokio::sync::oneshot::channel();
    let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
    let wait = crate::support::daemon::DAEMON_WAIT;
    std::thread::spawn(move || {
        if cancelled.recv_timeout(wait) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = expire.send(());
        }
    });
    loop {
        observed.borrow_and_update();
        let calls = engine.harness.calls();
        if ready(&calls) {
            drop(cancel);
            return;
        }
        tokio::select! {
            result = observed.changed() => result.unwrap(),
            _ = &mut expired => panic!("{what}: not within {wait:?} wall time; calls: {calls:#?}"),
        }
    }
}

async fn started(
    harness: ScriptedHarness,
    clock: &ManualClock,
) -> (Engine, String, tokio::sync::watch::Receiver<()>) {
    let (engine, observed) = observed_engine(Fixture::new().await, harness, clock).await;
    let id = first_settled(&engine).await;
    (engine, id, observed)
}

async fn first_settled(engine: &Engine) -> String {
    let id = engine.create("create").await;
    engine
        .send(&id, "first", "First substantive turn")
        .await
        .unwrap();
    engine
        .until(&id, "first turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(engine).await;
    id
}

async fn compact_settled(engine: &Engine, id: &str) {
    let mut events = engine.events();
    let ready = async || {
        compact_count(&engine.harness) == 1
            && engine
                .fixture
                .find(id)
                .await
                .is_some_and(|value| value.status == SessionStatus::Idle)
    };
    if ready().await {
        return;
    }
    let settled = std::panic::AssertUnwindSafe(saved_at(&mut events, id, 1, ready))
        .catch_unwind()
        .await;
    assert!(
        settled.is_ok(),
        "compaction did not settle; session: {:#?}; calls: {:#?}",
        engine.fixture.find(id).await,
        engine.harness.calls()
    );
}

fn unseen(summary: &minicode_protocol::sessions::HostSessionSummary) -> bool {
    use minicode_protocol::sessions::TurnState;
    summary.status != SessionStatus::Running
        && !summary.needs_input
        && summary.latest_turn.as_ref().is_some_and(|turn| {
            matches!(
                turn.state,
                TurnState::Settled | TurnState::Failed | TurnState::Stopped
            )
        })
        && summary.updated_at > summary.seen_at.unwrap_or(0)
}

fn unchanged_list_state(
    before: &minicode_protocol::sessions::HostSessionSummary,
    after: &minicode_protocol::sessions::HostSessionSummary,
) {
    assert_eq!(after.status, before.status);
    assert_eq!(after.latest_turn, before.latest_turn);
    assert_eq!(after.run_id, before.run_id);
    assert_eq!(after.seen_at, before.seen_at);
    assert_eq!(after.needs_input, before.needs_input);
    assert_eq!(after.attention, before.attention);
    assert_eq!(unseen(after), unseen(before));
    assert_eq!(
        (
            after.created_at,
            after.updated_at,
            after.archived,
            &after.id
        ),
        (
            before.created_at,
            before.updated_at,
            before.archived,
            &before.id
        )
    );
}

struct OutcomeProjection(Arc<std::sync::atomic::AtomicUsize>);
impl minicode_sessions::ports::SettledTurns for OutcomeProjection {
    fn settled(
        &self,
        _: &rusqlite::Transaction<'_>,
        _: &minicode_sessions::ports::SettledTurn<'_>,
        _: i64,
    ) -> Result<Option<minicode_sessions::ports::AfterCommit>, rusqlite::Error> {
        let count = self.0.clone();
        Ok(Some(Box::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })))
    }
}

struct DelayedLauncher {
    base: super::Launcher,
    harness: Arc<dyn Harness>,
}
impl SessionLauncher for DelayedLauncher {
    fn idle_compaction_stamp(&self, session: &Session) -> Option<String> {
        self.base.idle_compaction_stamp(session)
    }
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        (id == self.harness.descriptor().id).then(|| self.harness.clone())
    }
    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![self.harness.clone()]
    }
    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        self.base.open_request(session, resume, owner)
    }
    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        self.base.applied_config(session)
    }
}

struct NativeLauncher {
    epoch: String,
    request: OpenRequest,
    native: Arc<dyn Harness>,
}
impl SessionLauncher for NativeLauncher {
    fn idle_compaction_stamp(&self, _: &Session) -> Option<String> {
        Some(self.epoch.clone())
    }
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        (id == self.native.descriptor().id).then(|| self.native.clone())
    }
    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![self.native.clone()]
    }
    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        _: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let mut request = self.request.clone();
        request.session_id = SessionId(session.id.clone());
        request.cwd = session.cwd.clone().into();
        request.resume = resume;
        async move { Ok(request) }.boxed()
    }
    fn applied_config(&self, _: &Session) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        let applied = AppliedConfig::of(&self.request);
        async move { Ok(applied) }.boxed()
    }
}

pub(super) fn native_request(
    fixture: &Fixture,
    scenario: &std::path::Path,
    log: &std::path::Path,
) -> OpenRequest {
    let state_dir = fixture.sandbox.root().join("native-state");
    minicode_platform::fs::ensure_private_dir(&state_dir).unwrap();
    let mut env = fixture.sandbox.env();
    env.0.insert(
        minicode_testkit::scenario::SCENARIO_ENV.into(),
        scenario.into(),
    );
    env.0
        .insert(minicode_testkit::scenario::LOG_ENV.into(), log.into());
    crate::support::requests::open_request(
        "placeholder",
        fixture.project.cwd.clone().into(),
        crate::support::FAKE.into(),
        env,
        Default::default(),
        state_dir,
    )
}

pub(super) async fn native_paused(engine: &Engine, point: &str) {
    let path = engine
        .fixture
        .sandbox
        .root()
        .join(format!("pause/{point}.reached"));
    let paused =
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&path)).await;
    assert!(
        paused.is_ok(),
        "{point}: {paused:?}; native log: {}",
        std::fs::read_to_string(engine.fixture.sandbox.root().join("native.log"))
            .unwrap_or_default()
    );
    barrier(engine).await;
}

pub(super) fn native_release(engine: &Engine, point: &str) {
    std::fs::write(
        engine
            .fixture
            .sandbox
            .root()
            .join(format!("pause/{point}.release")),
        b"",
    )
    .unwrap();
}

fn compacted(harness: &ScriptedHarness, process: usize) -> bool {
    harness.calls().iter().any(|call| {
        matches!(
            call,
            Call::Control {
                session,
                op: SessionControl::IdleCompact { .. },
            } if *session == process
        )
    })
}
