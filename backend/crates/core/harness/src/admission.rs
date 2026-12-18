use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::api::{AccountBinding, ResumeAccount};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{
    EnvMap, GuardConfig, ProcessIdentity, SessionId, SpawnAdmission, SpawnRetention, StopSpawn,
};
use minicode_protocol::HarnessId;

pub const NATIVE_PLACE: &str = "default";

pub type StopOccupant = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

#[derive(Clone)]
pub enum OccupantOwner {
    SessionTurn {
        session_id: SessionId,
        stop: StopOccupant,
    },
    TextRun {
        run_id: String,
        label: String,
        stop: StopOccupant,
    },
    Cli {
        id: String,
        label: String,
        stop: StopOccupant,
    },
    Probe {
        id: String,
        label: String,
        stop: StopOccupant,
    },
    Catalog {
        id: String,
        label: String,
        stop: StopOccupant,
    },
    SelfUpdate {
        id: String,
        stop: StopOccupant,
    },
}

impl fmt::Debug for OccupantOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OccupantOwner")
            .field("key", &self.key())
            .field("label", &self.label())
            .finish_non_exhaustive()
    }
}

impl OccupantOwner {
    pub fn new_id() -> String {
        uuid::Uuid::now_v7().to_string()
    }

    pub fn key(&self) -> String {
        match self {
            OccupantOwner::SessionTurn { session_id, .. } => session_id.0.clone(),
            OccupantOwner::TextRun { run_id, .. } => format!("text-run:{run_id}"),
            OccupantOwner::Cli { id, .. } => format!("account-cli:{id}"),
            OccupantOwner::Probe { id, .. } => format!("probe:{id}"),
            OccupantOwner::Catalog { id, .. } => format!("catalog:{id}"),
            OccupantOwner::SelfUpdate { id, .. } => format!("self-update:{id}"),
        }
    }

    pub fn label(&self) -> String {
        match self {
            OccupantOwner::SessionTurn { session_id, .. } => format!("session {session_id}"),
            OccupantOwner::TextRun { label, .. }
            | OccupantOwner::Cli { label, .. }
            | OccupantOwner::Probe { label, .. }
            | OccupantOwner::Catalog { label, .. } => label.clone(),
            OccupantOwner::SelfUpdate { .. } => "harness self-update".to_owned(),
        }
    }

    pub fn stop(&self) -> StopOccupant {
        match self {
            OccupantOwner::SessionTurn { stop, .. }
            | OccupantOwner::TextRun { stop, .. }
            | OccupantOwner::Cli { stop, .. }
            | OccupantOwner::Probe { stop, .. }
            | OccupantOwner::Catalog { stop, .. }
            | OccupantOwner::SelfUpdate { stop, .. } => stop.clone(),
        }
    }
}

pub trait AccountGatePort: Send + Sync {
    fn maintenance_stamp(&self) -> Option<String> {
        None
    }

    fn google_resume_account(&self) -> BoxFuture<'_, Result<Option<ResumeAccount>, BackendError>> {
        Box::pin(async { Ok(None) })
    }

    fn bind<'a>(
        &'a self,
        base: &'a GuardConfig,
        harness: HarnessId,
        place: Option<&'a str>,
        owner: OccupantOwner,
    ) -> BoxFuture<'a, Result<(Option<AccountBinding>, GuardConfig), BackendError>>;

    fn guard(&self, base: &GuardConfig, harness: HarnessId, owner: OccupantOwner) -> GuardConfig;
}

pub async fn run_workflow<T, F, Fut>(
    gate: Option<&dyn AccountGatePort>,
    base: &GuardConfig,
    harness: HarnessId,
    owner: impl FnOnce(StopOccupant) -> OccupantOwner,
    work: F,
) -> Option<T>
where
    F: FnOnce(GuardConfig) -> Fut,
    Fut: Future<Output = T>,
{
    let Some(gate) = gate else {
        return Some(work(base.clone()).await);
    };
    let (control, done) = RunControl::new(CancellationToken::new());
    let done = Arc::new(done);
    let guard = held_until_exit(gate.guard(base, harness, owner(control.stop())), &done);
    let ended = tokio::select! {
        biased;
        () = control.cancel().cancelled() => None,
        value = work(guard) => Some(value),
    };
    drop(done);
    ended
}

