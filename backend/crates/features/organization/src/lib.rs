mod error;
mod folders;
mod logos;
mod pins;
mod projects;
mod repositories;

use std::panic;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use rusqlite::{Connection, Transaction};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

pub use error::OrganizationError;
pub use folders::Folders;
pub use projects::catalog;

use folders::FoldersHandler;
use logos::ProjectLogos;
use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::history::{
    FoldersAssign, FoldersAssignResult, FoldersDelete, FoldersReorder, FoldersTopic, FoldersUpsert,
};
use minicode_protocol::organization::{PinsSet, PinsTopic};
use minicode_protocol::sessions::{
    HostProject, ProjectIdentity, ProjectLogoSetParams, ProjectUpdateParams, ProjectsAdd,
    ProjectsList, ProjectsLogoClear, ProjectsLogoGet, ProjectsLogoSet, ProjectsOpen,
    ProjectsOpenParams, ProjectsTopic, ProjectsUpdate,
};
use minicode_runtime::{Module, ModuleId, Registrar};
use minicode_sessions::api::{SessionEvent, SessionsApi};
use minicode_sessions::ports::{AutoArchiveKeep, SessionDeletions};
use pins::{Pins, PinsHandler};
use projects::{Change, ProjectsFeeds};

#[derive(Clone)]
pub struct Organization {
    store: Store,
    logos: ProjectLogos,
    projects: ProjectsFeeds,
    repositories: repositories::Repositories,
    folders: Folders,
    pins: Pins,
    listing: Arc<watch::Sender<()>>,
}

impl Organization {
    pub fn new(store: Store, data_dir: &Path) -> Organization {
        let logos = ProjectLogos::new(data_dir.join("project-logos"));
        Organization {
            projects: ProjectsFeeds::new(logos.clone()),
            repositories: repositories::Repositories::default(),
            logos,
            folders: Folders::new(store.clone()),
            pins: Pins::new(store.clone()),
            listing: Arc::new(watch::Sender::new(())),
            store,
        }
    }

    pub fn with_repository_reader(
        mut self,
        git: minicode_platform::process::git::GitRunner,
    ) -> Self {
        self.repositories = repositories::Repositories::new(git);
        self.projects.repositories = self.repositories.clone();
        self
    }

    pub fn folders(&self) -> &Folders {
        &self.folders
    }

    pub fn deletions(&self) -> Arc<dyn SessionDeletions> {
        Arc::new(self.folders.clone())
    }

    pub fn auto_archive_keep(&self) -> Arc<dyn AutoArchiveKeep> {
        Arc::new(self.pins.clone())
    }

    pub async fn listed(&self, app: AppId) -> Result<Vec<HostProject>, BackendError> {
        Ok(read(&self.store, move |conn| {
            projects::listed(conn, app.as_str())
        })
        .await?)
    }

    pub fn listing_changes(&self) -> watch::Receiver<()> {
        self.listing.subscribe()
    }

    pub async fn add(&self, app: AppId, root: HostProject) -> Result<HostProject, BackendError> {
        let organization = self.clone();
        let task = tokio::spawn(
            async move {
                let id = root.id.clone();
                let logos = organization.logos.clone();
                let (mut project, listed) = write(&organization.store, move |tx| {
                    let listed = projects::list(tx, app.as_str(), &id)?;
                    let mut project = projects::project(tx, app.as_str(), &id)?;
                    logos.decorate_one(app.as_str(), &mut project)?;
                    Ok((project, listed))
                })
                .await?;
                if listed {
                    organization.listing.send_replace(());
                }
                organization.projects.published(&organization.store).await;
                organization
                    .repositories
                    .decorate(std::slice::from_mut(&mut project))
                    .await;
                Ok(project)
            }
            .in_current_span(),
        );
        match task.await {
            Ok(result) => result,
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(OrganizationError::Stopping.into()),
        }
    }

    async fn opened(&self, app: AppId, root: HostProject) -> Result<HostProject, BackendError> {
        self.projects.published(&self.store).await;
        self.project(app, root.id).await
    }

    async fn project(&self, app: AppId, id: String) -> Result<HostProject, BackendError> {
        let logos = self.logos.clone();
        let mut project = read(&self.store, move |conn| {
            let mut project = projects::project(conn, app.as_str(), &id)?;
            logos.decorate_one(app.as_str(), &mut project)?;
            Ok(project)
        })
        .await?;
        self.repositories
            .decorate(std::slice::from_mut(&mut project))
            .await;
        Ok(project)
    }

    async fn catalog(&self, app: AppId) -> Result<Vec<HostProject>, BackendError> {
        let logos = self.logos.clone();
        let mut projects = read(&self.store, move |conn| {
            let mut projects = catalog(conn, app.as_str())?;
            logos.decorate(app.as_str(), &mut projects)?;
            Ok(projects)
        })
        .await?;
        self.repositories.decorate(&mut projects).await;
        Ok(projects)
    }

    async fn set_logo(
        &self,
        app: AppId,
        params: ProjectLogoSetParams,
    ) -> Result<HostProject, BackendError> {
        self.project(app, params.project_id.clone()).await?;
        let logos = self.logos.clone();
        let id = params.project_id.clone();
        tokio::task::spawn_blocking(move || {
            logos.set(app.as_str(), &id, params.content_type, &params.data)
        })
        .await
        .map_err(|_| OrganizationError::Stopping)??;
        self.update(
            app,
            ProjectUpdateParams {
                project_id: params.project_id,
                identity: Some(ProjectIdentity::Logo),
                ..ProjectUpdateParams::default()
            },
        )
        .await
    }

