use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use super::SCHEMA;
use super::api::{SessionEvents, SessionsApi};
use super::command::{
    check_registered, command_signature, forwarded_with_origin, owned, parse_command,
};
use super::core::{self, CoreDeps, CoreInbox, SessionCoreHandle, SessionLauncher};
use super::decide::CommandContext;
use super::history;
use super::ports::LinkedItemCheck;
use super::recovery::running_sessions;
use super::topics::{SessionHandler, SessionsListHandler};
use super::{delete, metadata, projects, store};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, CommandId};
use minicode_platform::store::Store;
use minicode_protocol::history::{
    ProjectsBrowse, SessionsHistory, SessionsList, SessionsListLinked, SessionsSearch,
};
use minicode_protocol::sessions::{
    AgentModeReceipt, CommandReceipt, HostSession, ModelsList, SessionQueueEntryParams,
    SessionTopic, SessionsAddObjective, SessionsAnswer, SessionsApprove, SessionsCancel,
    SessionsCompact, SessionsConfigure, SessionsCreate, SessionsDelete, SessionsDraft,
    SessionsEditLastTurn, SessionsFork, SessionsKeepQuestionOpen, SessionsListTopic,
    SessionsMarkSeen, SessionsNativeAgentsAnswer, SessionsNativeAgentsApprove,
    SessionsNativeAgentsMessage, SessionsNativeAgentsStop, SessionsQueue, SessionsQueueForceSteer,
    SessionsQueueHold, SessionsQueueRelease, SessionsQueueRemove, SessionsQueueResume,
    SessionsQueueSteer, SessionsQueueUpdate, SessionsRemoveDraft, SessionsRemoveObjective,
    SessionsReset, SessionsSelectWorktree, SessionsSend, SessionsSetAgentMode, SessionsSteer,
    SessionsUndoSend, SessionsUpdate, SessionsUpdateObjective, SessionsUsageLimitUpdate,
};
use minicode_protocol::text_runs::{TextCancel, TextRun, TextRunTopic};
use minicode_protocol::{AppId, Method};
use minicode_runtime::receipts::InFlight;
use minicode_runtime::relay::{HoldEntry, HoldRefusal, HoldRelay, MethodRelay};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{
    Admitted, CallContext, Clients, Module, ModuleContext, ModuleId, Registrar, WorkFence, WorkKind,
};

pub const SESSION_TURN_CAPABILITY: &str = "session-turn-v1";

pub(crate) const WORK_SESSION: WorkKind = WorkKind::new("session");

pub(crate) const WORK_REPORT: WorkKind = WorkKind::new("report");

pub struct SessionsModule {
    store: Store,
    events: SessionEvents,
    settings: SettingsService,
    clients: Clients,
    core: SessionCoreHandle,
    unstarted: Mutex<Option<CoreInbox>>,
    detaches: Mutex<Option<broadcast::Receiver<ClientId>>>,
    reading: Arc<InFlight<CommandReceipt>>,
}

pub struct SessionsDeps {
    pub store: Store,
    pub launcher: Arc<dyn SessionLauncher>,
    pub settings: SettingsService,
    pub clients: Clients,
    pub fence: WorkFence,
    pub linked: Arc<dyn LinkedItemCheck>,
    pub core: CoreDeps,
}

impl SessionsModule {
    pub fn new(deps: SessionsDeps) -> Arc<SessionsModule> {
        let SessionsDeps {
            store,
            launcher,
            settings,
            clients,
            fence,
            linked,
            core,
        } = deps;
        let events = SessionEvents::new();
        let (core, inbox) =
            SessionCoreHandle::new(store.clone(), launcher, events.clone(), fence, linked, core);
        Arc::new(SessionsModule {
            store,
            events,
            settings,
            clients,
            core,
            unstarted: Mutex::new(Some(inbox)),
            detaches: Mutex::new(None),
            reading: Arc::new(InFlight::forgetting_finished()),
        })
    }

