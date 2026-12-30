pub mod cli;
pub(crate) mod commands;
pub mod history;
pub(crate) mod mcp;
pub(crate) mod mcp_watch;
pub(crate) mod mentions;
pub mod notes;
pub(crate) mod paths;
pub(crate) mod prompt;
pub(crate) mod skills;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

use tokio::sync::watch;

use self::cli::{Cli, CliPlaces};
use self::commands::{CommandProbes, list_commands, skill_catalog};
use self::history::ClaudeHistory;
use self::mcp::McpService;
use self::mcp_watch::McpWatches;
use self::notes::{ImageSource, NotesService};
use self::skills::Places;
use minicode_harness::api::{Capabilities, Harness, NativeCommand};
use minicode_harness::binaries::native_place_variables;
use minicode_harness::data_folders::DataFolders;
use minicode_kernel::LogCause;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, SessionId};
use minicode_protocol::automations::Acknowledged;
use minicode_protocol::context::{
    Command, CommandsList, HistoryClaudeShellCommands, McpRefresh, McpTopic, Note, NoteDeleted,
    NoteScope, NoteUpsert, NotesDelete, NotesList, NotesRevision, NotesRevisionTopic,
    NotesSaveImage, NotesUpsert, SkillList, SkillsTopic, SkillsTopicParams,
};
use minicode_protocol::{AppId, EndReason, HarnessId};
use minicode_runtime::blobs::BlobId;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{
    CallContext, Module, ModuleId, Registrar, TopicHandler, TopicItem, TopicStep, TopicStream,
    topic_params,
};
use minicode_sessions::ports::PromptContext;

pub trait SessionContextSource: Send + Sync {
    fn context<'a>(
        &'a self,
        owner: AppId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<PromptContext, BackendError>>;
}

pub trait ProjectFolders: Send + Sync {
    fn project_cwd<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<PathBuf, BackendError>>;
}

pub trait ProjectFiles: Send + Sync {
    fn list<'a>(&'a self, cwd: &'a str) -> BoxFuture<'a, Result<Vec<String>, BackendError>>;
    fn home(&self) -> &Path;
}

pub trait HarnessCommands: Send + Sync {
    fn capabilities(&self, id: HarnessId) -> Option<Capabilities>;
    fn replaces_file_skills(&self, id: HarnessId) -> bool {
        let _ = id;
        true
    }
    fn discover<'a>(
        &'a self,
        id: HarnessId,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<NativeCommand>, BackendError>>;
}

pub struct ContextParts {
    pub settings: SettingsService,
    pub files: Arc<dyn ProjectFiles>,
    pub sessions: Arc<dyn SessionContextSource>,
    pub projects: Arc<dyn ProjectFolders>,
    pub harnesses: Arc<dyn HarnessCommands>,
    pub home: Option<PathBuf>,
    pub notes: NotesService,
    pub cli: Arc<dyn CliPlaces>,
    pub variables: EnvMap,
    pub integrations: Arc<[Arc<dyn Harness>]>,
    pub history: Option<ClaudeHistory>,
    pub folders: Option<DataFolders>,
}

#[derive(Clone)]
pub struct ContextService {
    files: Arc<dyn ProjectFiles>,
    sessions: Arc<dyn SessionContextSource>,
    projects: Arc<dyn ProjectFolders>,
    harnesses: Arc<dyn HarnessCommands>,
    command_probes: CommandProbes,
    places: Places,
    notes: NotesService,
    mcp_watches: McpWatches,
    history: Option<ClaudeHistory>,
}

