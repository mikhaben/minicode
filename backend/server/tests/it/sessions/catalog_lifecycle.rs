use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc as blocking};

use futures::poll;
use minicode_forges::Forges;
use minicode_harness::api::Harness;
use minicode_integrations::claude;
use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity, SpawnAdmission, SpawnRetention};
use minicode_platform::process::LoginEnvironment;
use minicode_runtime::{Clients, Module, WorkFence};
use minicode_sessions::catalog::CatalogSource;
use minicode_sessions::core::CoreDeps;
use minicode_sessions::launcher::ProcessLauncher;
use minicode_sessions::module::{SessionsDeps, SessionsModule};
use minicode_testkit::scenario::{LOG_ENV, SCENARIO_ENV};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::Fixture;
use crate::support::test_module::WAIT;

struct Gate {
    reached: Mutex<Option<oneshot::Sender<()>>>,
    release: Mutex<blocking::Receiver<()>>,
}

struct Held(Arc<Gate>);

impl SpawnAdmission for Held {
    fn admit(&self, _: &EnvMap, _: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
        Ok(Box::new(Held(Arc::clone(&self.0))))
    }
}

impl SpawnRetention for Held {
    fn started(&mut self, _: ProcessIdentity, _: minicode_kernel::StopSpawn) {}
    fn exited(self: Box<Self>) {
        self.0
            .reached
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        tokio::task::block_in_place(|| self.0.release.lock().unwrap().recv().unwrap());
    }
}

struct Release(blocking::Sender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_stop_drains_successful_claude_cleanup_without_delaying_the_answer() {
    let fixture = Fixture::new().await;
    let fence = WorkFence::open(fixture.store.clone()).await.unwrap();
    let (reached, cleanup) = oneshot::channel();
    let (release, held) = blocking::channel();
    let release = Release(release);
    let gate = Arc::new(Gate {
        reached: Mutex::new(Some(reached)),
        release: Mutex::new(held),
    });
    let mut env = fixture.sandbox.env();
    let scenario =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios/claude/22-catalog.jsonl");
    env.0.insert(SCENARIO_ENV.into(), scenario.into_os_string());
    env.0.insert(
        LOG_ENV.into(),
        fixture.sandbox.root().join("catalog.log").into_os_string(),
    );
    let launcher = Arc::new(
        ProcessLauncher::new(
            vec![Arc::from(claude::harness()) as Arc<dyn Harness>],
            fixture.settings(),
            Arc::new(LoginEnvironment::inherited_only(env)),
            GuardConfig {
                guard_exe: PathBuf::from(crate::support::HOST),
                admission: Some(Arc::new(Held(gate))),
            },
            fixture.sandbox.root().join("state"),
            None,
        )
        .with_catalog_fence(fence.clone()),
    );
    let module = SessionsModule::new(SessionsDeps {
        store: fixture.store.clone(),
        launcher: launcher.clone(),
        settings: fixture.settings(),
        clients: Clients::new(),
        fence: fence.clone(),
        linked: Arc::new(Forges::new(Vec::new(), CancellationToken::new())),
        core: CoreDeps::default(),
    });
    let discovery = launcher.discover(
        claude::ID,
        PathBuf::from(crate::support::FAKE),
        fixture.sandbox.root().to_owned(),
    );
    let answer = tokio::spawn(discovery);
    tokio::time::timeout(WAIT, cleanup).await.unwrap().unwrap();
    let models = tokio::time::timeout(WAIT, answer)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!models.models.is_empty());
    assert_eq!(
        fence
            .running()
            .await
            .unwrap()
            .get(minicode_runtime::WorkKind::new("catalog")),
        1
    );
    assert!(matches!(
        fence.reserve(&"a".repeat(64)).await.unwrap(),
        minicode_runtime::fence::ReserveOutcome::Declined { .. }
    ));
    let stopping = module.stop();
    tokio::pin!(stopping);
    let pending = poll!(&mut stopping).is_pending();
    drop(release);
    if pending {
        tokio::time::timeout(WAIT, stopping).await.unwrap();
    }
    assert!(
        pending,
        "sessions shutdown returned before checked catalog cleanup finished"
    );
    assert_eq!(fence.running().await.unwrap().total(), 0);
    assert!(
        launcher
            .discover(
                claude::ID,
                PathBuf::from(crate::support::FAKE),
                fixture.sandbox.root().to_owned()
            )
            .await
            .is_err()
    );
}