    pub fn core(&self) -> &SessionCoreHandle {
        &self.core
    }

    pub fn publish_saved(&self, value: &HostSession) {
        store::publish_saved(&self.events, value);
    }

    pub fn api(&self) -> SessionsApi {
        SessionsApi::new(self.core.clone(), self.store.clone(), self.events.clone())
    }

    fn started(&self) -> bool {
        self.unstarted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    }
}

impl Module for SessionsModule {
    const ID: ModuleId = "sessions";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.capability(SESSION_TURN_CAPABILITY);
        api.capability(minicode_protocol::SESSION_APPEND);
        api.capability(minicode_protocol::VALUE_UNCHANGED);
        api.method::<ModelsList, _, _>(|m, _ctx, params| async move {
            m.core
                .catalog(params.project_id.as_deref(), params.harnesses.as_deref())
                .await
        });
        api.topic::<minicode_protocol::sessions::ModelsChangedTopic>(|m| {
            Arc::new(m.core.catalog_topic())
        });
        api.job("model-catalogs", |m, _ctx, stop| {
            async move { m.core.maintain_catalogs(stop).await }.boxed()
        });
        api.topic::<SessionTopic>(|m| {
            Arc::new(SessionHandler {
                store: m.store.clone(),
                events: m.events.clone(),
            })
        });
        api.topic::<SessionsListTopic>(|m| {
            Arc::new(SessionsListHandler {
                store: m.store.clone(),
                events: m.events.clone(),
                agents: m.core.agents(),
            })
        });
        history_api(api);
        api.command::<SessionsCreate, _, _>(|m, ctx, command_id, params| async move {
            let reads = params.worktree_cwd.is_some();
            admit_reading::<SessionsCreate>(&m.core, &m.reading, ctx, command_id, params, reads)
                .await
        });
        api.command::<SessionsSelectWorktree, _, _>(|m, ctx, command_id, params| async move {
            admit_reading::<SessionsSelectWorktree>(
                &m.core, &m.reading, ctx, command_id, params, true,
            )
            .await
        });
        session_command::<SessionsSend>(api);
        session_command::<SessionsCancel>(api);
        session_command::<SessionsApprove>(api);
        session_command::<SessionsAnswer>(api);
        session_command::<SessionsConfigure>(api);
        api.command::<SessionsSetAgentMode, _, _>(|m, ctx, command_id, params| async move {
            let mode = params.mode;
            let owner = ctx.owner(params.app.as_ref())?;
            let params = serde_json::to_value(params).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "cannot encode the {} params: {error}",
                        SessionsSetAgentMode::NAME
                    ),
                )
            })?;
            let context = CommandContext {
                client: Some(ctx.client),
                user_origin: true,
                ..CommandContext::system(command_id, owner)
            };
            let receipt = m
                .core
                .command(SessionsSetAgentMode::NAME, params, context)
                .await?;
            Ok(Admitted::Done(AgentModeReceipt {
                receipt,
                agent_mode: mode,
            }))
        });
        session_command::<SessionsDraft>(api);
        session_command::<SessionsAddObjective>(api);
        session_command::<SessionsUpdateObjective>(api);
        session_command::<SessionsRemoveObjective>(api);
        session_command::<SessionsRemoveDraft>(api);
        session_command::<SessionsCompact>(api);
        session_command::<SessionsEditLastTurn>(api);
        session_command::<SessionsKeepQuestionOpen>(api);
        session_command::<SessionsUsageLimitUpdate>(api);
        session_command::<SessionsQueue>(api);
        session_command::<SessionsQueueUpdate>(api);
        session_command::<minicode_protocol::sessions::SessionsQueueMove>(api);
        session_command::<SessionsQueueRemove>(api);
        session_command::<SessionsQueueHold>(api);
        session_command::<SessionsQueueRelease>(api);
        api.relay_method::<SessionsQueueHold>(MethodRelay::Hold(QUEUE_HOLD));
        api.relay_method::<SessionsQueueRelease>(MethodRelay::Release(QUEUE_HOLD));
        api.relay_method::<SessionsCreate>(FILE_ORIGIN);
        api.relay_method::<SessionsSend>(FILE_ORIGIN);
        api.relay_method::<SessionsDraft>(FILE_ORIGIN);
        api.relay_method::<SessionsEditLastTurn>(FILE_ORIGIN);
        api.relay_method::<SessionsQueue>(FILE_ORIGIN);
        api.relay_method::<SessionsQueueUpdate>(FILE_ORIGIN);
        api.relay_method::<SessionsSteer>(FILE_ORIGIN);
        api.relay_method::<SessionsAnswer>(FILE_ORIGIN);
        api.relay_method::<SessionsNativeAgentsAnswer>(FILE_ORIGIN);
        session_command::<SessionsQueueResume>(api);
        session_command::<SessionsQueueSteer>(api);
        session_command::<SessionsQueueForceSteer>(api);
        session_command::<SessionsSteer>(api);
        session_command::<SessionsUndoSend>(api);
        session_command::<SessionsReset>(api);
        session_command::<SessionsFork>(api);
        session_command::<SessionsNativeAgentsStop>(api);
        session_command::<SessionsNativeAgentsMessage>(api);
        session_command::<SessionsNativeAgentsApprove>(api);
        session_command::<SessionsNativeAgentsAnswer>(api);
        api.command::<SessionsUpdate, _, _>(|m, ctx, command_id, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            metadata::admit(&m.core, owner, command_id, params).await
        });
        api.command::<SessionsDelete, _, _>(|m, ctx, command_id, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            delete::admit(&m.core, owner, command_id, params).await
        });
        api.method::<SessionsMarkSeen, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            metadata::mark_seen(&m.core, owner, params).await
        });
        text_runs_api(api);
        api.job("detaches", |m, _ctx, stop| {
            async move {
                let detached = m
                    .detaches
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(detached) = detached {
                    m.core.forward_detaches(detached, stop).await;
                }
            }
            .boxed()
        });
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            let inbox = self
                .unstarted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let Some(inbox) = inbox else {
                return Ok(());
            };
            ctx.fence
                .add_floor(WORK_SESSION, running_sessions, self.events.ticks());
            *self.detaches.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(self.clients.on_detach());
            core::start(&self.core, inbox, &ctx, self.settings.clone()).await
        }
        .boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move {
            self.core.shutdown_catalogs().await;
            self.core.text_runs().close().await;
            if self.started() {
                self.core.shutdown().await;
            }
        }
        .boxed()
    }
}

