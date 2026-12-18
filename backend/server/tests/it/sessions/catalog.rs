use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::AgentModel;
use minicode_sessions::catalog::CatalogSource;
use minicode_sessions::catalog::Catalogs;
use minicode_sessions::catalog::Discovered;
use minicode_sessions::catalog::Listed;

use crate::support::sandbox::Sandbox;

type Answer = Result<Discovered, String>;

#[derive(Default)]
struct Source {
    binaries: Mutex<HashMap<HarnessId, PathBuf>>,
    answers: Mutex<HashMap<HarnessId, VecDeque<Answer>>>,
    always: Mutex<HashMap<HarnessId, Answer>>,
    calls: Mutex<HashMap<HarnessId, usize>>,
}

impl Source {
    fn binary_at(&self, id: HarnessId, path: &Path) {
        self.binaries.lock().unwrap().insert(id, path.to_owned());
    }

    fn answer(&self, id: HarnessId, models: Result<Vec<AgentModel>, String>) {
        self.answer_discovered(id, models.map(every));
    }

    fn answer_discovered(&self, id: HarnessId, answer: Answer) {
        self.answers
            .lock()
            .unwrap()
            .entry(id)
            .or_default()
            .push_back(answer);
    }

    fn always(&self, id: HarnessId, models: Result<Vec<AgentModel>, String>) {
        self.always.lock().unwrap().insert(id, models.map(every));
    }

    fn calls(&self, id: HarnessId) -> usize {
        self.calls.lock().unwrap().get(&id).copied().unwrap_or(0)
    }
}

impl CatalogSource for Source {
    fn harnesses(&self) -> Vec<HarnessId> {
        vec![HarnessId::new("claude"), HarnessId::new("codex")]
    }

    fn binary(&self, id: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        let binary = self.binaries.lock().unwrap().get(&id).cloned();
        async move {
            binary.filter(|path| path.is_file()).ok_or_else(|| {
                BackendError::new(ErrorCode::Unavailable, "not installed")
                    .with_reason("harness_not_installed")
            })
        }
        .boxed()
    }

    fn discover(
        &self,
        id: HarnessId,
        _binary: PathBuf,
        _cwd: PathBuf,
    ) -> BoxFuture<'static, Result<Discovered, BackendError>> {
        *self.calls.lock().unwrap().entry(id).or_default() += 1;
        let queued = self
            .answers
            .lock()
            .unwrap()
            .get_mut(&id)
            .and_then(VecDeque::pop_front);
        let answer = queued
            .or_else(|| self.always.lock().unwrap().get(&id).cloned())
            .expect("an answer for the discovery");
        async move { answer.map_err(|message| BackendError::new(ErrorCode::Unavailable, message)) }
            .boxed()
    }
}

fn every(models: Vec<AgentModel>) -> Discovered {
    Discovered {
        listed: models.clone(),
        models,
        default: None,
    }
}

fn model(id: &str) -> AgentModel {
    let (harness, _) = id.split_once(':').unwrap();
    AgentModel {
        id: id.to_owned(),
        harness: if harness == "claude" {
            HarnessId::new("claude")
        } else {
            HarnessId::new("codex")
        },
        name: id.to_owned(),
        native_id: None,
        provider: None,
        settings: Vec::new(),
        context_window: None,
    }
}

fn binary(sandbox: &Sandbox, name: &str) -> PathBuf {
    let path = sandbox.root().join(name);
    std::fs::write(&path, "").unwrap();
    path
}

struct Fixture {
    sandbox: Sandbox,
    source: Source,
    catalogs: Catalogs,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture {
            sandbox: Sandbox::new(),
            source: Source::default(),
            catalogs: Catalogs::new(),
        }
    }

    async fn list(&self, requested: Option<&[HarnessId]>) -> Listed {
        self.catalogs
            .list(&self.source, self.sandbox.root(), requested)
            .await
    }
}

