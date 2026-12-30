use minicode_kernel::LogCause;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::tz::TimeZone;
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::adapters::links::MachineLinks;
use super::adapters::session_hooks::{EveryDeletion, KeptByAny};
use super::endpoint::DataDir;
use super::lifecycle::{Lifecycle, StopRequests};
use minicode_accounts::cli::AccountCli;
use minicode_accounts::credits::ResetCredits;
use minicode_accounts::env::AccountsEnv;
use minicode_accounts::gate::AccountGate;
use minicode_accounts::journal::Journal;
use minicode_accounts::leases::AccountLeases;
use minicode_accounts::manager::{AccountsLock, CredentialManager};
use minicode_accounts::notices::Notices;
use minicode_accounts::oauth::{RefreshDeps, Refresher};
use minicode_accounts::occupancy::Occupancy;
use minicode_accounts::operations::{AccountOperations, OperationsDeps, Pool};
use minicode_accounts::reconcile::Reconciler;
use minicode_accounts::restore::restore_parked;
use minicode_accounts::signin::{CODEX_CALLBACK_PORT, SignInService};
use minicode_accounts::store::AccountStore;
use minicode_accounts::usage::{ProviderTokenProbe, UsageService};
use minicode_accounts::{AccountEvents, AccountServices, AccountsModule, Watcher};
use minicode_agents::verifier::AgentGrantVerifier;
use minicode_agents::{AgentsDeps, AgentsModule};
use minicode_artifacts::{ArtifactsModule, ArtifactsService};
use minicode_automations::AutomationsModule;
use minicode_automations::service::{AutomationDeps, AutomationOutcomes, AutomationsService};
use minicode_automations::targets::AutomationWorktrees;
use minicode_automations::zone::HostZone;
use minicode_context::ContextModule;
use minicode_forges::config::ForgeConfig;
use minicode_forges::git_remote::ForgeGit;
use minicode_forges::github::{Github, GithubForge};
use minicode_forges::gitlab::GitlabSource;
use minicode_forges::http::ProviderHttp;
use minicode_forges::{Forges, ForgesModule};
use minicode_git::automation::AutomationWorkspace;
use minicode_git::checkpoints::CheckpointsModule;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_git::module::GitModule;
use minicode_git::worktree_git::GitWorktrees;
use minicode_git::worktrees::WorktreeService;
use minicode_harness::api::{Harness, HarnessRegistry};
use minicode_harness::data_folders::DataFolders;
use minicode_harness::harness_updates::{HarnessUpdatesModule, NpmRegistry};
use minicode_inbox::poller::PollServices;
use minicode_inbox::{InboxDeps, InboxModule};
use minicode_integrations::antigravity;
use minicode_integrations::claude;
use minicode_integrations::codex;
use minicode_integrations::opencode;
use minicode_integrations::pi;
use minicode_jobs::{JobStore, JobsDeps, JobsModule, JobsService};
use minicode_kernel::clock::ZoneSource;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, EnvMap, GuardConfig, testing};
use minicode_minibot::MinibotModule;
use minicode_monitor::{MonitorModule, PlatformGpuReader, SystemStatsSource};
use minicode_naming::{NamingDeps, NamingModule};
use minicode_notifications::NotificationsModule;
use minicode_notifications::service::NotificationService;
use minicode_organization::{Organization, OrganizationModule};
use minicode_platform::http::{HttpClient, HyperHttp, SystemResolver};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_platform::pty;
use minicode_platform::store::Store;
use minicode_plugins::{Badges, PluginTurns, PluginsDeps, PluginsModule};
use minicode_protocol::backend::HarnessInfo;
use minicode_protocol::schema::document_from;
use minicode_protocol::settings::SettingKey;
use minicode_protocol::{AppId, Namespace};
use minicode_push::{PushDeps, PushModule, PushService};
use minicode_remote::RemoteModule;
use minicode_remote::askpass::Askpass;
use minicode_remote::machines::Machines;
use minicode_remote::setup::RemoteService;
use minicode_remote::ssh::SshRunner;
use minicode_remote_agents::{
    RemoteAgentsAutoArchiveKeep, RemoteAgentsDeletions, RemoteAgentsDeps, RemoteAgentsModule,
    RemoteAgentsService, RemoteAgentsStore,
};
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::backend::presentation::Presentation;
use minicode_runtime::backend::{Backend, BootInfo};
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::settings::{KnownIds, SettingsModule, SettingsService};
use minicode_runtime::storage::Storage;
use minicode_runtime::{
    ApiSpec, ClientRequests, Clients, GrantVerifier, ModuleType, Running, TopicItem, WorkFence,
};
use minicode_sessions::agents::{AgentCli, AgentEndpoint};
use minicode_sessions::core::CoreDeps;
use minicode_sessions::launcher::ProcessLauncher;
use minicode_sessions::module::{SessionsDeps, SessionsModule};
use minicode_sessions::ports::{AgentLedger, AutoArchivePolicy, AutoArchiveScope, SettledTurns};
use minicode_terminal::TerminalsModule;
use minicode_terminal::manager::{TerminalDeps, TerminalManager};
use minicode_workspace::WorkspaceModule;
use minicode_workspace::files::FilesService;
use minicode_workspace::search::SearchService;

