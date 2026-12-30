use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use minicode_accounts::Provider;
use minicode_accounts::env::AccountsEnv;
use minicode_accounts::gate::AccountGate;
use minicode_accounts::places::existing_place;
use minicode_context::cli::{CliPlace, CliPlaces, CliStop};
use minicode_context::history::{ClaudeHistory, ClaudePlaceRoot};
use minicode_context::notes::NotesService;
use minicode_context::{
    ContextModule, ContextParts, ContextService, HarnessCommands, ProjectFiles, ProjectFolders,
    SessionContextSource,
};
use minicode_harness::admission::{NATIVE_PLACE, OccupantOwner, run_workflow, stopped};
use minicode_harness::api::{Capabilities, CatalogContext, Harness, HarnessError, NativeCommand};
use minicode_harness::data_folders::DataFolders;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, EnvMap, GuardConfig, SessionId};
use minicode_platform::store::Store;
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::settings::SettingsService;
use minicode_sessions::api::{SessionLauncher, read};
use minicode_sessions::ports::{PromptContext, PromptPreparer};

pub(crate) struct ContextDeps {
    pub settings: SettingsService,
    pub files: Arc<dyn ProjectFiles>,
    pub store: Store,
    pub harnesses: Vec<Arc<dyn Harness>>,
    pub launcher: Arc<dyn SessionLauncher>,
    pub clock: Clock,
    pub home: PathBuf,
    pub variables: EnvMap,
    pub folders: DataFolders,
    pub user_umask: u32,
    pub blobs: Arc<dyn BlobStore>,
    pub accounts: ContextAccounts,
}

pub(crate) struct ContextAccounts {
    pub gate: AccountGate,
    pub env: Arc<AccountsEnv>,
}

pub(crate) fn context(
    deps: ContextDeps,
) -> (Arc<ContextModule>, Arc<dyn PromptPreparer>, NotesService) {
    let sessions = Arc::new(SessionContexts {
        store: deps.store.clone(),
    });
    let claude = deps
        .harnesses
        .iter()
        .find(|harness| harness.history().is_some())
        .cloned();
    let history = claude.map(|claude| {
        let places = Arc::new(ClaudePlaces {
            env: Arc::clone(&deps.accounts.env),
        });
        ClaudeHistory::new(claude, places)
    });
    let cli = Arc::new(LeasedCli {
        launcher: Arc::clone(&deps.launcher),
        gate: deps.accounts.gate,
        user_umask: deps.user_umask,
    });
    let integrations: Arc<[Arc<dyn Harness>]> = deps.harnesses.clone().into();
    let harnesses = Arc::new(LaunchedHarnesses {
        harnesses: deps
            .harnesses
            .into_iter()
            .map(|harness| (harness.descriptor().id, harness))
            .collect(),
        launcher: deps.launcher,
    });
    let notes = NotesService::new(deps.store, deps.clock, Some(deps.home.clone()), deps.blobs);
    let service = ContextService::new(ContextParts {
        settings: deps.settings,
        files: deps.files,
        sessions: Arc::clone(&sessions) as Arc<dyn SessionContextSource>,
        projects: sessions,
        harnesses,
        notes: notes.clone(),
        home: Some(deps.home),
        cli,
        variables: deps.variables,
        integrations,
        history,
        folders: Some(deps.folders),
    });
    (
        ContextModule::new(service.clone()),
        Arc::new(service),
        notes,
    )
}

struct SessionContexts {
    store: Store,
}

impl SessionContextSource for SessionContexts {
    fn context<'a>(
        &'a self,
        owner: AppId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<PromptContext, BackendError>> {
        async move {
            let summary = read::summary(&self.store, owner, id)
                .await?
                .ok_or_else(|| {
                    BackendError::new(
                        ErrorCode::NotFound,
                        format!("Session {} was not found", id.0),
                    )
                    .with_reason("session_not_found")
                })?;
            Ok(PromptContext {
                harness: summary.harness,
                cwd: PathBuf::from(summary.cwd),
                session_id: Some(id.clone()),
                project_id: Some(summary.project_id),
            })
        }
        .boxed()
    }
}

impl ProjectFolders for SessionContexts {
    fn project_cwd<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<PathBuf, BackendError>> {
        async move { Ok(PathBuf::from(read::project(&self.store, id).await?.cwd)) }.boxed()
    }
}

struct LaunchedHarnesses {
    harnesses: BTreeMap<HarnessId, Arc<dyn Harness>>,
    launcher: Arc<dyn SessionLauncher>,
}

impl HarnessCommands for LaunchedHarnesses {
    fn capabilities(&self, id: HarnessId) -> Option<Capabilities> {
        let harness = self.harnesses.get(&id)?;
        Some(harness.descriptor().capabilities.clone())
    }

    fn replaces_file_skills(&self, id: HarnessId) -> bool {
        self.harnesses
            .get(&id)
            .and_then(|harness| harness.commands())
            .is_none_or(|commands| commands.replaces_file_skills())
    }

    fn discover<'a>(
        &'a self,
        id: HarnessId,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<NativeCommand>, BackendError>> {
        async move {
            let Some(commands) = self
                .harnesses
                .get(&id)
                .and_then(|harness| harness.commands())
            else {
                return Ok(Vec::new());
            };
            let place = self.launcher.text_run_place(id).await?;
            let discover = |guard: GuardConfig| async move {
                let ctx = CatalogContext {
                    binary: place.binary,
                    env: place.env,
                    cwd: cwd.to_owned(),
                    guard,
                    state_dir: place.state_dir,
                };
                commands.discover(ctx).await
            };
            let owner = |stop| OccupantOwner::Probe {
                id: OccupantOwner::new_id(),
                label: format!("{} command list", id.as_str()),
                stop,
            };
            let discovered = run_workflow(self.launcher.gate(), &place.guard, id, owner, discover)
                .await
                .ok_or_else(stopped)?;
            discovered.map_err(|error| match error {
                HarnessError::Refused(refused) => refused,
                error => BackendError::new(
                    ErrorCode::Unavailable,
                    format!("{} can't list its commands: {error}", id.as_str()),
                ),
            })
        }
        .boxed()
    }
}

struct LeasedCli {
    launcher: Arc<dyn SessionLauncher>,
    gate: AccountGate,
    user_umask: u32,
}

impl CliPlaces for LeasedCli {
    fn place<'a>(
        &'a self,
        harness: HarnessId,
        label: &'a str,
        stop: CliStop,
    ) -> BoxFuture<'a, Result<CliPlace, BackendError>> {
        async move {
            let place = self.launcher.text_run_place(harness).await?;
            let owner = OccupantOwner::Cli {
                id: OccupantOwner::new_id(),
                label: label.to_owned(),
                stop,
            };
            let guard = self.gate.guard(&place.guard, harness, owner, None);
            Ok(CliPlace {
                binary: place.binary,
                env: place.env,
                guard,
                user_umask: self.user_umask,
            })
        }
        .boxed()
    }
}

struct ClaudePlaces {
    env: Arc<AccountsEnv>,
}

impl ClaudePlaceRoot for ClaudePlaces {
    fn root(&self) -> BoxFuture<'_, Result<PathBuf, BackendError>> {
        async move { Ok(existing_place(&self.env, Provider::Claude, NATIVE_PLACE).await?) }.boxed()
    }
}
