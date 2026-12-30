mod child_agents;
mod idle_compaction;
mod idle_parking;

pub(super) mod engine {
    use std::time::Duration;

    pub(crate) use minicode_testkit::session_helpers::parking_clock;

    pub(crate) async fn parking_tick(
        engine: &super::Engine,
        start: tokio::time::Instant,
        at: Duration,
    ) {
        tokio::time::advance(start + at - tokio::time::Instant::now()).await;
        tokio::task::yield_now().await;
        engine.core().rotation_pending().await.unwrap();
    }
}

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_agents::AgentsModule;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{Harness, OpenRequest, ResumeRef, TurnConfig};
use minicode_integrations::claude;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, CommandId, EnvMap};
use minicode_organization::{Organization, OrganizationModule};
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    Block, CommandReceipt, HostProject, HostSession, LinkedWorkItem, RuntimeMode, Session,
    SessionStatus, SessionsCreate, SessionsSend,
};
use minicode_protocol::{AppId, HarnessId, Method, Namespace};
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{
    ClientRequests, Clients, DesktopPresence, Module, ModuleContext, ModuleWorkers, Registry,
    Running, WorkFence, start_modules,
};
use minicode_sessions::SCHEMA as SESSIONS_SCHEMA;
use minicode_sessions::agents::AgentEndpoint;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_sessions::core::{CoreDeps, SessionCoreHandle, SessionLauncher};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::module::{SessionsDeps, SessionsModule};
use minicode_sessions::ports::{Agents, CheckpointHooks, LinkedItemCheck, UsageResets};
use minicode_sessions::store::{SaveEvent, SessionStore};
use minicode_sessions::text_runs::TextRunPlace;
use minicode_testkit::sandbox::Sandbox;
pub(super) use minicode_testkit::session_helpers::{completed, notices, opens, submits, user_ids};
use minicode_testkit::{Call, ScriptedHarness};
use minicode_transcript::apply::ChangedBlocks;
use rusqlite::types::ValueRef;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::support::WAIT;

struct NoLinkedItems;

impl LinkedItemCheck for NoLinkedItems {
    fn parse(&self, _url: &str) -> Option<LinkedWorkItem> {
        None
    }
}

pub(super) async fn run<M: Method>(
    engine: &Engine,
    id: &str,
    session: &str,
    params: Value,
) -> Result<CommandReceipt, BackendError> {
    engine
        .command(
            M::NAME,
            id,
            minicode_testkit::session_helpers::with_session_id(params, session),
        )
        .await
}

pub(super) struct Fixture {
    pub(super) store: Store,
    pub(super) project: HostProject,
    pub(super) sandbox: Sandbox,
}

impl Fixture {
    pub(super) async fn new() -> Fixture {
        Fixture::open(false).await
    }

    pub(super) async fn with_agents() -> Fixture {
        Fixture::open(true).await
    }