const MINICODE_AUTO_ARCHIVE: AutoArchivePolicy = AutoArchivePolicy {
    app: AppId::MINICODE,
    days: SettingKey::SessionsAutoArchiveDaysMinicode,
    scope: AutoArchiveScope::Every,
};

pub(crate) const MODULES: &[ModuleType] = &[
    ModuleType::of::<Backend>(),
    ModuleType::of::<SettingsModule>(),
    ModuleType::of::<OrganizationModule>(),
    ModuleType::of::<SessionsModule>(),
    ModuleType::of::<RemoteModule>(),
    ModuleType::of::<WorkspaceModule>(),
    ModuleType::of::<GitModule>(),
    ModuleType::of::<ForgesModule>(),
    ModuleType::of::<NamingModule>(),
    ModuleType::of::<TerminalsModule>(),
    ModuleType::of::<MonitorModule>(),
    ModuleType::of::<InboxModule>(),
    ModuleType::of::<AccountsModule>(),
    ModuleType::of::<ContextModule>(),
    ModuleType::of::<HarnessUpdatesModule>(),
    ModuleType::of::<CheckpointsModule>(),
    ModuleType::of::<AutomationsModule>(),
    ModuleType::of::<ArtifactsModule>(),
    ModuleType::of::<JobsModule>(),
    ModuleType::of::<RemoteAgentsModule>(),
    ModuleType::of::<AgentsModule>(),
    ModuleType::of::<NotificationsModule>(),
    ModuleType::of::<PushModule>(),
    ModuleType::of::<PluginsModule>(),
    ModuleType::of::<MinibotModule>(),
    ModuleType::of::<Lifecycle>(),
    ModuleType::of::<crate::auth::Auth>(),
];

pub fn schemas() -> Vec<minicode_platform::store::ModuleSchema> {
    MODULES
        .iter()
        .filter(|module| !module.schema.is_empty() || !module.migrations.is_empty())
        .map(|module| minicode_platform::store::ModuleSchema {
            id: module.id,
            schema: module.schema,
            migrations: module.migrations,
        })
        .collect()
}

pub(crate) fn api_specs() -> Vec<ApiSpec> {
    MODULES
        .iter()
        .map(|module| (module.api)())
        .chain([crate::transport::api()])
        .collect()
}

pub fn api_document() -> Value {
    let specs = api_specs();
    let methods: Vec<_> = specs.iter().flat_map(|spec| spec.methods.clone()).collect();
    let topics: Vec<_> = specs.iter().flat_map(|spec| spec.topics.clone()).collect();
    let requests: Vec<_> = specs
        .iter()
        .flat_map(|spec| spec.requests.clone())
        .collect();
    document_from(&methods, &topics, &requests)
}

pub(crate) struct Deps {
    pub stop: StopRequests,
    pub boot: Arc<BootInfo>,
    pub store: Store,
    pub clients: Clients,
    pub clock: Clock,
    pub http: Arc<dyn HttpClient>,
    pub data_dir: PathBuf,
    pub guard: GuardConfig,
    pub git: GitRunner,
    pub login: Arc<LoginEnvironment>,
    pub socket: PathBuf,
    pub namespace: Namespace,
    pub fence: WorkFence,
    pub requests: ClientRequests,
    pub blobs: Arc<dyn BlobStore>,
    pub devices: Arc<crate::auth::DeviceStore>,
    pub storage: Storage,
}

