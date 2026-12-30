mod apps;
mod archive;
mod attributes;
mod auto_archive;
mod binaries;
mod blocks;
mod catalog;
mod catalog_lifecycle;
mod checkpoints;
mod child_agents;
mod children;
mod continuity;
mod discard;
mod engine;
mod env;
mod fork;
mod golden;
mod handover;
mod held_banner;
mod history;
mod host;
mod idle_compaction;
mod idle_parking;
mod intents;
mod joined_rotation;
mod latency;
mod launcher;
mod lifecycle;
mod list_resume;
mod models;
mod native_agents;
mod objectives;
mod projects;
mod queue;
mod queue_move;
mod receipts;
mod recovery;
mod reports;
mod reset;
mod rotation;
pub(crate) mod scripts;
mod seen;
mod select_worktree;
mod sending;
mod stale_interrupts;
mod store;
mod summary;
mod sync;
mod text_runs;
mod topics;
mod usage_limit;
mod usage_limit_recovery;
mod usage_resume;
mod usage_resume_edge_cases;
mod usage_resume_setting;
mod wake;
mod window;
mod work_items;
mod worktrees;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_agents::AgentsModule;
use minicode_client::{Client, ClientOptions, Endpoint};
use minicode_forges::Forges;
use minicode_forges::git_remote::ForgeGit;
use minicode_forges::github::{Github, GithubForge};
use minicode_git::worktree_git::GitWorktrees;
use minicode_git::worktrees::WorktreeService;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{
    Harness, HarnessEvent, HarnessRegistry, HarnessSignal, OpenRequest, ResumeRef, TurnConfig,
    TurnInput, TurnOutcome,
};
use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
use minicode_integrations::claude;
use minicode_kernel::Clock;
use minicode_kernel::CommandId;
use minicode_kernel::EnvMap;
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_naming::{NamingDeps, NamingModule};
use minicode_organization::{Organization, OrganizationModule};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    Block, CommandReceipt, HostProject, HostSession, NoticeKind, RequestId, RuntimeMode, Session,
    SessionStatus, SessionsCreate, SessionsSend,
};
use minicode_protocol::{AppId, ClientKind, HarnessId, Method, Namespace};
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::paths::{PathLifecycle, TerminalsInPath};
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{
    ClientRequests, Clients, DesktopPresence, Module, ModuleContext, ModuleWorkers, Registry,
    Running, WorkFence, start_modules,
};
use minicode_sessions::SCHEMA as SESSIONS_SCHEMA;
use minicode_sessions::agents::AgentEndpoint;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::core::CoreDeps;
use minicode_sessions::core::SessionCoreHandle;
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_sessions::decide::CommandContext;
use minicode_sessions::module::SessionsDeps;
use minicode_sessions::module::SessionsModule;
use minicode_sessions::ports::SessionWorktrees;
use minicode_sessions::ports::UsageResets;
use minicode_sessions::ports::{Agents, CheckpointHooks};
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;
use minicode_sessions::text_runs::TextRunPlace;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use minicode_transcript::apply::ChangedBlocks;
use rusqlite::types::ValueRef;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::client::SchemaCheck;
use crate::support::sandbox::Sandbox;
use crate::support::test_module::WAIT;
pub use blocks::{assistant, user};
pub use host::Host;

pub(super) fn completed() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    })
}

pub(super) fn submits(calls: &[Call]) -> Vec<&TurnInput> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { input, .. } => Some(input),
            _ => None,
        })
        .collect()
}

pub(super) fn ask_approval(request: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ApprovalRequested {
        request_id: RequestId(request.to_owned()),
        title: "Run a command?".to_owned(),
        kind: None,
        call_id: None,
        preview: None,
    }))
}

pub(super) fn awaits_approval(value: &HostSession) -> bool {
    value.session.blocks.iter().any(|block| match &**block {
        Block::Tool(tool) => tool
            .approval
            .as_ref()
            .is_some_and(|approval| approval.decided.is_none()),
        Block::Approval(approval) => approval.decided.is_none(),
        _ => false,
    })
}

pub(super) fn opens(calls: &[Call]) -> Vec<&OpenRequest> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request),
            _ => None,
        })
        .collect()
}

pub(super) fn refused(result: Result<CommandReceipt, BackendError>) -> (ErrorCode, Option<String>) {
    let error = result.expect_err("the command was admitted");
    (error.code, error.reason)
}