#[tokio::test]
async fn failed_discovery_is_kept_until_background_refresh() {
    let fx = Fixture::new();
    fx.source
        .binary_at(HarnessId::new("codex"), &binary(&fx.sandbox, "codex"));
    fx.source
        .answer(HarnessId::new("codex"), Err("Login required".to_owned()));
    fx.source
        .answer(HarnessId::new("codex"), Ok(vec![model("codex:test")]));
    let first = fx.list(None).await;
    assert_eq!(
        first
            .catalog
            .errors
            .get(&HarnessId::new("codex"))
            .map(String::as_str),
        Some("Login required")
    );
    assert!(first.discovered.is_empty());
    assert_eq!(fx.list(None).await.catalog, first.catalog);
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 1);
    fx.catalogs.refresh(&fx.source, fx.sandbox.root()).await;
    let second = fx.list(None).await;
    assert_eq!(
        second.catalog.models.get(&HarnessId::new("codex")),
        Some(&vec![model("codex:test")])
    );
    assert!(second.discovered.is_empty());
    let kept = fx.list(None).await;
    assert!(kept.discovered.is_empty());
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 2);
}

#[tokio::test]
async fn rediscovers_after_the_binary_changes() {
    let fx = Fixture::new();
    let old = binary(&fx.sandbox, "codex-1");
    let new = binary(&fx.sandbox, "codex-2");
    fx.source.binary_at(HarnessId::new("codex"), &old);
    fx.source
        .answer(HarnessId::new("codex"), Ok(vec![model("codex:old")]));
    fx.source
        .answer(HarnessId::new("codex"), Ok(vec![model("codex:new")]));
    let codex =
        async |fx: &Fixture| fx.list(None).await.catalog.models[&HarnessId::new("codex")].clone();
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    fx.source.binary_at(HarnessId::new("codex"), &new);
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    fx.catalogs.refresh(&fx.source, fx.sandbox.root()).await;
    assert_eq!(codex(&fx).await, vec![model("codex:new")]);
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 2);
}

#[tokio::test(start_paused = true)]
async fn age_does_not_make_requests_rediscover() {
    let fx = Fixture::new();
    fx.source
        .binary_at(HarnessId::new("codex"), &binary(&fx.sandbox, "codex"));
    fx.source
        .answer(HarnessId::new("codex"), Ok(vec![model("codex:old")]));
    fx.source
        .answer(HarnessId::new("codex"), Ok(vec![model("codex:new")]));
    let codex =
        async |fx: &Fixture| fx.list(None).await.catalog.models[&HarnessId::new("codex")].clone();
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    tokio::time::advance(std::time::Duration::from_secs(300)).await;
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    assert_eq!(codex(&fx).await, vec![model("codex:old")]);
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 1);
    fx.catalogs.refresh(&fx.source, fx.sandbox.root()).await;
    assert_eq!(codex(&fx).await, vec![model("codex:new")]);
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 2);
}

#[tokio::test]
async fn finds_a_binary_installed_after_start() {
    let fx = Fixture::new();
    let claude = fx.sandbox.root().join("claude");
    fx.source.binary_at(HarnessId::new("claude"), &claude);
    fx.source
        .always(HarnessId::new("claude"), Ok(vec![model("claude:haiku")]));
    let before = fx.list(Some(&[HarnessId::new("claude")])).await;
    assert_eq!(before.catalog.models.get(&HarnessId::new("claude")), None);
    assert_eq!(before.catalog.errors.get(&HarnessId::new("claude")), None);
    std::fs::write(&claude, "").unwrap();
    let after = fx.list(Some(&[HarnessId::new("claude")])).await;
    assert_eq!(
        after.catalog.models.get(&HarnessId::new("claude")),
        Some(&vec![model("claude:haiku")])
    );
}