pub(crate) struct Composed {
    pub modules: Vec<Arc<dyn Running>>,
    pub grants: Arc<dyn GrantVerifier>,
    pub manager: CredentialManager,
    pub remote: RemoteService,
    pub notifications: NotificationService,
}

fn harnesses() -> Vec<Arc<dyn Harness>> {
    vec![
        Arc::from(claude::harness()),
        Arc::from(codex::harness()),
        Arc::from(opencode::harness()),
        Arc::from(pi::harness()),
        Arc::from(antigravity::harness()),
    ]
}

fn forges(deps: &Deps, home: PathBuf, inherited: &EnvMap) -> (Forges, Github) {
    let stop = CancellationToken::new();
    let git = ForgeGit::new(deps.git.clone(), home, inherited, stop.clone());
    let http = ProviderHttp::new(Arc::clone(&deps.http), deps.clock.clone(), stop.clone());
    let config = ForgeConfig::new(&deps.data_dir);
    let github = Github::new(git.clone(), &deps.data_dir);
    let forges = Forges::new(
        vec![
            Arc::new(GithubForge(github.clone())),
            Arc::new(GitlabSource::new(config, http, git)),
        ],
        stop,
    );
    (forges, github)
}

pub(crate) async fn modules(deps: &Deps) -> Result<Composed, BackendError> {
    let harnesses = harnesses();
    let plugin_place = minicode_harness::binaries::native_place_variables(
        harnesses.iter().map(|harness| harness.descriptor()),
    );
    let registry = HarnessRegistry::new(harnesses.iter().cloned());
    let known = KnownIds {
        harnesses: registry.iter().map(|harness| harness.id).collect(),
    };
    let settings = SettingsService::new(deps.store.clone(), deps.clock.clone(), known.clone());
    let home = testing::user_home()?.ok_or_else(|| {
        BackendError::new(
            ErrorCode::Internal,
            "the daemon has no home folder, so it can't find the CLIs' account folders",
        )
    })?;
    let push = PushService::new(PushDeps {
        store: deps.store.clone(),
        clock: deps.clock.clone(),
        settings: settings.subscribe().await?.1,
        http: Arc::clone(&deps.http),
        clients: deps.clients.clone(),
        directory: Arc::new(super::adapters::push::PairedDevices(Arc::clone(
            &deps.devices,
        ))),
    });
    let notifications = NotificationService::new(
        deps.store.clone(),
        deps.clock.clone(),
        settings.clone(),
        registry.clone(),
    )
    .with_sink(Arc::new(super::adapters::push::PushSink(push.clone())));
    let notices = Notices::new(super::adapters::notices::account_notice_sink(
        notifications.clone(),
        deps.clock.clone(),
    ));
    let (_, folder_settings) = settings.subscribe().await?;
    let folders = DataFolders::new(
        registry.iter(),
        home.clone(),
        deps.login.inherited().clone(),
        Some(folder_settings),
    )
    .with_fixed(opencode::ID, opencode::data_folder)
    .with_fixed(antigravity::ID, antigravity::data_folder);
    let accounts = Arc::new(AccountsEnv {
        folders: folders.clone(),
        home: home.clone(),
        data_dir: deps.data_dir.clone(),
        variables: deps.login.inherited().clone(),
        clock: deps.clock.clone(),
        http: Arc::clone(&deps.http),
        test_mode: testing::test_mode(),
        harnesses: registry.clone(),
    });
    let account_store = AccountStore::new(Arc::clone(&accounts), deps.store.clone());
    let leases = Arc::new(AccountLeases::new(Arc::clone(&accounts)));
    let pool = Pool {
        env: Arc::clone(&accounts),
        store: account_store.clone(),
        journal: Journal::new(deps.store.clone(), deps.clock.clone()),
        occupancy: Occupancy::new(Arc::clone(&accounts), Arc::clone(&leases)),
    };
    let reconciler = Reconciler::new(pool.clone());
    let lock = AccountsLock::new();
    let mut watchers = Vec::new();
    let manager = match deps.namespace {
        Namespace::Dev => {
            let (first, current) = settings.subscribe().await?;
            let (allowed, allowed_rx) = watch::channel(manages_credentials(&first));
            let manager = CredentialManager::start(
                &accounts,
                deps.namespace,
                lock.clone(),
                account_store,
                Arc::new(reconciler.clone()),
                allowed_rx,
            )
            .await?;
            let stop = CancellationToken::new();
            watchers.push(Watcher {
                stop: stop.clone(),
                task: tokio::spawn(follow_manage_credentials(allowed, current, stop)),
            });
            manager
        }
        Namespace::Prod => {
            CredentialManager::start(
                &accounts,
                deps.namespace,
                lock.clone(),
                account_store,
                Arc::new(reconciler.clone()),
                watch::channel(true).1,
            )
            .await?
        }
    };
    restore_parked(&pool, &lock).await;
    let gate = AccountGate::new(Arc::clone(&leases), pool.clone(), manager.clone());
    let launcher = Arc::new(
        ProcessLauncher::new(
            harnesses.clone(),
            settings.clone(),
            Arc::clone(&deps.login),
            deps.guard.clone(),
            deps.data_dir.clone(),
            Some(Arc::new(gate.clone())),
        )
        .with_data_folders(folders.clone())
        .with_catalog_fence(deps.fence.clone()),
    );
    let updates = HarnessUpdatesModule::new(
        &harnesses,
        launcher.binaries(),
        Arc::new(NpmRegistry::new(Arc::clone(&deps.http))),
    );
    let cli = AccountCli::new(gate.clone(), launcher.binaries());
    let account_events = AccountEvents::new();
    let refresher = Refresher::new(RefreshDeps {
        pool: pool.clone(),
        lock: lock.clone(),
        manager: manager.clone(),
        reconciler: reconciler.clone(),
        fence: deps.fence.clone(),
        events: account_events.clone(),
        notices: notices.sink(),
    });
    let ops = AccountOperations::new(OperationsDeps {
        settings: settings.clone(),
        opencode: Arc::new(super::adapters::opencode_keys::OpencodeCredentialStore {
            binaries: launcher.binaries(),
            harness: opencode::ID,
            home: home.clone(),
        }),
        pool,
        reconciler,
        lock: lock.clone(),
        manager: manager.clone(),
        fence: deps.fence.clone(),
        events: account_events.clone(),
        notices: notices.sink(),
        probe: Arc::new(ProviderTokenProbe::new(Arc::clone(&accounts))),
        refresh: Arc::new(refresher.clone()),
    });
    let usage = UsageService::new(cli.clone(), refresher.clone(), deps.store.clone());
    gate.bind_usage(Arc::new(super::adapters::AccountUsageObservations(
        usage.ingress(),
    )));
    let credits = ResetCredits::new(
        cli.clone(),
        deps.fence.clone(),
        deps.store.clone(),
        usage.clone(),
    );
    let codex_port = if testing::test_mode() {
        0
    } else {
        CODEX_CALLBACK_PORT
    };
    let signin = SignInService::new(ops.clone(), codex_port);
    let usage_resets = Arc::new(super::adapters::AccountUsageResets {
        usage: usage.clone(),
        accounts: account_events.clone(),
    });
    let agent_usage = Arc::new(super::adapters::CachedAgentUsage {
        usage: usage.clone(),
        settings: settings.clone(),
        launcher: launcher.clone(),
    });
    let catalog_invalidation = minicode_sessions::catalog::CatalogInvalidation::new(
        &account_events,
        |event| event.provider,
        settings.subscribe().await?.1,
    )
    .with_account_scoped_catalog(antigravity::ID)
    .with_updates(updates.changes());
    let paths = Arc::new(PathLifecycle::new());
    let test_mode = testing::test_mode();
    let terminal_manager = TerminalManager::new(TerminalDeps {
        guard: deps.guard.clone(),
        home: home.clone(),
        login: Arc::clone(&deps.login),
        lifecycle: Arc::clone(&paths),
        fence: deps.fence.clone(),
    });
    let files = FilesService::new(deps.git.clone(), home.clone());
    let (context, preparer, notes) =
        super::adapters::context::context(super::adapters::context::ContextDeps {
            settings: settings.clone(),
            files: Arc::new(super::adapters::WorkspaceProjectFiles::new(files.clone())),
            store: deps.store.clone(),
            harnesses,
            launcher: launcher.clone(),
            clock: deps.clock.clone(),
            home: home.clone(),
            variables: deps.login.inherited().clone(),
            folders,
            user_umask: deps.git.options().user_umask,
            blobs: Arc::clone(&deps.blobs),
            accounts: super::adapters::context::ContextAccounts {
                gate,
                env: accounts,
            },
        });
    let checkpoints = CheckpointService::new(
        &deps.data_dir,
        GitService::new(deps.git.clone(), home.clone()),
        home.clone(),
    );
    let outcomes = AutomationOutcomes::new();
    let automation_targets = Arc::new(outcomes.targets(deps.clock.clone()));
    let plugin_turns = PluginTurns::new();
    let settled: Arc<[Arc<dyn SettledTurns>]> = Arc::new([
        Arc::new(notifications.clone()),
        Arc::new(outcomes.clone()),
        Arc::new(plugin_turns.clone()),
    ]);
    let (forges, github_client) = forges(deps, home.clone(), deps.login.inherited());
    let (naming_queue, naming_requests) = minicode_naming::queue();
    let remote_children_db: Arc<dyn minicode_agents::RemoteChildrenDb> = Arc::new(
        super::adapters::remote_agents::DaemonRemoteChildrenDb::new(deps.clock.clone()),
    );
    let ledger = Arc::new(minicode_agents::ledger::Ledger::with_remote(Arc::clone(
        &remote_children_db,
    )));
    let links = ledger.links();
    let links_tx = ledger.links_sender();
    let artifacts = ArtifactsService::new(
        deps.store.clone(),
        deps.clock.clone(),
        Arc::clone(&ledger) as Arc<dyn AgentLedger>,
    );
    let agent_cli = AgentCli::link(
        DataDir::new(deps.data_dir.clone()).agent_cli(),
        deps.guard.guard_exe.clone(),
    );
    if let Err(error) = agent_cli.ensure() {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "agents.cli_link",
            subsystem = "daemon",
            outcome = "error",
            "cannot link the agent CLI: {error}"
        );
    }
    let organization = Organization::new(deps.store.clone(), &deps.data_dir)
        .with_repository_reader(deps.git.clone());
    let job_store = JobStore::new(deps.store.clone());
    let sessions = SessionsModule::new(SessionsDeps {
        store: deps.store.clone(),
        launcher,
        settings: settings.clone(),
        clients: deps.clients.clone(),
        fence: deps.fence.clone(),
        linked: Arc::new(forges.clone()),
        core: CoreDeps {
            catalog_invalidation,
            worktrees: Some(Arc::new(GitWorktrees(deps.git.clone()))),
            paths: Some(Arc::clone(&paths)),
            checkpoints: Some(Arc::new(checkpoints.clone())),
            preparer: Some(preparer),
            settled,
            naming: Some(Arc::new(naming_queue)),
            usage: Some(usage_resets),
            agents: Some(ledger as Arc<dyn AgentLedger>),
            deletions: Some(Arc::new(EveryDeletion(vec![
                organization.deletions(),
                automation_targets.clone(),
                Arc::new(RemoteAgentsDeletions::new(deps.clock.clone())),
            ]))),
            auto_archive: vec![MINICODE_AUTO_ARCHIVE, minicode_minibot::AUTO_ARCHIVE],
            auto_archive_keep: Some(Arc::new(KeptByAny(vec![
                organization.auto_archive_keep(),
                automation_targets.clone(),
                Arc::new(RemoteAgentsAutoArchiveKeep),
            ]))),
            deliveries: Some(automation_targets),
            active_jobs: Some(Arc::new(super::adapters::jobs::SessionActiveJobs(
                job_store.clone(),
            ))),
            agent_endpoint: Some(AgentEndpoint {
                socket: deps.socket.clone(),
                cli: agent_cli,
            }),
        },
    });
    let accounts_module = AccountsModule::new(
        AccountServices {
            rotation: minicode_accounts::rotation::RotationService::new(
                ops.clone(),
                usage.clone(),
                settings.clone(),
                Arc::new(super::adapters::rotation::SessionRotation(sessions.api())),
            ),

            ops,
            refresher,
            usage,
            credits,
            signin,
            settings: settings.clone(),
            notices,
            watchers,
        },
        account_events,
    );
    let grants: Arc<dyn GrantVerifier> = Arc::new(AgentGrantVerifier::new(sessions.api().grants()));
    let worktrees = WorktreeService::new(
        deps.git.clone(),
        Some(home.clone()),
        sessions.api(),
        Arc::clone(&paths),
        Arc::new(terminal_manager.clone()),
        deps.requests.clone(),
        deps.storage.clone(),
    )
    .with_cleanup(deps.store.clone(), settings.clone(), deps.clock.clone())
    .keeping(Arc::new(AutomationWorktrees::new(deps.store.clone())));
    let naming = NamingModule::new(
        NamingDeps {
            settings: settings.clone(),
            sessions: sessions.api(),
            forges: forges.clone(),
            git: deps.git.clone(),
            paths,
            harnesses: registry.clone(),
        },
        naming_requests,
    );
    let git = GitService::new(deps.git.clone(), home.clone())
        .with_checkout_fence(Arc::new(worktrees.clone()));
    let terminals = TerminalsModule::new(terminal_manager, pty::probe().is_ok());
    let monitor = MonitorModule::new(Arc::new(SystemStatsSource::new(
        home.clone(),
        Arc::new(PlatformGpuReader),
    )));
    let zone: Arc<dyn ZoneSource> = if test_mode {
        Arc::new(TimeZone::UTC)
    } else {
        Arc::new(HostZone::new(std::env::var_os("TZ")))
    };
    let remote_service = RemoteService::new(
        Machines::new(deps.store.clone(), deps.clock.clone()),
        SshRunner::new(
            deps.guard.clone(),
            Arc::clone(&deps.login),
            Askpass::new(
                &deps.data_dir,
                deps.guard.guard_exe.clone(),
                deps.socket.clone(),
            ),
        ),
        Arc::new(super::remote_payload::ReleasePayload::new(
            deps.data_dir.clone(),
            deps.git.clone(),
            option_env!("MINICODE_RELEASE_REPO"),
        )),
        settings.clone(),
        deps.namespace,
    );
    let presentation = Presentation::new();
    let automations = AutomationsService::new(
        AutomationDeps {
            store: deps.store.clone(),
            clock: deps.clock.clone(),
            zone: Arc::clone(&zone),
            sessions: sessions.api(),
            organization: organization.clone(),
            workspace: AutomationWorkspace::new(worktrees.clone()),
            notifications: notifications.clone(),
            settings: settings.clone(),
            remote: Some(Arc::new(MachineLinks(remote_service.clone()))),
            presentation: presentation.clone(),
            forges: forges.clone(),
            known,
            storage: deps.storage.clone(),
        },
        &outcomes,
    );
    let inbox = InboxModule::new(InboxDeps {
        store: deps.store.clone(),
        clock: deps.clock.clone(),
        forges: forges.clone(),
        github: github_client,
        http: Arc::clone(&deps.http),
        resolver: Arc::new(SystemResolver),
        blobs: Arc::clone(&deps.blobs),
        services: PollServices {
            settings: settings.clone(),
            organization: organization.clone(),
            notifications: notifications.clone(),
            events: Arc::new(automations.clone()),
            zone,
        },
    });
    let search = SearchService::new(deps.git.clone(), files.clone());
    let sessions_api = sessions.api();
    let sessions_rows = sessions.api();
    let sessions_changes = sessions.api();
    let badges = Badges::new(
        sessions
            .api()
            .attributes_for(<PluginsModule as minicode_runtime::Module>::ID),
        sessions.api(),
    );
    let plugins = PluginsModule::new(PluginsDeps {
        folder: deps.data_dir.join("plugins"),
        badges: badges.clone(),
        sessions: sessions.api(),
        settings: settings.clone(),
        environment: Arc::new(super::adapters::plugins::PluginCommands::new(
            Arc::clone(&deps.login),
            plugin_place,
            deps.guard.clone(),
            deps.git.options().user_umask,
        )),
        clock: deps.clock.clone(),
        turns: plugin_turns,
    });
    let jobs_service = Arc::new(JobsService::new(JobsDeps {
        store: job_store,
        settings: settings.clone(),
        fence: deps.fence.clone(),
        clock: deps.clock.clone(),
        ports: super::adapters::jobs::ports(
            Arc::clone(&deps.boot),
            sessions.api(),
            remote_service.clone(),
            deps.git.clone(),
        ),
        runtime: Some(minicode_jobs::RunnerRuntime::new(
            deps.data_dir.clone(),
            deps.git.clone(),
            deps.guard.clone(),
            Arc::clone(&deps.login),
            deps.storage.clone(),
        )),
        default_slots: None,
    }));
    let jobs_module = JobsModule::new(Arc::clone(&jobs_service));
    let remote_agents_service = Arc::new(RemoteAgentsService::new(RemoteAgentsDeps {
        store: RemoteAgentsStore::new(deps.store.clone()),
        sessions: sessions.api(),
        settings: settings.clone(),
        fence: deps.fence.clone(),
        clock: deps.clock.clone(),
        git: deps.git.clone(),
        data_dir: deps.data_dir.clone(),
        storage: deps.storage.clone(),
        attributes: sessions
            .api()
            .attributes_for(<RemoteAgentsModule as minicode_runtime::Module>::ID),
        remote: Arc::new(super::adapters::jobs::DaemonRemoteLinks::new(
            Arc::clone(&deps.boot),
            remote_service.clone(),
        )),
        awake: Arc::new(super::adapters::jobs::PlatformAwakeKeeper),
        project_access: Arc::new(
            super::adapters::remote_agents::DaemonProjectMachineAccess::new(
                jobs_service.store().clone(),
            ),
        ),
        outcomes: Arc::new(super::adapters::remote_agents::DaemonRemoteOutcomeWriter),
        pause_check: Arc::new(super::adapters::remote_agents::DaemonRemoteTreePauseCheck),
        links_notify: links_tx,
    }));
    let remote_agents_module = RemoteAgentsModule::new(Arc::clone(&remote_agents_service));
    let agents = AgentsModule::new(AgentsDeps {
        sessions: sessions.api(),
        organization: organization.clone(),
        worktrees: worktrees.clone(),
        notes,
        settings: settings.clone(),
        presentation: presentation.clone(),
        links,
        artifacts: artifacts.clone(),
        models_dir: DataDir::new(deps.data_dir.clone()).models(),
        attributes: sessions
            .api()
            .attributes_for(<AgentsModule as minicode_runtime::Module>::ID),
        badges,
        automations: Arc::new(super::adapters::automations::SessionAutomations {
            automations: automations.clone(),
            sessions: sessions.api(),
        }),
        account_usage: agent_usage,
        machines: Arc::new(super::adapters::machines::DaemonMachines::new(
            Arc::clone(&deps.boot),
            Arc::clone(&monitor),
            remote_service.clone(),
            Arc::clone(&jobs_service),
            Arc::clone(&remote_agents_service),
            sessions.api(),
            deps.storage.clone(),
            deps.fence.clone(),
            deps.clock.clone(),
        )),
        remote_children: Some(Arc::new(
            super::adapters::remote_agents::DaemonAgentRemoteChildren::new(Arc::clone(
                &remote_agents_service,
            )),
        )),
        remote_db: Some(remote_children_db),
        storage: deps.storage.clone(),
        blobs: Arc::clone(&deps.blobs),
    });
    let minibot = MinibotModule::new(
        deps.store.clone(),
        deps.clock.clone(),
        sessions.api(),
        organization.clone(),
        DataDir::new(deps.data_dir.clone()).minibot(),
    );
    let modules: Vec<Arc<dyn Running>> = vec![
        Backend::new(
            Arc::clone(&deps.boot),
            presentation,
            registry.iter().map(HarnessInfo::from).collect(),
            deps.storage.clone(),
        ),
        SettingsModule::new(settings),
        OrganizationModule::new(organization, sessions.api()),
        sessions,
        RemoteModule::new(remote_service.clone()),
        WorkspaceModule::new(files, search),
        GitModule::new(git, worktrees),
        ForgesModule::new(forges, home),
        naming,
        terminals,
        monitor,
        inbox,
        accounts_module,
        context,
        updates,
        CheckpointsModule::new(checkpoints, deps.store.clone()),
        AutomationsModule::new(automations),
        ArtifactsModule::new(artifacts),
        jobs_module,
        remote_agents_module,
        agents,
        NotificationsModule::new(notifications.clone(), sessions_api),
        PushModule::new(
            push,
            Arc::new(super::adapters::push::SessionRows(sessions_rows)),
            Arc::new(super::adapters::push::SessionChanges(sessions_changes)),
        ),
        plugins,
        minibot,
        Arc::new(Lifecycle::new(deps.stop.clone(), deps.fence.clone())),
        crate::auth::Auth::new(Arc::clone(&deps.devices)),
    ];
    if let Err(error) = in_module_order(&modules) {
        manager.stop().await;
        return Err(error);
    }
    Ok(Composed {
        modules,
        grants,
        manager,
        remote: remote_service,
        notifications,
    })
}

