use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_harness::admission::{AccountGatePort, OccupantOwner};
use minicode_harness::api::AccountBinding;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{
    EnvMap, GuardConfig, ProcessIdentity, SpawnAdmission, SpawnRetention, StopSpawn,
};
use minicode_protocol::HarnessId;
use minicode_runtime::{WorkFence, WorkKind};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

const WORK_CATALOG: WorkKind = WorkKind::new("catalog");

#[derive(Default)]
struct Jobs {
    closing: bool,
    tasks: Vec<JoinHandle<()>>,
}

#[derive(Default)]
pub(crate) struct CatalogWork {
    jobs: Arc<Mutex<Jobs>>,
    stop: CancellationToken,
    draining: tokio::sync::Mutex<()>,
    fence: Option<WorkFence>,
}

impl CatalogWork {
    pub(crate) fn new(fence: WorkFence) -> Self {
        Self {
            fence: Some(fence),
            ..Self::default()
        }
    }

    pub(crate) fn run<T: Send + 'static>(
        &self,
        id: HarnessId,
        base: GuardConfig,
        gate: Option<Arc<dyn AccountGatePort>>,
        work: impl FnOnce(
            GuardConfig,
            Option<Arc<dyn AccountGatePort>>,
        ) -> BoxFuture<'static, Result<T, BackendError>>
        + Send
        + 'static,
    ) -> BoxFuture<'static, Result<T, BackendError>> {
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        if jobs.closing {
            return futures::future::ready(Err(stopping())).boxed();
        }
        let (reply, result) = oneshot::channel();
        let probe = Arc::new(Probe {
            jobs: Arc::clone(&self.jobs),
            processes: Mutex::new(Vec::new()),
        });
        let stop = self.stop.clone();
        let fence = self.fence.clone();
        jobs.tasks.retain(|task| !task.is_finished());
        let task = async move {
            let lease = match fence {
                Some(fence) => {
                    let admitted = tokio::select! { biased;
                        () = stop.cancelled() => Err(stopping()),
                        lease = fence.admit(WORK_CATALOG, id.as_str()) => lease,
                    };
                    match admitted {
                        Ok(lease) => Some(lease),
                        Err(error) => {
                            let _ = reply.send(Err(error));
                            return;
                        }
                    }
                }
                None => None,
            };
            let guard = if gate.is_none() {
                probe.guard(base)
            } else {
                base
            };
            let gate = gate.map(|inner| {
                Arc::new(ProbeGate {
                    inner,
                    probe: Arc::clone(&probe),
                }) as Arc<dyn AccountGatePort>
            });
            let operation = AssertUnwindSafe(async { work(guard, gate).await }).catch_unwind();
            let answer = tokio::select! { biased;
                () = stop.cancelled() => Err(stopping()),
                answer = operation => answer.unwrap_or_else(|_| Err(BackendError::new(ErrorCode::Internal, "catalog workflow panicked"))),
            };
            let _ = reply.send(answer);
            let processes = std::mem::take(
                &mut *probe
                    .processes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            );
            for process in processes {
                if let Err(error) = process().await {
                    tracing::error!(event = "sessions.catalog_cleanup", harness = id.as_str(), outcome = "unconfirmed", error_kind = ?error.code);
                }
            }
            drop(lease);
        };
        jobs.tasks.push(tokio::spawn(task.in_current_span()));
        async move { result.await.unwrap_or_else(|_| Err(stopping())) }.boxed()
    }

    pub(crate) async fn close(&self) {
        let _draining = self.draining.lock().await;
        let tasks = {
            let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            jobs.closing = true;
            self.stop.cancel();
            std::mem::take(&mut jobs.tasks)
        };
        for task in tasks {
            if task.await.is_err() {
                tracing::error!(
                    event = "sessions.catalog_cleanup",
                    outcome = "unconfirmed",
                    error_kind = "task_join"
                );
            }
        }
    }
}

pub(crate) fn stopping() -> BackendError {
    BackendError::new(ErrorCode::Cancelled, "model catalog is stopping")
        .with_reason("backend_stopping")
}

struct Probe {
    jobs: Arc<Mutex<Jobs>>,
    processes: Mutex<Vec<StopSpawn>>,
}

impl Probe {
    fn guard(self: &Arc<Self>, base: GuardConfig) -> GuardConfig {
        GuardConfig {
            guard_exe: base.guard_exe,
            admission: Some(Arc::new(Admission {
                probe: Arc::clone(self),
                inner: base.admission,
            })),
        }
    }
}

struct ProbeGate {
    inner: Arc<dyn AccountGatePort>,
    probe: Arc<Probe>,
}