impl ContextService {
    pub fn new(parts: ContextParts) -> ContextService {
        let mcp = McpService::new(
            parts.home.clone(),
            parts.variables.clone(),
            Cli::new(
                parts.cli,
                native_place_variables(
                    parts
                        .integrations
                        .iter()
                        .map(|harness| harness.descriptor()),
                ),
                parts.folders.clone(),
            ),
            Arc::clone(&parts.integrations),
            parts.folders.clone(),
        );
        let mcp_watches = McpWatches::new(mcp, parts.settings);
        ContextService {
            files: parts.files,
            sessions: parts.sessions,
            projects: parts.projects,
            harnesses: parts.harnesses,
            command_probes: CommandProbes::default(),
            places: Places {
                home: parts.home,
                env: parts.variables.clone(),
                harnesses: Arc::clone(&parts.integrations),
                folders: parts.folders,
            },
            notes: parts.notes,
            mcp_watches,
            history: parts.history,
        }
    }

    pub async fn list_skills(&self, cwd: &Path) -> Result<SkillList, BackendError> {
        let (cwd, places) = (cwd.to_string_lossy().into_owned(), self.places.clone());
        tokio::task::spawn_blocking(move || skills::list(&cwd, &places))
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("the skill listing stopped: {error}"),
                )
            })?
    }

    pub async fn list_commands(&self, ctx: &PromptContext) -> Result<Vec<Command>, BackendError> {
        let native = self
            .harnesses
            .capabilities(ctx.harness)
            .is_some_and(|capabilities| capabilities.native_commands);
        if native && self.harnesses.replaces_file_skills(ctx.harness) {
            let cwd = self.expanded(&ctx.cwd);
            let commands = self
                .command_probes
                .discover(&self.harnesses, ctx.harness, &cwd)
                .await?;
            return Ok(list_commands(ctx.harness, Some(commands), Vec::new()));
        }
        let skills = self.list_skills(&ctx.cwd).await?;
        let catalog = skill_catalog(&skills.skills, ctx.harness, false);
        if native {
            let cwd = self.expanded(&ctx.cwd);
            let commands = match self
                .command_probes
                .discover(&self.harnesses, ctx.harness, &cwd)
                .await
            {
                Ok(commands) => commands,
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "context.commands",
                        subsystem = "context",
                        outcome = "error",
                        harness = %ctx.harness.as_str(),
                        "cannot list native commands for {}, keeping file skills: {error}",
                        ctx.harness.as_str()
                    );
                    Vec::new()
                }
            };
            return Ok(list_commands(ctx.harness, Some(commands), catalog));
        }
        Ok(list_commands(ctx.harness, None, catalog))
    }

    async fn upsert_note(&self, note: NoteUpsert) -> Result<Note, BackendError> {
        if let Some(NoteScope::Project { project_id }) = &note.scope {
            self.projects
                .project_cwd(project_id)
                .await
                .map_err(|error| match error.code {
                    ErrorCode::NotFound => BackendError::new(
                        ErrorCode::NotFound,
                        format!("no project {project_id} on this machine"),
                    )
                    .with_reason("unknown_project"),
                    _ => error,
                })?;
        }
        self.notes.upsert(note).await
    }

    fn expanded(&self, path: &Path) -> PathBuf {
        paths::expand(&path.to_string_lossy(), self.places.home.as_deref())
    }

    async fn project_folder(&self, project_id: Option<&str>) -> Result<PathBuf, BackendError> {
        match project_id {
            Some(id) => self.projects.project_cwd(id).await,
            None => self.places.home.clone().ok_or_else(|| {
                BackendError::new(ErrorCode::Unavailable, "this machine names no home folder")
            }),
        }
    }
}

pub struct ContextModule {
    service: ContextService,
}

impl ContextModule {
    pub fn new(service: ContextService) -> Arc<ContextModule> {
        Arc::new(ContextModule { service })
    }
}