pub fn module_ids() -> Vec<&'static str> {
    MODULES.iter().map(|module| module.id).collect()
}

pub async fn composed_module_ids(data_dir: &Path) -> Result<Vec<&'static str>, BackendError> {
    if !testing::test_mode() {
        return Err(BackendError::new(
            ErrorCode::Internal,
            "the module ordering check composes the daemon only in test mode",
        ));
    }
    let failed = |what: &str, error: &dyn std::fmt::Display| {
        BackendError::new(ErrorCode::Internal, format!("cannot {what}: {error}"))
    };
    let store = Store::open(&data_dir.join("host.db"), &schemas())
        .map_err(|error| failed("open the store", &error))?;
    let fence = WorkFence::open(store.clone()).await?;
    let guard = GuardConfig {
        guard_exe: PathBuf::from("minicode-host"),
        admission: None,
    };
    let login = Arc::new(LoginEnvironment::new(None, true));
    let git = GitRunner::with_user_umask(Arc::clone(&login), guard.clone(), 0o022)
        .map_err(|error| failed("set up Git", &error))?;
    let clients = Clients::new();
    let clock = Clock::system();
    let http = HyperHttp::new(true, None).map_err(|error| failed("set up HTTP", &error))?;
    let requests = ClientRequests::new(clients.clone(), clock.clone());
    let blobs: Arc<dyn BlobStore> = Blobs::new(store.clone(), data_dir, clock.clone());
    let devices = Arc::new(crate::auth::DeviceStore::new(store.clone(), clock.clone()));
    let composed = modules(&Deps {
        stop: super::lifecycle::stop_channel().0,
        boot: BootInfo::new("boot".to_owned(), "dev".to_owned(), 0),
        store,
        clients,
        clock,
        http: Arc::new(http),
        data_dir: data_dir.to_owned(),
        guard,
        git,
        login,
        socket: data_dir.join("host.sock"),
        namespace: Namespace::Dev,
        fence,
        requests,
        blobs,
        devices,
        storage: Storage::unmeasured(),
    })
    .await?;
    composed.manager.stop().await;
    Ok(composed.modules.iter().map(|module| module.id()).collect())
}

fn in_module_order(modules: &[Arc<dyn Running>]) -> Result<(), BackendError> {
    let built: Vec<_> = modules.iter().map(|module| module.id()).collect();
    let listed: Vec<_> = MODULES.iter().map(|module| module.id).collect();
    if built == listed {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::Internal,
        format!("the composition built the modules {built:?}, but MODULES lists {listed:?}"),
    ))
}

fn manages_credentials(current: &TopicItem) -> bool {
    current
        .data
        .to_value()
        .get("settings")
        .and_then(|settings| settings.get("accounts.manageCredentials"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

async fn follow_manage_credentials(
    allowed: watch::Sender<bool>,
    mut current: watch::Receiver<TopicItem>,
    stop: CancellationToken,
) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            changed = current.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
        let manages = manages_credentials(&current.borrow_and_update());
        allowed.send_if_modified(|value| std::mem::replace(value, manages) != manages);
    }
}
