mod actions;
mod active;
mod automations;
mod badges;
mod contract;
mod failures;
#[cfg(test)]
mod fixtures;
mod inventory;
pub mod ledger;
pub mod machines;
mod models;
mod receipts;
mod report_rows;
mod run_sessions;
mod service;
mod session_notes;
mod start;
mod store;
pub mod verifier;
mod visuals;
mod watching;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::watch;

use self::active::Active;
use self::service::AgentService;
use self::watching::Watching;
use minicode_context::notes::NotesService;
use minicode_git::worktrees::WorktreeService;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_organization::Organization;
use minicode_plugins::Badges;
use minicode_protocol::agent::{AgentCall, AgentsActive, AgentsWatching, WatchedSession};
use minicode_protocol::automations::{
    Automation, AutomationRun, AutomationScheduleKind, AutomationTrigger, AutomationWorkspaceMode,
};
use minicode_protocol::session_notes::{
    SessionNotesChangedTopic, SessionNotesDismiss, SessionNotesList, SessionNotesPostpone,
    SessionNotesRespond,
};
use minicode_protocol::sessions::{AgentModeSetting, AgentModel, RuntimeMode};
use minicode_protocol::settings::FallbackModel;
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::backend::presentation::Presentation;
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::storage::Storage;
use minicode_runtime::{Module, ModuleId, Registrar, TopicHandler};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::api::{SessionEvent, SessionsApi};
use minicode_sessions::attributes::ModuleAttributes;
use minicode_sessions::store::SessionStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCaller {
    pub app: AppId,
    pub session: SessionId,
    pub mode: AgentMode,
}

pub trait AgentAutomations: Send + Sync {
    fn list<'a>(
        &'a self,
        caller: &'a AgentCaller,
    ) -> BoxFuture<'a, Result<Vec<Automation>, BackendError>>;
    fn get<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Automation, BackendError>>;
    fn save<'a>(
        &'a self,
        caller: &'a AgentCaller,
        input: AgentAutomationInput,
    ) -> BoxFuture<'a, Result<Automation, BackendError>>;
    fn delete<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), BackendError>>;
    fn run<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<AutomationRun, BackendError>>;
    fn runs<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<AutomationRun>, BackendError>>;
    fn targets_creator_by_default(&self, app: AppId) -> bool;
    fn repairs<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAutomationInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub model_settings: Option<BTreeMap<String, String>>,
    pub project_cwd: Option<String>,
    pub workspace_mode: Option<AutomationWorkspaceMode>,
    pub worktree_cwd: Option<String>,
    pub worktree_base: Option<String>,
    pub session_folder_id: Option<String>,
    pub reuse_session: Option<bool>,
    pub runtime_mode: Option<RuntimeMode>,
    pub schedule_kind: Option<AutomationScheduleKind>,
    pub minute: Option<i64>,
    pub time: Option<String>,
    pub day_of_week: Option<i64>,
    pub cron: Option<String>,
    pub triggers: Option<Vec<AutomationTrigger>>,
    pub missed_run_grace_minutes: Option<i64>,
    pub enabled: Option<bool>,
    pub fallback_models: Option<Vec<FallbackModel>>,
    pub title: Option<String>,
    pub agent_mode: Option<AgentModeSetting>,
    pub mascot: Option<String>,
    #[serde(skip)]
    pub destination: Option<String>,
}

pub trait AgentAccountUsage: Send + Sync {
    fn list<'a>(
        &'a self,
        provider: Option<&'a str>,
        include_parked: bool,
    ) -> BoxFuture<'a, Result<Value, BackendError>>;

    fn launch<'a>(&'a self, model: &'a AgentModel) -> BoxFuture<'a, Value>;
}

pub trait AgentMachines: Send + Sync {
    fn list<'a>(&'a self, caller: &'a AgentCaller) -> BoxFuture<'a, Result<Value, BackendError>>;

    fn status<'a>(
        &'a self,
        caller: &'a AgentCaller,
        name: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Value, BackendError>>;
}

pub trait RemoteChildrenDb: Send + Sync {
    fn has_link(
        &self,
        conn: &rusqlite::Connection,
        watcher_id: &str,
        child_id: &str,
    ) -> rusqlite::Result<bool>;

    fn has_working_child(
        &self,
        conn: &rusqlite::Connection,
        parent_id: &str,
    ) -> rusqlite::Result<bool>;

    fn live_child_count(
        &self,
        conn: &rusqlite::Connection,
        parent_id: &str,
    ) -> rusqlite::Result<usize>;

    fn watching_for(
        &self,
        conn: &rusqlite::Connection,
        parent_id: &str,
    ) -> rusqlite::Result<Vec<WatchedSession>>;

    fn on_parent_archived(
        &self,
        tx: &rusqlite::Transaction<'_>,
        parent_id: &str,
    ) -> rusqlite::Result<()>;

    fn stop_children(
        &self,
        tx: &rusqlite::Transaction<'_>,
        parent_ids: &[String],
        command: &str,
    ) -> rusqlite::Result<Vec<(String, String)>>;
}