fn held_until_exit(guard: GuardConfig, done: &Arc<RunDone>) -> GuardConfig {
    let Some(admission) = guard.admission else {
        return guard;
    };
    GuardConfig {
        guard_exe: guard.guard_exe,
        admission: Some(Arc::new(HoldingRunDone {
            admission,
            done: Arc::clone(done),
        })),
    }
}

struct HoldingRunDone {
    admission: Arc<dyn SpawnAdmission>,
    done: Arc<RunDone>,
}

impl SpawnAdmission for HoldingRunDone {
    fn admit(&self, env: &EnvMap, cwd: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
        let retention = self.admission.admit(env, cwd)?;
        Ok(Box::new(RetentionHoldingRunDone {
            retention,
            _done: Arc::clone(&self.done),
        }))
    }
}

struct RetentionHoldingRunDone {
    retention: Box<dyn SpawnRetention>,
    _done: Arc<RunDone>,
}

impl SpawnRetention for RetentionHoldingRunDone {
    fn started(&mut self, process: ProcessIdentity, stop: StopSpawn) {
        self.retention.started(process, stop);
    }

    fn exited(self: Box<Self>) {
        self.retention.exited();
    }
}

pub fn stopped() -> BackendError {
    BackendError::new(
        ErrorCode::Cancelled,
        "an account change stopped this before it finished; try again",
    )
    .retryable()
}

#[derive(Clone)]
pub struct RunControl {
    cancel: CancellationToken,
    done: watch::Receiver<bool>,
}

pub struct RunDone(watch::Sender<bool>);

impl Drop for RunDone {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

impl RunControl {
    pub fn new(cancel: CancellationToken) -> (RunControl, RunDone) {
        let (done, watching) = watch::channel(false);
        (
            RunControl {
                cancel,
                done: watching,
            },
            RunDone(done),
        )
    }

    pub fn cancel(&self) -> &CancellationToken {
        &self.cancel
    }

    pub async fn finished(&self) {
        let mut done = self.done.clone();
        let _ = done.wait_for(|done| *done).await;
    }