    async fn clear_logo(&self, app: AppId, id: String) -> Result<HostProject, BackendError> {
        self.project(app, id.clone()).await?;
        let logos = self.logos.clone();
        let cleared = id.clone();
        tokio::task::spawn_blocking(move || logos.clear(app.as_str(), &cleared))
            .await
            .map_err(|_| OrganizationError::Stopping)??;
        self.projects.published(&self.store).await;
        self.project(app, id).await
    }

    async fn logo(
        &self,
        app: AppId,
        id: String,
    ) -> Result<minicode_protocol::sessions::ProjectLogo, BackendError> {
        self.project(app, id.clone()).await?;
        let logos = self.logos.clone();
        Ok(
            tokio::task::spawn_blocking(move || logos.get(app.as_str(), &id))
                .await
                .map_err(|_| OrganizationError::Stopping)??,
        )
    }

    async fn update(
        &self,
        app: AppId,
        params: ProjectUpdateParams,
    ) -> Result<HostProject, BackendError> {
        let change = Change::of(params)?;
        let logos = self.logos.clone();
        let mut project = write(&self.store, move |tx| {
            let mut project = projects::update(tx, app.as_str(), change)?;
            logos.decorate_one(app.as_str(), &mut project)?;
            Ok(project)
        })
        .await?;
        self.projects.published(&self.store).await;
        self.repositories
            .decorate(std::slice::from_mut(&mut project))
            .await;
        Ok(project)
    }
}

pub struct OrganizationModule {
    organization: Organization,
    sessions: SessionsApi,
    events: Mutex<Option<broadcast::Receiver<SessionEvent>>>,
}

impl OrganizationModule {
    pub fn new(organization: Organization, sessions: SessionsApi) -> Arc<OrganizationModule> {
        let events = sessions.events();
        Arc::new(OrganizationModule {
            organization,
            sessions,
            events: Mutex::new(Some(events)),
        })
    }

    async fn follow(self: Arc<Self>, stop: CancellationToken) {
        let taken = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut events) = taken else {
            return;
        };
        let organization = &self.organization;
        loop {
            let event = tokio::select! {
                () = stop.cancelled() => return,
                event = events.recv() => event,
            };
            match event {
                Ok(SessionEvent::ProjectRegistered { .. }) => {
                    organization.projects.published(&organization.store).await;
                }
                Ok(SessionEvent::Deleted { project_id }) => {
                    organization.pins.wake(Some(project_id.clone()));
                    organization.folders.wake(Some(project_id));
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    organization.projects.published(&organization.store).await;
                    organization.folders.wake(None);
                    organization.pins.wake(None);
                }
                Err(RecvError::Closed) => return,
            }
        }
    }
}

impl Module for OrganizationModule {
    const ID: ModuleId = "organization";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.method::<ProjectsList, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.catalog(app).await
        });
        api.method::<ProjectsOpen, _, _>(|m, ctx, ProjectsOpenParams { cwd, app }| async move {
            let app = ctx.owner(app.as_ref())?;
            let root = m.sessions.open_project(cwd).await?;
            m.organization.opened(app, root).await
        });
        api.method::<ProjectsAdd, _, _>(|m, ctx, ProjectsOpenParams { cwd, app }| async move {
            let app = ctx.owner(app.as_ref())?;
            let root = m.sessions.open_project(cwd).await?;
            m.organization.add(app, root).await
        });
        api.method::<ProjectsUpdate, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.update(app, params).await
        });
        api.method::<ProjectsLogoSet, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.set_logo(app, params).await
        });
        api.method::<ProjectsLogoGet, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.logo(app, params.project_id).await
        });
        api.method::<ProjectsLogoClear, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.clear_logo(app, params.project_id).await
        });
        api.watch_topic::<ProjectsTopic, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            Ok(m.organization
                .projects
                .feed(app)
                .subscribe(&m.organization.store)
                .await?)
        });
        api.method::<FoldersUpsert, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.folders.upsert(app, params.folder).await
        });
        api.method::<FoldersReorder, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization.folders.reorder(app, params).await
        });
        api.method::<FoldersAssign, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization
                .folders
                .assign(
                    app,
                    &params.project_id,
                    &params.session_id,
                    params.folder_id.as_deref(),
                    params.sort,
                )
                .await?;
            Ok(FoldersAssignResult { ok: true })
        });
        api.method::<FoldersDelete, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.organization
                .folders
                .delete(app, &params.project_id, &params.folder_id)
                .await
        });
        api.topic::<FoldersTopic>(|m| {
            Arc::new(FoldersHandler {
                folders: m.organization.folders.clone(),
            })
        });
        api.method::<PinsSet, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            Ok(m.organization
                .pins
                .set(app, params.session_id, params.pinned)
                .await?)
        });
        api.topic::<PinsTopic>(|m| {
            Arc::new(PinsHandler {
                pins: m.organization.pins.clone(),
            })
        });
        api.job("sessions", |m, _ctx, stop| m.follow(stop).boxed());
        api.job("repositories", |m, _ctx, stop| {
            async move {
                let organization = &m.organization;
                while organization.repositories.wait(&stop).await {
                    if organization.repositories.refresh(&stop).await {
                        organization.projects.published(&organization.store).await;
                    }
                }
            }
            .boxed()
        });
    }
}

async fn read<T, F>(store: &Store, query: F) -> Result<T, OrganizationError>
where
    F: FnOnce(&Connection) -> Result<T, OrganizationError> + Send + 'static,
    T: Send + 'static,
{
    store
        .read(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let value = query(&tx);
            tx.commit()?;
            Ok(value)
        })
        .await?
}

async fn write<T, F>(store: &Store, job: F) -> Result<T, OrganizationError>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, OrganizationError> + Send + 'static,
    T: Send + 'static,
{
    store.write_job(job).await?
}
