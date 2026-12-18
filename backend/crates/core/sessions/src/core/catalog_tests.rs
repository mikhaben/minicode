use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use futures::FutureExt;
use minicode_platform::store::ModuleSchema;
use minicode_testkit::ScriptedHarness;

use super::*;
use crate::catalog::Discovered;

struct Source {
    binary: PathBuf,
    harness: Arc<dyn Harness>,
    answers: Mutex<VecDeque<oneshot::Receiver<Discovered>>>,
    stop: CancellationToken,
    calls: AtomicUsize,
    cancelled: Arc<AtomicBool>,
    discovered_in: Mutex<Vec<PathBuf>>,
}

impl Source {
    fn answer(&self) -> oneshot::Sender<Discovered> {
        let (send, answer) = oneshot::channel();
        self.answers.lock().unwrap().push_back(answer);
        send
    }
}

impl CatalogSource for Source {
    fn home(&self) -> Result<PathBuf, BackendError> {
        Ok(self.binary.parent().unwrap().to_owned())
    }
    fn scope<'a>(
        &'a self,
        _: HarnessId,
        _: &'a Path,
        cwd: &'a Path,
        models: &'a mut Vec<AgentModel>,
    ) -> BoxFuture<'a, ()> {
        let mut env = minicode_kernel::EnvMap::default();
        env.0
            .insert("HOME".into(), self.home().unwrap().into_os_string());
        self.harness.scope_models(&env, cwd, models);
        futures::future::ready(()).boxed()
    }
    fn close(&self) -> BoxFuture<'_, ()> {
        self.stop.cancel();
        futures::future::ready(()).boxed()
    }
    fn harnesses(&self) -> Vec<HarnessId> {
        vec![self.harness.descriptor().id]
    }
    fn binary(&self, _: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        futures::future::ready(Ok(self.binary.clone())).boxed()
    }
    fn discover(
        &self,
        _: HarnessId,
        _: PathBuf,
        cwd: PathBuf,
    ) -> BoxFuture<'static, Result<Discovered, BackendError>> {
        self.discovered_in.lock().unwrap().push(cwd);
        self.calls.fetch_add(1, Ordering::Relaxed);
        let answer = self.answers.lock().unwrap().pop_front().unwrap();
        let stop = self.stop.clone();
        let cancelled = Arc::clone(&self.cancelled);
        async move { tokio::select! { biased;
            () = stop.cancelled() => { cancelled.store(true, Ordering::SeqCst); Err(crate::catalog_work::stopping()) },
            answer = answer => Ok(answer.unwrap()),
        } }.boxed()
    }
}

impl SessionLauncher for Source {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        (id == self.harness.descriptor().id).then(|| Arc::clone(&self.harness))
    }
    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![Arc::clone(&self.harness)]
    }
    fn catalog(&self) -> Option<&dyn CatalogSource> {
        Some(self)
    }
    fn open_request(
        &self,
        _: &Session,
        _: Option<ResumeRef>,
        _: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        futures::future::ready(Err(BackendError::new(
            ErrorCode::Unsupported,
            "no session opens",
        )))
        .boxed()
    }
    fn applied_config(&self, _: &Session) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        futures::future::ready(Err(BackendError::new(
            ErrorCode::Unsupported,
            "no session opens",
        )))
        .boxed()
    }
}

struct Links;
impl LinkedItemCheck for Links {
    fn parse(&self, _: &str) -> Option<LinkedWorkItem> {
        None
    }
}