pub(super) async fn run<M: Method>(
    engine: &Engine,
    id: &str,
    session: &str,
    mut params: Value,
) -> Result<CommandReceipt, BackendError> {
    params["sessionId"] = json!(session);
    engine.command(M::NAME, id, params).await
}

pub(super) fn user_ids(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.id.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn said(value: &HostSession) -> String {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Assistant(assistant) => Some(assistant.text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn notices(value: &HostSession) -> Vec<(String, Option<NoticeKind>)> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) => Some((system.text.clone(), system.notice)),
            _ => None,
        })
        .collect()
}

pub(super) async fn turn_state(fixture: &Fixture, session: &str) -> Option<String> {
    let rows = fixture
        .rows(&format!(
            "SELECT turn_state FROM sessions WHERE id = '{session}'"
        ))
        .await;
    rows[0][0].clone()
}

pub struct Fixture {
    pub store: Store,
    pub project: HostProject,
    pub sandbox: Sandbox,
}

impl Fixture {
    pub async fn new() -> Fixture {
        Fixture::open(false).await
    }

    pub async fn with_agents() -> Fixture {
        Fixture::open(true).await
    }

    pub async fn with_accounts() -> Fixture {
        Self::open_schemas(false, true).await
    }

    async fn open(agents: bool) -> Fixture {
        Self::open_schemas(agents, false).await
    }