impl Module for ContextModule {
    const ID: ModuleId = "context";
    const SCHEMA: &'static str = notes::SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<CommandsList, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            let ctx = m
                .service
                .sessions
                .context(owner, &SessionId(params.session_id))
                .await?;
            m.service.list_commands(&ctx).await
        });
        api.topic::<SkillsTopic>(|m| {
            Arc::new(SkillsHandler {
                service: m.service.clone(),
            })
        });
        Self::notes_api(api);
        Self::mcp_api(api);
        api.method::<HistoryClaudeShellCommands, _, _>(|m, _ctx, params| async move {
            let history = m.service.history.as_ref().ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    "Claude history isn't available on this daemon",
                )
            })?;
            history
                .shell_commands(&params.provider_session_id, &params.tool_ids)
                .await
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.service.mcp_watches.stop())
    }
}

impl ContextModule {
    fn notes_api(api: &mut Registrar<Self>) {
        api.method::<NotesList, _, _>(|m, _ctx, params| async move {
            m.service.notes.list(params).await
        });
        api.method::<NotesUpsert, _, _>(|m, _ctx, params| async move {
            m.service.upsert_note(params.note).await
        });
        api.method::<NotesDelete, _, _>(|m, _ctx, params| async move {
            let deleted = m.service.notes.delete(&params.id).await?;
            Ok(NoteDeleted {
                id: params.id,
                deleted,
            })
        });
        api.method::<NotesSaveImage, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            let source = match (params.path, params.blob_id) {
                (Some(path), None) => ImageSource::Path(path),
                (None, Some(blob)) => ImageSource::Blob(BlobId::parse(&blob)?, app),
                _ => {
                    return Err(BackendError::new(
                        ErrorCode::BadRequest,
                        "give exactly one of path and blobId",
                    ));
                }
            };
            m.service.notes.save_image(&params.note_id, source).await
        });
        api.topic::<NotesRevisionTopic>(|m| {
            Arc::new(NotesRevisionHandler {
                notes: m.service.notes.clone(),
            })
        });
    }

    fn mcp_api(api: &mut Registrar<Self>) {
        api.watch_topic::<McpTopic, _, _>(|m, _ctx, params| async move {
            m.service.mcp_watches.subscribe(&params.cwd).await
        });
        api.method::<McpRefresh, _, _>(|m, _ctx, params| async move {
            m.service.mcp_watches.refresh(&params.cwd).await?;
            Ok(Acknowledged::ok())
        });
    }
}

struct NotesRevisionHandler {
    notes: NotesService,
}

#[async_trait]
impl TopicHandler for NotesRevisionHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        topic_params::<NotesRevisionTopic>(params)?;
        let mut revisions = self.notes.revisions();
        let first = revision_item(*revisions.borrow_and_update())?;
        Ok((first, Box::new(RevisionStream { revisions })))
    }
}

struct RevisionStream {
    revisions: watch::Receiver<u64>,
}

#[async_trait]
impl TopicStream for RevisionStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.revisions.changed().await.ok()?;
        let revision = *self.revisions.borrow_and_update();
        Some(match revision_item(revision) {
            Ok(item) => TopicStep::Event(item),
            Err(_) => TopicStep::End {
                reason: EndReason::Failed,
                resume_cursor: None,
            },
        })
    }
}

fn revision_item(revision: u64) -> Result<TopicItem, BackendError> {
    let data = serde_json::to_value(NotesRevision { revision }).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the notes revision: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: Uuid::new_v4().to_string(),
    })
}

struct SkillsHandler {
    service: ContextService,
}

#[async_trait]
impl TopicHandler for SkillsHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let SkillsTopicParams { project_id } = topic_params::<SkillsTopic>(params)?;
        let cwd = self.service.project_folder(project_id.as_deref()).await?;
        let first = skills_item(&self.service.list_skills(&cwd).await?)?;
        Ok((first, Box::new(SkillsStream)))
    }
}

struct SkillsStream;

#[async_trait]
impl TopicStream for SkillsStream {
    async fn next(&mut self) -> Option<TopicStep> {
        std::future::pending().await
    }
}

fn skills_item(list: &SkillList) -> Result<TopicItem, BackendError> {
    let data = serde_json::to_value(list).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the skill list: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: Uuid::new_v4().to_string(),
    })
}
