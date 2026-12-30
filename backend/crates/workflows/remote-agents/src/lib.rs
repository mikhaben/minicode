pub mod changes;
pub mod checkouts;
pub mod origin;
pub mod runner;
pub mod service;
pub mod store;
pub(crate) mod turn;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::BackendError;
use minicode_protocol::AppId;
use minicode_protocol::remote_agents::{
    REMOTE_AGENTS_CAPABILITY, RemoteAgentsActiveTopic, RemoteAgentsArchive, RemoteAgentsBundleGet,
    RemoteAgentsDiscardCheckout, RemoteAgentsList, RemoteAgentsPreflight, RemoteAgentsPrepare,
    RemoteAgentsReturnAck, RemoteAgentsSnapshot, RemoteAgentsSourceHave, RemoteAgentsSourcePut,
    RemoteAgentsStatus, RemoteAgentsTurnSend, RemoteAgentsTurnStop,
};
use minicode_runtime::{Module, ModuleContext, ModuleId, Registrar, WorkKind};
use minicode_sessions::errors::SessionError;
use minicode_sessions::ports::{AutoArchiveKeep, SessionDeletions};
use rusqlite::{Connection, Transaction};
use tokio_util::sync::CancellationToken;

pub use origin::{StartRemoteChildReply, StartRemoteChildRequest};
pub use service::{ProjectMachineAccess, RemoteAgentsDeps, RemoteAgentsService};
pub use store::{
    CheckoutRecord, LinkRecord, RemoteAgentsStore, RemoteOutcomeWriter, RemoteTreePauseCheck,
    has_link_conn, has_unreturned_checkout_for_sessions, has_working_child_conn,
    live_child_count_conn, mark_children_archiving_for_parents, stop_children_for_parents,
    watching_for_conn,
};

pub const WORK_REMOTE_AGENTS: WorkKind = WorkKind::new("remote-agents");

pub struct RemoteAgentsModule {
    service: Arc<RemoteAgentsService>,
}

impl RemoteAgentsModule {
    pub fn new(service: Arc<RemoteAgentsService>) -> Arc<RemoteAgentsModule> {
        Arc::new(RemoteAgentsModule { service })
    }

    pub fn service(&self) -> Arc<RemoteAgentsService> {
        Arc::clone(&self.service)
    }
}

impl Module for RemoteAgentsModule {
    const ID: ModuleId = "remote-agents";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.capability(REMOTE_AGENTS_CAPABILITY);
        api.method::<RemoteAgentsPreflight, _, _>(|m, ctx, params| async move {
            m.service.runner_preflight(&ctx, params).await
        });
        api.method::<RemoteAgentsSourceHave, _, _>(|m, ctx, params| async move {
            m.service.runner_source_have(&ctx, params).await
        });
        api.method::<RemoteAgentsSourcePut, _, _>(|m, ctx, params| async move {
            m.service.runner_source_put(&ctx, params).await
        });
        api.method::<RemoteAgentsPrepare, _, _>(|m, ctx, params| async move {
            m.service.runner_prepare(&ctx, params).await
        });
        api.method::<RemoteAgentsTurnSend, _, _>(|m, ctx, params| async move {
            m.service.runner_turn_send(&ctx, params).await
        });
        api.method::<RemoteAgentsTurnStop, _, _>(|m, ctx, params| async move {
            m.service.runner_turn_stop(&ctx, params).await
        });
        api.method::<RemoteAgentsSnapshot, _, _>(|m, ctx, params| async move {
            m.service.runner_snapshot(&ctx, params).await
        });
        api.method::<RemoteAgentsBundleGet, _, _>(|m, ctx, params| async move {
            m.service.runner_bundle_get(&ctx, params).await
        });
        api.method::<RemoteAgentsReturnAck, _, _>(|m, ctx, params| async move {
            m.service.runner_return_ack(&ctx, params).await
        });
        api.method::<RemoteAgentsArchive, _, _>(|m, ctx, params| async move {
            m.service.runner_archive(&ctx, params).await
        });
        api.method::<RemoteAgentsStatus, _, _>(|m, ctx, params| async move {
            m.service.runner_status(&ctx, params).await
        });
        api.method::<RemoteAgentsList, _, _>(|m, ctx, params| async move {
            m.service.list_links(&ctx, params).await
        });
        api.method::<RemoteAgentsDiscardCheckout, _, _>(|m, ctx, params| async move {
            m.service.discard_remote_checkout(&ctx, params).await
        });
        api.watch_topic::<RemoteAgentsActiveTopic, _, _>(|m, ctx, params| async move {
            m.service.subscribe_active(&ctx, params.app.as_ref()).await
        });
        api.job("remote-agents-monitor", run_monitor);
    }

    fn start(self: Arc<Self>, _ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move { self.service.initialize().await }.boxed()
    }
}

fn run_monitor(
    module: Arc<RemoteAgentsModule>,
    _ctx: ModuleContext,
    stop: CancellationToken,
) -> BoxFuture<'static, ()> {
    async move {
        Arc::clone(&module.service)
            .as_ref()
            .clone()
            .run_monitor(stop)
            .await;
    }
    .boxed()
}

pub struct RemoteAgentsAutoArchiveKeep;

impl AutoArchiveKeep for RemoteAgentsAutoArchiveKeep {
    fn kept(
        &self,
        conn: &Connection,
        _app: AppId,
        session_ids: &[String],
    ) -> Result<bool, SessionError> {
        has_unreturned_checkout_for_sessions(conn, session_ids)
            .map_err(|e| SessionError::Store(e.into()))
    }
}

pub struct RemoteAgentsDeletions {
    clock: minicode_kernel::Clock,
}

impl RemoteAgentsDeletions {
    pub fn new(clock: minicode_kernel::Clock) -> RemoteAgentsDeletions {
        RemoteAgentsDeletions { clock }
    }
}

impl SessionDeletions for RemoteAgentsDeletions {
    fn deleting(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error> {
        let now = self.clock.now_ms();
        let _ = mark_children_archiving_for_parents(tx, members, now)?;
        Ok(())
    }

    fn deleted(&self, _tx: &Transaction<'_>, _members: &[String]) -> Result<(), rusqlite::Error> {
        Ok(())
    }
}