#[derive(Debug, Clone)]
pub struct RemoteStartInput {
    pub app: AppId,
    pub parent_session_id: String,
    pub project_id: String,
    pub checkout_root: PathBuf,
    pub repository_key: Option<String>,
    pub machine: String,
    pub title: String,
    pub prompt: String,
    pub harness: HarnessId,
    pub model: Option<String>,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub caller_is_remote_child: bool,
}

pub trait AgentRemoteChildren: Send + Sync {
    fn start<'a>(&'a self, input: RemoteStartInput) -> BoxFuture<'a, Result<Value, BackendError>>;

    fn list<'a>(
        &'a self,
        caller: &'a AgentCaller,
        include_archived: bool,
    ) -> BoxFuture<'a, Result<Vec<Value>, BackendError>>;

    fn get<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>>;

    fn read<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        limit: usize,
        max_chars: usize,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>>;

    fn send<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        command_id: &'a str,
        prompt: &'a str,
        steer: bool,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>>;

    fn stop<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        command_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>>;

    fn archive<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        force: bool,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>>;

    fn is_remote_child<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>>;
}

pub struct AgentsDeps {
    pub sessions: SessionsApi,
    pub organization: Organization,
    pub worktrees: WorktreeService,
    pub notes: NotesService,
    pub settings: SettingsService,
    pub presentation: Presentation,
    pub links: watch::Receiver<u64>,
    pub models_dir: PathBuf,
    pub attributes: ModuleAttributes,
    pub badges: Badges,
    pub automations: Arc<dyn AgentAutomations>,
    pub account_usage: Arc<dyn AgentAccountUsage>,
    pub machines: Arc<dyn AgentMachines>,
    pub remote_children: Option<Arc<dyn AgentRemoteChildren>>,
    pub remote_db: Option<Arc<dyn RemoteChildrenDb>>,
    pub storage: Storage,
    pub blobs: Arc<dyn BlobStore>,
}

pub struct AgentsModule {
    service: Arc<AgentService>,
    watching: Watching,
    active: Arc<Active>,
    links: watch::Receiver<u64>,
}

impl AgentsModule {
    pub fn new(deps: AgentsDeps) -> Arc<AgentsModule> {
        let watching = match deps.remote_db.clone() {
            Some(remote_db) => Watching::with_remote(deps.sessions.events(), remote_db),
            None => Watching::new(deps.sessions.events()),
        };
        let active = Active::new(deps.sessions.store().clone(), deps.sessions.events());
        let links = deps.links.clone();
        Arc::new(AgentsModule {
            service: Arc::new(AgentService::new(deps)),
            watching,
            active: Arc::new(active),
            links,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Changes {
    Sessions(Vec<String>),
    All,
}

async fn changes(events: &mut Receiver<SessionEvent>) -> Option<Changes> {
    let mut ids = Vec::new();
    let mut all = false;
    let note = |event: SessionEvent, ids: &mut Vec<String>, all: &mut bool| match event {
        SessionEvent::ListChanged { session, .. } => {
            match session {
                Some(id) if !ids.contains(&id.0) => ids.push(id.0),
                Some(_) => {}
                None => *all = true,
            }
            true
        }
        _ => false,
    };
    loop {
        match events.recv().await {
            Ok(event) => {
                if note(event, &mut ids, &mut all) {
                    break;
                }
            }
            Err(RecvError::Lagged(_)) => {
                all = true;
                break;
            }
            Err(RecvError::Closed) => return None,
        }
    }
    loop {
        match events.try_recv() {
            Ok(event) => {
                note(event, &mut ids, &mut all);
            }
            Err(TryRecvError::Lagged(_)) => all = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    Some(if all {
        Changes::All
    } else {
        Changes::Sessions(ids)
    })
}

impl Module for AgentsModule {
    const ID: ModuleId = "agents";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.method::<AgentCall, _, _>(|m, ctx, params| Arc::clone(&m.service).call(ctx, params));
        api.watch_topic::<AgentsWatching, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            let store = m.service.sessions.store();
            let id = params.session_id.clone();
            let app = SessionStore::read(store, move |conn| SessionStore::app(conn, &id)).await?;
            let key = match app {
                Some(app) if app != owner => format!("\0{}", params.session_id),
                _ => params.session_id,
            };
            m.watching.watch(store, key).await
        });
        api.job("watching", |m, _ctx, stop| {
            async move {
                m.watching
                    .follow(m.service.sessions.store(), m.links.clone(), stop)
                    .await;
            }
            .boxed()
        });
        api.topic::<AgentsActive>(|m| Arc::clone(&m.active) as Arc<dyn TopicHandler>);
        api.method::<SessionNotesList, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.session_notes_view(app, params.session_id).await
        });
        api.method::<SessionNotesRespond, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.respond_to_note(app, params).await
        });
        api.method::<SessionNotesDismiss, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.dismiss_note(app, params.note_id).await
        });
        api.method::<SessionNotesPostpone, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.postpone_note(app, params.note_id).await
        });
        api.topic::<SessionNotesChangedTopic>(|m| {
            Arc::new(session_notes::SessionNotesHandler {
                service: Arc::clone(&m.service),
            })
        });
        api.job("active", |m, _ctx, stop| {
            async move { m.active.follow(stop).await }.boxed()
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move { self.service.drain().await }.boxed()
    }
}