    pub fn stop(&self) -> StopOccupant {
        let control = self.clone();
        Arc::new(move || {
            let control = control.clone();
            async move {
                control.cancel.cancel();
                control.finished().await;
            }
            .boxed()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotationRequest {
    pub operation_id: String,
    pub provider: minicode_protocol::accounts::AccountProvider,
    pub place_id: String,
    pub from_account_id: String,
    pub to_account_id: String,
    pub session_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RotationPreparation {
    pub ready: bool,
    pub blockers: Vec<minicode_protocol::accounts::RotationBlocker>,
    pub next_resume_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationOutcome {
    Switched,
    NotSwitched,
    Superseded,
    Unknown,
}

pub trait RotationSessions: Send + Sync {
    fn changes(&self) -> watch::Receiver<()>;
    fn pending(&self) -> BoxFuture<'_, Result<Vec<RotationRequest>, BackendError>>;
    fn prepare(
        &self,
        request: RotationRequest,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>>;
    fn finish(
        &self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>>;
    fn refusals(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        credential: String,
    ) -> BoxFuture<'_, Result<Vec<String>, BackendError>>;
    fn rotation_models(
        &self,
        _provider: minicode_protocol::accounts::AccountProvider,
        _place_id: String,
        _refused_only: bool,
    ) -> BoxFuture<'_, Result<Vec<String>, BackendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn explain(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        reasons: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(), BackendError>>;
    fn rotation_off(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> BoxFuture<'_, Result<(), BackendError>>;
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use tokio::sync::oneshot;

    use super::*;

    #[derive(Default)]
    struct OwnerGate {
        owner: Mutex<Option<OccupantOwner>>,
    }

    impl OwnerGate {
        fn stop(&self) -> StopOccupant {
            self.owner.lock().unwrap().as_ref().expect("a guard").stop()
        }
    }

    impl AccountGatePort for OwnerGate {
        fn bind<'a>(
            &'a self,
            _base: &'a GuardConfig,
            _harness: HarnessId,
            _place: Option<&'a str>,
            _owner: OccupantOwner,
        ) -> BoxFuture<'a, Result<(Option<AccountBinding>, GuardConfig), BackendError>> {
            unreachable!("a workflow takes a guard, never a binding")
        }

        fn guard(
            &self,
            base: &GuardConfig,
            _harness: HarnessId,
            owner: OccupantOwner,
        ) -> GuardConfig {
            *self.owner.lock().unwrap() = Some(owner);
            GuardConfig {
                guard_exe: base.guard_exe.clone(),
                admission: Some(Arc::new(Admit)),
            }
        }
    }

    struct Admit;

    impl SpawnAdmission for Admit {
        fn admit(
            &self,
            _env: &EnvMap,
            _cwd: &Path,
        ) -> Result<Box<dyn SpawnRetention>, BackendError> {
            Ok(Box::new(Held))
        }
    }

    struct Held;

    impl SpawnRetention for Held {
        fn started(&mut self, _process: ProcessIdentity, _stop: StopSpawn) {}

        fn exited(self: Box<Self>) {}
    }

    fn base() -> GuardConfig {
        GuardConfig {
            guard_exe: PathBuf::from("/nonexistent/guard"),
            admission: None,
        }
    }

    fn admitted(guard: &GuardConfig) -> Box<dyn SpawnRetention> {
        let admission = guard.admission.as_ref().expect("an admission");
        admission
            .admit(&EnvMap::default(), Path::new("/"))
            .expect("admitted")
    }

    #[tokio::test]
    async fn a_stopped_workflow_is_finished_only_once_its_closing_process_is_gone() {
        let gate = Arc::new(OwnerGate::default());
        let (spawned, process) = oneshot::channel();
        let run = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                let owner = |stop| OccupantOwner::Probe {
                    id: OccupantOwner::new_id(),
                    label: "probe".to_owned(),
                    stop,
                };
                run_workflow(
                    Some(&*gate),
                    &base(),
                    HarnessId::new("codex"),
                    owner,
                    |guard| {
                        let retention = admitted(&guard);
                        async move {
                            assert!(spawned.send(retention).is_ok(), "the test listens");
                            std::future::pending::<()>().await;
                        }
                    },
                )
                .await
            }
        });
        let retention = process.await.expect("the step started its process");
        let (exit, exited) = oneshot::channel::<()>();
        let closing = tokio::spawn(async move {
            exited.await.expect("the test exits the process");
            retention.exited();
        });
        let mut stopping = gate.stop()();
        assert!((&mut stopping).now_or_never().is_none());
        assert_eq!(run.await.expect("the run ends"), None);
        assert!(
            (&mut stopping).now_or_never().is_none(),
            "the owner stop returned while the stopped step's process was still closing"
        );
        exit.send(()).expect("the process is closing");
        closing.await.expect("the process exits");
        stopping.await;
    }

    #[tokio::test]
    async fn a_stopped_workflow_whose_process_exited_is_finished_once_it_ends() {
        let gate = Arc::new(OwnerGate::default());
        let (started, step) = oneshot::channel();
        let run = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                let owner = |stop| OccupantOwner::Catalog {
                    id: OccupantOwner::new_id(),
                    label: "catalog".to_owned(),
                    stop,
                };
                run_workflow(
                    Some(&*gate),
                    &base(),
                    HarnessId::new("codex"),
                    owner,
                    |guard| {
                        admitted(&guard).exited();
                        async move {
                            started.send(()).expect("the test listens");
                            std::future::pending::<()>().await;
                        }
                    },
                )
                .await
            }
        });
        step.await.expect("the step ran");
        let mut stopping = gate.stop()();
        assert!((&mut stopping).now_or_never().is_none());
        assert_eq!(run.await.expect("the run ends"), None);
        assert_eq!(stopping.now_or_never(), Some(()));
    }
}