    async fn open_schemas(agents: bool, accounts: bool) -> Fixture {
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
        if accounts {
            schemas.push(minicode_platform::store::ModuleSchema {
                id: minicode_accounts::AccountsModule::ID,
                schema: minicode_accounts::AccountsModule::SCHEMA,
                migrations: &[],
            });
        }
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

    pub fn session(&self, id: &str, blocks: Vec<Block>) -> HostSession {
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

    pub async fn save(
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

    pub fn settings(&self) -> SettingsService {
        SettingsService::new(
            self.store.clone(),
            Clock::system(),
            crate::support::known_ids(),
        )
    }

    pub async fn find(&self, id: &str) -> Option<HostSession> {
        let id = id.to_owned();
        SessionStore::read(&self.store, move |conn| SessionStore::find(conn, &id))
            .await
            .unwrap()
    }

    pub async fn sql(&self, sql: &str) {
        let sql = sql.to_owned();
        self.store
            .write(move |tx| Ok(tx.execute_batch(&sql)?))
            .await
            .unwrap();
    }

    pub async fn rows(&self, sql: &str) -> Vec<Vec<Option<String>>> {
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

pub fn changed(ids: &[&str]) -> ChangedBlocks {
    ChangedBlocks {
        ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        fields: false,
    }
}

pub fn fields() -> ChangedBlocks {
    ChangedBlocks {
        ids: Vec::new(),
        fields: true,
    }
}

pub fn next(value: &HostSession, edit: impl FnOnce(&mut HostSession)) -> HostSession {
    let mut next = value.clone();
    next.revision += 1;
    edit(&mut next);
    next
}

pub struct Launcher {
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
            ..crate::support::requests::open_request(
                &session.id,
                PathBuf::from(&session.cwd),
                PathBuf::from("scripted"),
                EnvMap::default(),
                TurnConfig::default(),
                self.state_dir.clone(),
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

pub struct Started {
    pub module: Arc<SessionsModule>,
    pub organization: Organization,
    pub fence: WorkFence,
    pub clients: Clients,
    pub paths: Arc<PathLifecycle>,
    pub registry: Registry,
    workers: ModuleWorkers,
}

#[derive(Default)]
pub struct Wiring {
    pub settled: Vec<Arc<dyn minicode_sessions::ports::SettledTurns>>,
    pub checkpoints: Option<Arc<dyn CheckpointHooks>>,
    pub git: Option<GitRunner>,
    pub paths: Option<Arc<PathLifecycle>>,
    pub forges: Option<Forges>,
    pub usage: Option<Arc<dyn UsageResets>>,
    pub agents: Agents,
    pub settings: Option<SettingsService>,
    pub also: Vec<ScriptedHarness>,
    pub agent_endpoint: Option<AgentEndpoint>,
    pub preparer: Option<Arc<dyn minicode_sessions::ports::PromptPreparer>>,
    pub auto_archive: Vec<minicode_sessions::ports::AutoArchivePolicy>,
    pub auto_archive_keep: Option<Arc<dyn minicode_sessions::ports::AutoArchiveKeep>>,
}

pub async fn start_module(
    fixture: &Fixture,
    harness: &ScriptedHarness,
    clock: Clock,
    mut wiring: Wiring,
) -> Started {
    let launcher = Arc::new(Launcher {
        harness: harness.clone(),
        also: std::mem::take(&mut wiring.also),
        state_dir: fixture.sandbox.root().join("harness"),
    });
    start_with(fixture, launcher, clock, wiring).await
}

pub async fn start_with(
    fixture: &Fixture,
    launcher: Arc<dyn SessionLauncher>,
    clock: Clock,
    wiring: Wiring,
) -> Started {
    let fence = WorkFence::open(fixture.store.clone()).await.unwrap();
    let clients = Clients::new();
    let settings = wiring.settings.unwrap_or_else(|| fixture.settings());
    let harnesses = HarnessRegistry::new(launcher.registered());
    let wired_forges = wiring.forges.is_some();
    let forges = wiring
        .forges
        .unwrap_or_else(|| Forges::new(Vec::new(), CancellationToken::new()));
    let paths = wiring
        .paths
        .unwrap_or_else(|| Arc::new(PathLifecycle::new()));
    let worktrees = wiring
        .git
        .clone()
        .map(|git| Arc::new(GitWorktrees(git)) as Arc<dyn SessionWorktrees>);
    let git = wiring.git.unwrap_or_else(|| sandbox_git(&fixture.sandbox));
    let linked = if wired_forges {
        forges.clone()
    } else {
        Forges::new(
            vec![Arc::new(GithubForge(Github::new(
                ForgeGit::new(
                    git.clone(),
                    fixture.sandbox.home().to_owned(),
                    &EnvMap::default(),
                    CancellationToken::new(),
                ),
                fixture.sandbox.root(),
            )))],
            CancellationToken::new(),
        )
    };
    let (naming_queue, naming_requests) = minicode_naming::queue();
    let organization = Organization::new(fixture.store.clone(), fixture.sandbox.root());
    let module = SessionsModule::new(SessionsDeps {
        store: fixture.store.clone(),
        launcher,
        settings: settings.clone(),
        clients: clients.clone(),
        fence: fence.clone(),
        linked: Arc::new(linked),
        core: CoreDeps {
            worktrees,
            paths: Some(Arc::clone(&paths)),
            checkpoints: wiring.checkpoints,
            naming: Some(Arc::new(naming_queue)),
            usage: wiring.usage,
            agents: wiring.agents,
            deletions: Some(organization.deletions()),
            auto_archive: wiring.auto_archive,
            auto_archive_keep: wiring
                .auto_archive_keep
                .or_else(|| Some(organization.auto_archive_keep())),
            settled: wiring.settled.into(),
            agent_endpoint: wiring.agent_endpoint,
            preparer: wiring.preparer,
            ..CoreDeps::default()
        },
    });
    let naming = NamingModule::new(
        NamingDeps {
            settings,
            sessions: module.api(),
            forges,
            git,
            paths: Arc::clone(&paths),
            harnesses,
        },
        naming_requests,
    );
    let organizing = OrganizationModule::new(organization.clone(), module.api());
    let mut registry = Registry::new();
    Arc::clone(&organizing).bind(&mut registry);
    Arc::clone(&module).bind(&mut registry);
    Arc::clone(&naming).bind(&mut registry);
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
    let modules: Vec<Arc<dyn Running>> = vec![organizing, module.clone(), naming];
    let workers = start_modules(modules, jobs, ctx, clients.on_attach())
        .await
        .unwrap();
    Started {
        module,
        organization,
        fence,
        clients,
        paths,
        registry,
        workers,
    }
}

fn sandbox_git(sandbox: &Sandbox) -> GitRunner {
    let mut env = sandbox.env();
    env.0.extend(
        sandbox
            .isolated_git()
            .into_iter()
            .map(|(key, value)| (key.into(), value)),
    );
    let guard = crate::support::guard();
    GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        guard,
        0o022,
    )
    .unwrap()
}

pub fn ctx(id: &str) -> CommandContext {
    CommandContext {
        user_origin: true,
        ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
    }
}

pub struct Engine {
    pub fixture: Fixture,
    pub fence: WorkFence,
    pub clients: Clients,
    pub paths: Arc<PathLifecycle>,
    pub harness: ScriptedHarness,
    pub module: Arc<SessionsModule>,
    pub organization: Organization,
    pub workers: ModuleWorkers,
}

impl Engine {
    pub async fn start(harness: ScriptedHarness) -> Engine {
        Engine::boot(Fixture::new().await, harness, Clock::system()).await
    }

    pub async fn boot(fixture: Fixture, harness: ScriptedHarness, clock: Clock) -> Engine {
        Engine::boot_with(fixture, harness, clock, None).await
    }

    pub async fn boot_with(
        fixture: Fixture,
        harness: ScriptedHarness,
        clock: Clock,
        checkpoints: Option<Arc<dyn CheckpointHooks>>,
    ) -> Engine {
        let wiring = Wiring {
            checkpoints,
            ..Wiring::default()
        };
        Engine::wired(fixture, harness, clock, wiring).await
    }

    pub async fn wired(
        fixture: Fixture,
        harness: ScriptedHarness,
        clock: Clock,
        wiring: Wiring,
    ) -> Engine {
        let started = start_module(&fixture, &harness, clock, wiring).await;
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

    pub async fn stop(self) -> Fixture {
        self.workers.stop().await;
        self.fixture
    }

    pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.module.api().events()
    }

    pub fn worktree_service(
        &self,
        git: GitRunner,
        home: Option<PathBuf>,
        terminals: Arc<dyn TerminalsInPath>,
    ) -> WorktreeService {
        WorktreeService::new(
            git,
            home,
            self.module.api(),
            Arc::clone(&self.paths),
            terminals,
            ClientRequests::new(self.clients.clone(), Clock::system()),
            minicode_runtime::storage::Storage::unmeasured(),
        )
    }

    pub fn core(&self) -> &SessionCoreHandle {
        self.module.core()
    }

    pub async fn command(
        &self,
        method: &'static str,
        id: &str,
        params: serde_json::Value,
    ) -> Result<CommandReceipt, BackendError> {
        self.core().command(method, params, ctx(id)).await
    }

    pub async fn create(&self, id: &str) -> String {
        let params = serde_json::json!({ "projectId": self.fixture.project.id,
            "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" });
        let receipt = self.command(SessionsCreate::NAME, id, params).await;
        receipt.unwrap().session_id
    }

    pub async fn send(
        &self,
        session: &str,
        id: &str,
        text: &str,
    ) -> Result<CommandReceipt, BackendError> {
        let params = serde_json::json!({ "sessionId": session, "text": text });
        self.command(SessionsSend::NAME, id, params).await
    }

    pub async fn until(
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

    pub async fn calls_until(&self, what: &str, done: impl Fn(&[Call]) -> bool) -> Vec<Call> {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let calls = self.harness.calls();
            if done(&calls) {
                return calls;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{what}: not within {WAIT:?}; the calls are {calls:#?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

pub async fn saved_at(
    events: &mut broadcast::Receiver<SessionEvent>,
    session: &str,
    revision: u64,
    ready: impl AsyncFn() -> bool,
) {
    let wait = crate::support::daemon::DAEMON_WAIT;
    let (expire, mut expired) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let _ = expire.send(());
    });
    let mut last = None;
    loop {
        let event = tokio::select! {
            event = events.recv() => event.unwrap(),
            _ = &mut expired => panic!(
                "{session} wasn't saved at revision {revision} or later in the expected state \
                 within {wait:?}; the last revision seen was {last:?}"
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

pub(super) async fn next_upsert(
    list: &mut minicode_client::Subscription<minicode_protocol::sessions::SessionsListTopic>,
) -> minicode_protocol::sessions::HostSessionSummary {
    use minicode_client::Step;
    use minicode_protocol::sessions::SessionsListEvent;
    let step = tokio::time::timeout(WAIT, list.next())
        .await
        .expect("the list went quiet")
        .expect("the list closed")
        .unwrap();
    match step {
        Step::Event {
            data: SessionsListEvent::Upsert { session },
            ..
        } => *session,
        other => panic!("expected an upsert, got {other:?}"),
    }
}

pub(super) async fn upserts_until(
    list: &mut minicode_client::Subscription<minicode_protocol::sessions::SessionsListTopic>,
    what: &str,
    done: impl Fn(&minicode_protocol::sessions::HostSessionSummary) -> bool,
) -> Vec<minicode_protocol::sessions::HostSessionSummary> {
    let mut seen = Vec::new();
    loop {
        let summary = tokio::time::timeout(WAIT, next_upsert(list))
            .await
            .unwrap_or_else(|_| panic!("{what}: not within {WAIT:?}; upserts were {seen:#?}"));
        let last = done(&summary);
        seen.push(summary);
        if last {
            return seen;
        }
    }
}