#[tokio::test]
async fn discovers_only_requested_harnesses_and_keeps_working_catalogs() {
    let fx = Fixture::new();
    fx.source
        .binary_at(HarnessId::new("codex"), &binary(&fx.sandbox, "codex"));
    fx.source
        .binary_at(HarnessId::new("claude"), &binary(&fx.sandbox, "claude"));
    fx.source
        .always(HarnessId::new("codex"), Err("Login required".to_owned()));
    fx.source
        .always(HarnessId::new("claude"), Ok(vec![model("claude:haiku")]));
    let claude_only = fx.list(Some(&[HarnessId::new("claude")])).await.catalog;
    assert_eq!(
        claude_only.models.keys().copied().collect::<Vec<_>>(),
        [HarnessId::new("claude")]
    );
    assert!(claude_only.errors.is_empty());
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 0);
    for _ in 0..2 {
        let all = fx.list(None).await.catalog;
        assert_eq!(
            all.errors.get(&HarnessId::new("codex")).map(String::as_str),
            Some("Login required")
        );
        assert_eq!(
            all.models.get(&HarnessId::new("claude")),
            Some(&vec![model("claude:haiku")])
        );
    }
    assert_eq!(fx.source.calls(HarnessId::new("codex")), 1);
    assert_eq!(fx.source.calls(HarnessId::new("claude")), 1);
}

#[tokio::test]
async fn clients_get_the_listed_models_and_turns_every_model() {
    let fx = Fixture::new();
    fx.source
        .binary_at(HarnessId::new("codex"), &binary(&fx.sandbox, "codex"));
    fx.source.answer_discovered(
        HarnessId::new("codex"),
        Ok(Discovered {
            models: vec![model("codex:shown"), model("codex:hidden")],
            listed: vec![model("codex:shown")],
            default: Some("codex:shown".to_owned()),
        }),
    );
    let listed = fx.list(None).await;
    assert_eq!(
        listed.catalog.models.get(&HarnessId::new("codex")),
        Some(&vec![model("codex:shown")])
    );
    assert_eq!(
        listed.discovered,
        vec![(
            HarnessId::new("codex"),
            vec![model("codex:shown"), model("codex:hidden")]
        )]
    );
    assert_eq!(
        listed.defaults,
        vec![(HarnessId::new("codex"), "codex:shown".to_owned())]
    );
}

struct Startup {
    source: Source,
    home: PathBuf,
    started: tokio::sync::Notify,
    release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl CatalogSource for Startup {
    fn home(&self) -> Result<PathBuf, BackendError> {
        Ok(self.home.clone())
    }
    fn harnesses(&self) -> Vec<HarnessId> {
        self.source.harnesses()
    }
    fn binary(&self, id: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        self.source.binary(id)
    }
    fn discover(
        &self,
        id: HarnessId,
        binary: PathBuf,
        cwd: PathBuf,
    ) -> BoxFuture<'static, Result<Discovered, BackendError>> {
        assert_eq!(cwd, self.home);
        let answer = self.source.discover(id, binary, cwd);
        let release = self.release.lock().unwrap().take().unwrap();
        self.started.notify_one();
        async move {
            release.await.unwrap();
            answer.await
        }
        .boxed()
    }
}

impl minicode_sessions::core::SessionLauncher for Startup {
    fn harness(&self, id: HarnessId) -> Option<std::sync::Arc<dyn minicode_harness::api::Harness>> {
        self.registered()
            .into_iter()
            .find(|harness| harness.descriptor().id == id)
    }
    fn registered(&self) -> Vec<std::sync::Arc<dyn minicode_harness::api::Harness>> {
        vec![
            std::sync::Arc::from(minicode_integrations::claude::harness()),
            std::sync::Arc::from(minicode_integrations::codex::harness()),
        ]
    }
    fn catalog(&self) -> Option<&dyn CatalogSource> {
        Some(self)
    }
    fn open_request(
        &self,
        _: &minicode_protocol::sessions::Session,
        _: Option<minicode_harness::api::ResumeRef>,
        _: minicode_harness::admission::OccupantOwner,
    ) -> BoxFuture<'_, Result<minicode_harness::api::OpenRequest, BackendError>> {
        futures::future::ready(Err(BackendError::new(ErrorCode::Unsupported, "no turns"))).boxed()
    }
    fn applied_config(
        &self,
        _: &minicode_protocol::sessions::Session,
    ) -> BoxFuture<'_, Result<minicode_sessions::core::configure::AppliedConfig, BackendError>>
    {
        futures::future::ready(Err(BackendError::new(ErrorCode::Unsupported, "no turns"))).boxed()
    }
}