fn text_runs_api(api: &mut Registrar<SessionsModule>) {
    api.command::<TextRun, _, _>(|m, _ctx, run_id, params| async move {
        Ok(Admitted::Done(
            m.core.text_runs().run(run_id, params).await?,
        ))
    });
    api.method::<TextCancel, _, _>(|m, _ctx, params| async move {
        m.core.text_runs().cancel(&params.run_id).await
    });
    api.watch_topic::<TextRunTopic, _, _>(|m, _ctx, params| async move {
        m.core.text_runs().watch(&params.run_id)
    });
}

fn history_api(api: &mut Registrar<SessionsModule>) {
    api.method::<minicode_protocol::history::SessionsArchive, _, _>(|m, ctx, params| async move {
        let owner = ctx.owner(params.app.as_ref())?;
        Ok(history::archive(&m.store, owner, params).await?)
    });
    api.method::<SessionsList, _, _>(|m, ctx, params| async move {
        let owner = ctx.owner(params.app.as_ref())?;
        Ok(history::list(
            &m.store,
            m.core.agents(),
            owner,
            params.project_id,
            params.filter,
        )
        .await?)
    });
    api.method::<SessionsListLinked, _, _>(|m, ctx, params| async move {
        let owner = ctx.owner(params.app.as_ref())?;
        Ok(history::linked(&m.store, owner, params.work_item).await?)
    });
    api.method::<SessionsSearch, _, _>(|m, ctx, params| async move {
        let owner = ctx.owner(params.app.as_ref())?;
        Ok(history::search(&m.store, owner, params, ctx.cancel).await?)
    });
    api.method::<SessionsHistory, _, _>(|m, ctx, params| async move {
        let owner = ctx.owner(params.app.as_ref())?;
        Ok(history::page(&m.store, owner, params).await?)
    });
    api.method::<ProjectsBrowse, _, _>(|_m, _ctx, params| async move {
        Ok(projects::browse(params.path).await?)
    });
}