async fn fixture(
    harness: Arc<dyn Harness>,
) -> (tempfile::TempDir, SessionCoreHandle, Arc<Source>, CoreInbox) {
    let root = tempfile::tempdir().unwrap();
    let binary = root.path().join("binary");
    std::fs::write(&binary, "").unwrap();
    let store = Store::open(
        &root.path().join("host.db"),
        &[
            ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "settings",
                schema: minicode_runtime::settings::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: crate::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let fence = WorkFence::open(store.clone()).await.unwrap();
    let source = Arc::new(Source {
        binary,
        harness,
        answers: Mutex::default(),
        stop: CancellationToken::new(),
        calls: AtomicUsize::new(0),
        cancelled: Arc::new(AtomicBool::new(false)),
        discovered_in: Mutex::default(),
    });
    let (core, inbox) = SessionCoreHandle::new(
        store.clone(),
        source.clone(),
        SessionEvents::new(),
        fence,
        Arc::new(Links),
        CoreDeps::default(),
    );
    (root, core, source, inbox)
}

#[tokio::test(start_paused = true)]
async fn core_shutdown_drains_a_refresh_that_outlived_its_stale_response() {
    let (root, core, source, _inbox) = fixture(Arc::new(ScriptedHarness::new(Vec::new()))).await;
    let project = core
        .open_project(root.path().to_string_lossy().into_owned())
        .await
        .unwrap();
    let id = source.harness.descriptor().id;
    let model = AgentModel {
        id: format!("{}:old", id.as_str()),
        harness: id,
        name: "old".into(),
        native_id: None,
        provider: None,
        settings: Vec::new(),
        context_window: None,
    };
    source
        .answer()
        .send(Discovered {
            models: vec![model.clone()],
            listed: vec![model.clone()],
            default: None,
        })
        .unwrap();
    assert_eq!(
        core.catalog(Some(&project.id), None).await.unwrap().models[&id].as_slice(),
        std::slice::from_ref(&model)
    );
    let _held = source.answer();
    let refresh = core.catalogs.refresh(&*source, root.path());
    tokio::pin!(refresh);
    assert!(futures::poll!(&mut refresh).is_pending());
    assert_eq!(
        core.catalog(Some(&project.id), None).await.unwrap().models[&id],
        [model]
    );
    core.shutdown_catalogs().await;
    assert!(source.cancelled.load(Ordering::SeqCst));
    assert!(
        !core
            .catalog(Some(&project.id), None)
            .await
            .unwrap()
            .errors
            .is_empty()
    );
    assert_eq!(source.calls.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn projects_share_the_home_catalog_and_pi_scope_is_read_on_each_answer() {
    let (root, core, source, _inbox) =
        fixture(Arc::from(minicode_integrations::pi::harness())).await;
    let agent = root.path().join(".pi/agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        r#"{"defaultProjectTrust":"always","enabledModels":["vendor/one"]}"#,
    )
    .unwrap();
    let mut projects = Vec::new();
    for name in ["a", "b"] {
        let dir = root.path().join(name);
        std::fs::create_dir_all(dir.join(".pi")).unwrap();
        projects.push(
            core.open_project(dir.to_string_lossy().into_owned())
                .await
                .unwrap(),
        );
    }
    std::fs::write(
        root.path().join("b/.pi/settings.json"),
        r#"{"enabledModels":["vendor/two"]}"#,
    )
    .unwrap();
    let id = source.harness.descriptor().id;
    let models: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| AgentModel {
            id: format!("pi:vendor/{name}"),
            harness: id,
            name: name.into(),
            native_id: Some(format!("vendor/{name}")),
            provider: Some(minicode_protocol::sessions::ModelProvider {
                id: "vendor".into(),
                name: "Vendor".into(),
            }),
            settings: Vec::new(),
            context_window: None,
        })
        .collect();
    source
        .answer()
        .send(Discovered {
            models: models.clone(),
            listed: models.clone(),
            default: None,
        })
        .unwrap();
    assert_eq!(
        core.catalog(Some(&projects[0].id), None)
            .await
            .unwrap()
            .models[&id],
        [models[0].clone()]
    );
    assert_eq!(
        core.catalog(Some(&projects[1].id), None)
            .await
            .unwrap()
            .models[&id],
        [models[1].clone()]
    );
    std::fs::write(
        root.path().join("a/.pi/settings.json"),
        r#"{"enabledModels":["vendor/two"]}"#,
    )
    .unwrap();
    assert_eq!(
        core.catalog(Some(&projects[0].id), None)
            .await
            .unwrap()
            .models[&id],
        [models[1].clone()]
    );
    assert_eq!(
        core.catalog(None, None).await.unwrap().models[&id],
        [models[0].clone()]
    );
    assert_eq!(
        *source.discovered_in.lock().unwrap(),
        [root.path().to_owned()]
    );
    assert_eq!(source.calls.load(Ordering::Relaxed), 1);
    core.shutdown_catalogs().await;
}