impl AccountGatePort for ProbeGate {
    fn bind<'a>(
        &'a self,
        base: &'a GuardConfig,
        harness: HarnessId,
        place: Option<&'a str>,
        owner: OccupantOwner,
    ) -> BoxFuture<'a, Result<(Option<AccountBinding>, GuardConfig), BackendError>> {
        async move {
            let (binding, guard) = self.inner.bind(base, harness, place, owner).await?;
            Ok((binding, self.probe.guard(guard)))
        }
        .boxed()
    }
    fn guard(&self, base: &GuardConfig, harness: HarnessId, owner: OccupantOwner) -> GuardConfig {
        self.probe.guard(self.inner.guard(base, harness, owner))
    }
}

struct Admission {
    probe: Arc<Probe>,
    inner: Option<Arc<dyn SpawnAdmission>>,
}

impl SpawnAdmission for Admission {
    fn admit(&self, env: &EnvMap, cwd: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
        let jobs = self
            .probe
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if jobs.closing {
            return Err(stopping());
        }
        let inner = self
            .inner
            .as_ref()
            .map(|inner| inner.admit(env, cwd))
            .transpose()?;
        Ok(Box::new(Retention {
            probe: Arc::clone(&self.probe),
            inner,
        }))
    }
}

struct Retention {
    probe: Arc<Probe>,
    inner: Option<Box<dyn SpawnRetention>>,
}

impl SpawnRetention for Retention {
    fn started(&mut self, identity: ProcessIdentity, stop: StopSpawn) {
        self.probe
            .processes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&stop));
        if let Some(inner) = &mut self.inner {
            inner.started(identity, stop);
        }
    }
    fn exited(mut self: Box<Self>) {
        if let Some(inner) = self.inner.take() {
            inner.exited();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PassThrough;

    impl AccountGatePort for PassThrough {
        fn bind<'a>(
            &'a self,
            base: &'a GuardConfig,
            _: HarnessId,
            _: Option<&'a str>,
            _: OccupantOwner,
        ) -> BoxFuture<'a, Result<(Option<AccountBinding>, GuardConfig), BackendError>> {
            futures::future::ready(Ok((None, base.clone()))).boxed()
        }
        fn guard(&self, base: &GuardConfig, _: HarnessId, _: OccupantOwner) -> GuardConfig {
            base.clone()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_account_gate_that_preserves_admission_is_wrapped_only_once() {
        let work = CatalogWork::default();
        let id = HarnessId::new("test");
        work.run(
            id,
            GuardConfig {
                guard_exe: "unused".into(),
                admission: None,
            },
            Some(Arc::new(PassThrough)),
            move |base, gate| {
                async move {
                    let owner = OccupantOwner::Probe {
                        id: "test".into(),
                        label: "test".into(),
                        stop: Arc::new(|| futures::future::ready(()).boxed()),
                    };
                    let guard = gate.unwrap().guard(&base, id, owner);
                    let retained = guard
                        .admission
                        .unwrap()
                        .admit(&EnvMap::default(), Path::new("/unused"))?;
                    drop(retained);
                    Ok(())
                }
                .boxed()
            },
        )
        .await
        .unwrap();
        work.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_unconfirmed_cleanup_ends_the_work_and_still_stops_the_rest() {
        use minicode_platform::store::{ModuleSchema, Store};
        use minicode_runtime::fence::ReserveOutcome;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store).await.unwrap();
        let work = CatalogWork::new(fence.clone());
        let stopped = Arc::new(AtomicBool::new(false));
        let next = Arc::clone(&stopped);
        work.run(
            HarnessId::new("test"),
            GuardConfig {
                guard_exe: "unused".into(),
                admission: None,
            },
            None,
            move |guard, _| {
                async move {
                    let admission = guard.admission.unwrap();
                    let identity = ProcessIdentity {
                        pid: 4242,
                        pgid: 4242,
                        started_at: "1.000000".into(),
                    };
                    let mut unknown = admission.admit(&EnvMap::default(), Path::new("/unused"))?;
                    unknown.started(
                        identity.clone(),
                        Arc::new(|| {
                            futures::future::ready(Err(BackendError::new(
                                ErrorCode::Internal,
                                "cannot confirm the tree is gone",
                            )))
                            .boxed()
                        }),
                    );
                    let mut known = admission.admit(&EnvMap::default(), Path::new("/unused"))?;
                    known.started(
                        identity,
                        Arc::new(move || {
                            next.store(true, Ordering::SeqCst);
                            futures::future::ready(Ok(())).boxed()
                        }),
                    );
                    Ok(())
                }
                .boxed()
            },
        )
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(60), work.close())
            .await
            .expect("close waits on nothing that can't end");
        assert!(stopped.load(Ordering::SeqCst));
        assert_eq!(
            fence.reserve("next").await.unwrap(),
            ReserveOutcome::Reserved
        );
    }
}