fn session_command<T>(api: &mut Registrar<SessionsModule>)
where
    T: Method<Result = CommandReceipt>,
    T::Params: Serialize,
{
    api.command::<T, _, _>(|m, ctx, command_id, params| async move {
        admit_reading::<T>(&m.core, &m.reading, ctx, command_id, params, false).await
    });
}

async fn admit_reading<M>(
    core: &SessionCoreHandle,
    reading: &InFlight<CommandReceipt>,
    ctx: CallContext,
    command_id: CommandId,
    params: M::Params,
    reads: bool,
) -> Result<Admitted<CommandReceipt>, BackendError>
where
    M: Method<Result = CommandReceipt>,
    M::Params: Serialize,
{
    let params = serde_json::to_value(params).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the {} params: {error}", M::NAME),
        )
    })?;
    let asked =
        match params.get("app") {
            Some(app) => Some(AppId::deserialize(app).map_err(|error| {
                BackendError::new(ErrorCode::BadRequest, format!("app: {error}"))
            })?),
            None => None,
        };
    let owner = ctx.owner(asked.as_ref())?;
    let params = owned(params, owner);
    let context = CommandContext {
        client: Some(ctx.client),
        user_origin: true,
        ..CommandContext::system(command_id.clone(), owner)
    };
    if !reads {
        return Ok(Admitted::Done(
            core.command(M::NAME, params, context).await?,
        ));
    }
    let command = parse_command(M::NAME, params.clone())?;
    check_registered(&command, core.linked(), &|id| core.runs(id))?;
    let signature = command_signature(&command);
    let core = core.clone();
    reading.admit(&command_id, signature, move || {
        async move { core.command(M::NAME, params, context).await }.boxed()
    })
}

const FILE_ORIGIN: MethodRelay =
    MethodRelay::Rewrite(|ctx, params| forwarded_with_origin(&ctx.client, params));

const QUEUE_HOLD: HoldRelay = HoldRelay {
    release: SessionsQueueRelease::NAME,
    entry: queue_entry,
    release_params: queue_release,
    refused: queue_refused,
};

fn queue_entry(params: &Value) -> Result<HoldEntry, String> {
    let entry = SessionQueueEntryParams::deserialize(params).map_err(|error| error.to_string())?;
    Ok(HoldEntry {
        resource: entry.session_id,
        holder: entry.queue_id,
        app: entry.app,
    })
}

fn queue_release(entry: &HoldEntry) -> Value {
    serde_json::to_value(SessionQueueEntryParams {
        app: entry.app,
        session_id: entry.resource.clone(),
        queue_id: entry.holder.clone(),
    })
    .expect("queue entry params are plain data")
}

fn queue_refused(why: HoldRefusal) -> BackendError {
    match why {
        HoldRefusal::Detached => BackendError::new(
            ErrorCode::Forbidden,
            "queue editing needs the client connection that asked to stay attached",
        )
        .with_reason("client_required"),
        HoldRefusal::Held => BackendError::new(
            ErrorCode::Forbidden,
            "the queue is held by another client or is being released",
        )
        .with_reason("queue_held"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_departed_clients_remote_hold_release_carries_its_app() {
        let held = json!({ "sessionId": "s1", "queueId": "q1", "app": "minibot" });
        let entry = queue_entry(&held).unwrap();
        assert_eq!(queue_release(&entry), held);
    }
}