    async fn open(agents: bool) -> Fixture {
        let sandbox = Sandbox::new();
        let mut schemas = vec![
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: OrganizationModule::ID,
                schema: OrganizationModule::SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "sessions",
                schema: SESSIONS_SCHEMA,
                migrations: &[],
            },
        ];
        if agents {
            schemas.push(minicode_platform::store::ModuleSchema {
                id: AgentsModule::ID,
                schema: AgentsModule::SCHEMA,
                migrations: &[],
            });
        }
        let store = Store::open(&sandbox.root().join("host.db"), &schemas).unwrap();
        let cwd = sandbox.root().join("project");
        std::fs::create_dir(&cwd).unwrap();
        let project = SessionStore::write(&store, move |tx| {
            let project = SessionStore::add_project(tx, &cwd, "project")?;
            tx.execute(
                "INSERT INTO organization_projects (app, project_id, listed, sort) \
                 VALUES ('minicode', ?1, 1, 0)",
                [&project.id],
            )?;
            Ok(project)
        })
        .await
        .unwrap();
        Fixture {
            store,
            project,
            sandbox,
        }
    }

    pub(super) fn session(&self, id: &str, blocks: Vec<Block>) -> HostSession {
        HostSession {
            app: AppId::MINICODE,
            attributes: Default::default(),
            project_id: self.project.id.clone(),
            revision: 1,
            run_id: None,
            status: SessionStatus::Idle,
            created_at: 100,
            updated_at: 100,
            archived: false,
            archived_at: None,
            archived_by: None,
            seen_at: None,
            checkpoint: None,
            auto_worktree_branch: None,
            session: Session {
                id: id.to_owned(),
                harness: claude::ID,
                model: "claude:test".to_owned(),
                model_settings: BTreeMap::new(),
                runtime_mode: RuntimeMode::Supervised,
                title: "Title".to_owned(),
                cwd: self.project.cwd.clone(),
                busy: false,
                background_tasks: Vec::new(),
                background_agents: 0,
                native_agents: Vec::new(),
                provider_retry: None,
                pending_agent_messages: Vec::new(),
                queued_messages: Vec::new(),
                sending: Vec::new(),
                queue_status: None,
                queue_pause: None,
                uncertain_queue_ids: Vec::new(),
                editing_queued_message_id: None,
                usage_limit: None,
                provider_session_id: None,
                provider_transcript: None,
                handoff: None,
                context: None,
                linked_work_item: None,
                pending_question: None,
                branch: None,
                worktree_cwd: None,
                workspace_mode: None,
                worktree_base: None,
                worktree_removed: false,
                automation_id: None,
                inbox_ask: None,
                blocks: blocks.into_iter().map(Arc::new).collect(),
                parent_session_id: None,
                fallback_disabled: false,
                fallback_models: Vec::new(),
            },
            agent_mode: None,
            objectives: Vec::new(),
        }
    }

    pub(super) async fn save(
        &self,
        value: &HostSession,
        previous: Option<&HostSession>,
        changed: ChangedBlocks,
        event: SaveEvent,
    ) {
        let (value, previous) = (value.clone(), previous.cloned());
        SessionStore::write(&self.store, move |tx| {
            SessionStore::save(tx, &value, previous.as_ref(), &changed, &event, None)
        })
        .await
        .unwrap();
    }

    pub(super) fn settings(&self) -> SettingsService {
        SettingsService::new(
            self.store.clone(),
            Clock::system(),
            crate::support::known_ids(),
        )
    }

    pub(super) async fn find(&self, id: &str) -> Option<HostSession> {
        let id = id.to_owned();
        SessionStore::read(&self.store, move |conn| SessionStore::find(conn, &id))
            .await
            .unwrap()
    }

    pub(super) async fn sql(&self, sql: &str) {
        let sql = sql.to_owned();
        self.store
            .write(move |tx| Ok(tx.execute_batch(&sql)?))
            .await
            .unwrap();
    }

    pub(super) async fn rows(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        let sql = sql.to_owned();
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare(&sql)?;
                let columns = stmt.column_count();
                let rows = stmt.query_map([], |row| {
                    (0..columns)
                        .map(|column| {
                            Ok(match row.get_ref(column)? {
                                ValueRef::Null => None,
                                ValueRef::Integer(n) => Some(n.to_string()),
                                ValueRef::Real(x) => Some(x.to_string()),
                                ValueRef::Text(text) | ValueRef::Blob(text) => {
                                    Some(String::from_utf8_lossy(text).into_owned())
                                }
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .unwrap()
    }
}

pub(super) fn changed(ids: &[&str]) -> ChangedBlocks {
    ChangedBlocks {
        ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        fields: false,
    }
}

pub(super) fn fields() -> ChangedBlocks {
    ChangedBlocks {
        ids: Vec::new(),
        fields: true,
    }
}

struct Launcher {
    harness: ScriptedHarness,
    also: Vec<ScriptedHarness>,
    state_dir: PathBuf,
}

impl SessionLauncher for Launcher {
    fn idle_compaction_stamp(&self, _: &Session) -> Option<String> {
        Some(self.harness.maintenance_stamp())
    }

    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        if id == claude::ID {
            return Some(Arc::new(self.harness.clone()));
        }
        self.also
            .iter()
            .find(|harness| harness.descriptor().id == id)
            .map(|harness| Arc::new(harness.clone()) as Arc<dyn Harness>)
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        std::iter::once(&self.harness)
            .chain(&self.also)
            .map(|harness| Arc::new(harness.clone()) as Arc<dyn Harness>)
            .collect()
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        _owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let request = OpenRequest {
            resume,
            ..minicode_testkit::support::open_request(
                &session.id,
                PathBuf::from(&session.cwd),
                PathBuf::from("scripted"),
                EnvMap::default(),
                TurnConfig::default(),
                self.state_dir.clone(),
                crate::support::guard(),
            )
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

    fn text_run_place(&self, _id: HarnessId) -> BoxFuture<'_, Result<TextRunPlace, BackendError>> {
        let place = TextRunPlace {
            binary: PathBuf::from("scripted"),
            env: EnvMap::default(),
            guard: crate::support::guard(),
            state_dir: self.state_dir.clone(),
        };
        async move { Ok(place) }.boxed()
    }
}

pub(super) struct Started {
    pub(super) module: Arc<SessionsModule>,
    pub(super) organization: Organization,
    pub(super) fence: WorkFence,
    pub(super) clients: Clients,
    pub(super) paths: Arc<PathLifecycle>,
    pub(super) workers: ModuleWorkers,
}

#[derive(Default)]
pub(super) struct Wiring {
    pub(super) settled: Vec<Arc<dyn minicode_sessions::ports::SettledTurns>>,
    pub(super) checkpoints: Option<Arc<dyn CheckpointHooks>>,
    pub(super) paths: Option<Arc<PathLifecycle>>,
    pub(super) usage: Option<Arc<dyn UsageResets>>,
    pub(super) agents: Agents,
    pub(super) settings: Option<SettingsService>,
    pub(super) also: Vec<ScriptedHarness>,
    pub(super) agent_endpoint: Option<AgentEndpoint>,
    pub(super) preparer: Option<Arc<dyn minicode_sessions::ports::PromptPreparer>>,
}

pub(super) async fn start_with(
    fixture: &Fixture,
    launcher: Arc<dyn SessionLauncher>,
    clock: Clock,
    wiring: Wiring,
) -> Started {
    let fence = WorkFence::open(fixture.store.clone()).await.unwrap();
    let clients = Clients::new();
    let settings = wiring.settings.unwrap_or_else(|| fixture.settings());
    let paths = wiring
        .paths
        .unwrap_or_else(|| Arc::new(PathLifecycle::new()));
    let organization = Organization::new(fixture.store.clone(), fixture.sandbox.root());
    let module = SessionsModule::new(SessionsDeps {
        store: fixture.store.clone(),
        launcher,
        settings,
        clients: clients.clone(),
        fence: fence.clone(),
        linked: Arc::new(NoLinkedItems),
        core: CoreDeps {
            paths: Some(Arc::clone(&paths)),
            checkpoints: wiring.checkpoints,
            usage: wiring.usage,
            agents: wiring.agents,
            deletions: Some(organization.deletions()),
            auto_archive_keep: Some(organization.auto_archive_keep()),
            settled: wiring.settled.into(),
            agent_endpoint: wiring.agent_endpoint,
            preparer: wiring.preparer,
            ..CoreDeps::default()
        },
    });
    let organizing = OrganizationModule::new(organization.clone(), module.api());
    let mut registry = Registry::new();
    Arc::clone(&organizing).bind(&mut registry);
    Arc::clone(&module).bind(&mut registry);
    let jobs = registry.take_jobs();
    let ctx = ModuleContext {
        store: fixture.store.clone(),
        fence: fence.clone(),
        clock: clock.clone(),
        data_dir: fixture.sandbox.root().to_owned(),
        namespace: Namespace::Dev,
        desktops: DesktopPresence::watch(&clients),
        requests: ClientRequests::new(clients.clone(), clock.clone()),
        blobs: Blobs::new(fixture.store.clone(), fixture.sandbox.root(), clock),
    };
    let modules: Vec<Arc<dyn Running>> = vec![organizing, module.clone()];
    let workers = start_modules(modules, jobs, ctx, clients.on_attach())
        .await
        .unwrap();
    Started {
        module,
        organization,
        fence,
        clients,
        paths,
        workers,
    }
}

pub(super) fn ctx(id: &str) -> CommandContext {
    CommandContext {
        user_origin: true,
        ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
    }
}

#[allow(dead_code)]
pub(super) struct Engine {
    pub(super) fixture: Fixture,
    pub(super) fence: WorkFence,
    pub(super) clients: Clients,
    pub(super) paths: Arc<PathLifecycle>,
    pub(super) harness: ScriptedHarness,
    pub(super) module: Arc<SessionsModule>,
    pub(super) organization: Organization,
    pub(super) workers: ModuleWorkers,
}

impl Engine {
    pub(super) async fn start(harness: ScriptedHarness) -> Engine {
        Engine::boot(Fixture::new().await, harness, Clock::system()).await
    }

    pub(super) async fn boot(fixture: Fixture, harness: ScriptedHarness, clock: Clock) -> Engine {
        Engine::wired(fixture, harness, clock, Wiring::default()).await
    }

    pub(super) async fn wired(
        fixture: Fixture,
        harness: ScriptedHarness,
        clock: Clock,
        mut wiring: Wiring,
    ) -> Engine {
        let launcher = Arc::new(Launcher {
            harness: harness.clone(),
            also: std::mem::take(&mut wiring.also),
            state_dir: fixture.sandbox.root().join("harness"),
        });
        let started = start_with(&fixture, launcher, clock, wiring).await;
        Engine {
            fixture,
            fence: started.fence,
            clients: started.clients,
            paths: started.paths,
            harness,
            module: started.module,
            organization: started.organization,
            workers: started.workers,
        }
    }

    pub(super) async fn stop(self) -> Fixture {
        self.workers.stop().await;
        self.fixture
    }

    pub(super) fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.module.api().events()
    }

    pub(super) fn core(&self) -> &SessionCoreHandle {
        self.module.core()
    }

    pub(super) async fn command(
        &self,
        method: &'static str,
        id: &str,
        params: Value,
    ) -> Result<CommandReceipt, BackendError> {
        self.core().command(method, params, ctx(id)).await
    }

    pub(super) async fn create(&self, id: &str) -> String {
        let params = json!({ "projectId": self.fixture.project.id,
            "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" });
        let receipt = self.command(SessionsCreate::NAME, id, params).await;
        receipt.unwrap().session_id
    }

    pub(super) async fn send(
        &self,
        session: &str,
        id: &str,
        text: &str,
    ) -> Result<CommandReceipt, BackendError> {
        let params = json!({ "sessionId": session, "text": text });
        self.command(SessionsSend::NAME, id, params).await
    }

    pub(super) async fn until(
        &self,
        session: &str,
        what: &str,
        done: impl Fn(&HostSession) -> bool,
    ) -> HostSession {
        let mut events = self.events();
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            if let Some(value) = self.fixture.find(session).await
                && done(&value)
            {
                return value;
            }
            if tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_err()
            {
                let last = self.fixture.find(session).await;
                panic!("{what}: not within {WAIT:?}; the session is {last:#?}");
            }
        }
    }

    pub(super) async fn calls_until(
        &self,
        what: &str,
        done: impl Fn(&[Call]) -> bool,
    ) -> Vec<Call> {
        minicode_testkit::session_helpers::calls_until(&self.harness, what, done).await
    }
}

pub(super) async fn saved_at(
    events: &mut broadcast::Receiver<SessionEvent>,
    session: &str,
    revision: u64,
    ready: impl AsyncFn() -> bool,
) {
    let mut expired = minicode_testkit::session_helpers::wall_deadline(WAIT);
    let mut last = None;
    loop {
        let event = tokio::select! {
            event = events.recv() => event.unwrap(),
            _ = &mut expired => panic!(
                "{session} wasn't saved at revision {revision} or later in the expected state \
                 within {WAIT:?}; the last revision seen was {last:?}"
            ),
        };
        if let SessionEvent::Changed {
            session_id,
            revision: saved,
            ..
        } = event
            && session_id.0 == session
        {
            last = Some(saved);
            if saved >= revision && ready().await {
                return;
            }
        }
    }
}