#[tokio::test]
async fn module_start_warms_available_harnesses_and_publishes_without_a_list_request() {
    use crate::support::test_module::WAIT;
    use minicode_runtime::{CallContext, ClientInfo, TopicStep, Via};
    let fixture = super::Fixture::new().await;
    let source = Source::default();
    source.binary_at(
        HarnessId::new("claude"),
        &binary(&fixture.sandbox, "claude"),
    );
    source.answer(HarnessId::new("claude"), Ok(vec![model("claude:ready")]));
    let (release, held) = tokio::sync::oneshot::channel();
    let launcher = std::sync::Arc::new(Startup {
        source,
        home: fixture.sandbox.home().to_owned(),
        started: tokio::sync::Notify::new(),
        release: Mutex::new(Some(held)),
    });
    let started = tokio::time::timeout(
        WAIT,
        super::start_with(
            &fixture,
            launcher.clone(),
            minicode_kernel::Clock::system(),
            super::Wiring::default(),
        ),
    )
    .await
    .unwrap();
    tokio::time::timeout(WAIT, launcher.started.notified())
        .await
        .unwrap();
    assert_eq!(launcher.source.calls(HarnessId::new("claude")), 1);
    assert_eq!(launcher.source.calls(HarnessId::new("codex")), 0);
    let ctx = CallContext {
        client: ClientInfo {
            id: minicode_kernel::ClientId("catalog-client".into()),
            kind: minicode_protocol::ClientKind::Desktop,
            name: "test".into(),
            app: Some(minicode_protocol::AppId::MINICODE),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 1,
        env: None,
        grant: None,
        command_id: None,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    let (snapshot, mut stream) = started
        .registry
        .topic_entry("models.changed")
        .unwrap()
        .handler
        .open(ctx, serde_json::json!({}), None)
        .await
        .unwrap();
    assert_eq!(snapshot.data, serde_json::json!({"harnesses": []}));
    release.send(()).unwrap();
    let Some(TopicStep::Event(event)) = tokio::time::timeout(WAIT, stream.next()).await.unwrap()
    else {
        panic!("missing model change");
    };
    assert_eq!(event.data, serde_json::json!({"harnesses": ["claude"]}));
    let listed = started.module.core().catalog(None, None).await.unwrap();
    assert_eq!(
        listed.models[&HarnessId::new("claude")],
        [model("claude:ready")]
    );
    assert!(!listed.models.contains_key(&HarnessId::new("codex")));
    assert_eq!(launcher.source.calls(HarnessId::new("claude")), 1);
    started.workers.stop().await;
}

#[tokio::test]
async fn models_list_answers_unchanged_to_its_digest_and_a_read_without_have_sees_no_new_field() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use crate::transport::{Raw, req, with_have};
    use minicode_protocol::{Outcome, ServerFrame};
    use serde_json::{Value, json};

    let daemon = Daemon::start(DaemonOptions::default());
    let socket = tokio::net::UnixStream::connect(daemon.endpoint().socket)
        .await
        .unwrap();
    let mut raw = Raw::over(Box::new(socket)).await;
    raw.hello("models-have").await;
    let list = |id| req(id, "models.list", json!({ "harnesses": [] }), None);
    raw.send(&list(1)).await;
    let plain = raw.frame().await;
    let ServerFrame::Res {
        outcome: Outcome::Ok(catalog),
        digest: None,
        unchanged: None,
        ..
    } = &plain
    else {
        panic!("a read without have answers as before: {plain:?}");
    };
    raw.send(&with_have(list(2), "")).await;
    let ServerFrame::Res {
        outcome: Outcome::Ok(same),
        digest: Some(digest),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a read with an empty have gets its digest");
    };
    assert_eq!(&same, catalog);
    raw.send(&with_have(list(3), &digest)).await;
    assert_eq!(
        raw.frame().await,
        ServerFrame::Res {
            id: 3,
            outcome: Outcome::Ok(Value::Null),
            digest: Some(digest),
            unchanged: Some(true),
        }
    );
    raw.send(&with_have(list(4), "stale")).await;
    assert!(matches!(
        raw.frame().await,
        ServerFrame::Res { outcome: Outcome::Ok(ref fresh), unchanged: None, .. } if fresh == catalog
    ));
}
