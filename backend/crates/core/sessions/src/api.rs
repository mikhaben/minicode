use std::path::Path;

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use super::agents::grants::{GrantResolver, TurnGrant};
use super::attributes::{AttributePatch, ModuleAttributes};
use super::core::SessionCoreHandle;
use super::core::agents::Watched;
use super::core::lifecycle::{Change, Receipt};
use super::recent::Recent;
use super::removals::RemovalJournal;
use minicode_kernel::error::BackendError;
use minicode_kernel::{CommandId, SessionId};
use minicode_platform::store::Store;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    CommandReceipt, HostModelCatalog, HostProject, HostSession, HostSessionSummary, LinkedWorkItem,
};
use minicode_protocol::sessions::{SessionUpdateResult, SessionsUpdate};
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::receipts::signature;
use minicode_runtime::{Events, ModuleId};

pub use super::core::SessionLauncher;
pub use super::core::visuals::VisualShow;
pub use super::decide::CommandContext;
pub use super::metadata::SessionPatch;
pub use super::module::SESSION_TURN_CAPABILITY;
pub(crate) use super::projects::{BranchSwitchGuard, CheckoutHold};
pub use super::text_runs::{TextPrompt, TextRuns};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Changed {
        session_id: SessionId,
        app: AppId,
        revision: u64,
    },
    ListChanged {
        project_id: String,
        session: Option<SessionId>,
    },
    ProjectRegistered {
        project_id: String,
    },
    Deleted {
        project_id: String,
    },
}

#[derive(Clone, Default)]
pub(crate) struct SessionEvents {
    bus: Events<SessionEvent>,
    pub recent: Recent,
}

impl SessionEvents {
    pub fn new() -> SessionEvents {
        SessionEvents::default()
    }

    pub fn publish(&self, event: SessionEvent) {
        self.bus.publish(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.bus.subscribe()
    }

    pub fn ticks(&self) -> watch::Receiver<()> {
        self.bus.ticks()
    }
}

#[derive(Clone)]
pub struct SessionsApi {
    core: SessionCoreHandle,
    store: Store,
    events: SessionEvents,
}

impl SessionsApi {
    pub async fn reports_ready(&self) {
        self.core.reports_ready().await;
    }
    pub fn list_row_changed(&self, project_id: String, session_id: String) {
        self.events.publish(SessionEvent::ListChanged {
            project_id,
            session: Some(SessionId(session_id)),
        });
    }
    pub async fn cleanup_subtree_settled(&self, id: &str) -> Result<bool, BackendError> {
        self.core.cleanup_subtree_settled(id).await
    }
    pub async fn subtree(&self, id: &str) -> Result<Vec<String>, BackendError> {
        self.core.subtree(id).await
    }
    pub(crate) fn new(core: SessionCoreHandle, store: Store, events: SessionEvents) -> SessionsApi {
        SessionsApi {
            core,
            store,
            events,
        }
    }

    pub fn rotation_changes(&self) -> watch::Receiver<()> {
        self.core.rotation_changes()
    }

    pub async fn rotation_pending(
        &self,
    ) -> Result<Vec<minicode_harness::admission::RotationRequest>, BackendError> {
        self.core.rotation_pending().await
    }
    pub async fn prepare_rotation(
        &self,
        request: minicode_harness::admission::RotationRequest,
    ) -> Result<minicode_harness::admission::RotationPreparation, BackendError> {
        self.core.prepare_rotation(request).await
    }
    pub async fn finish_rotation(
        &self,
        request: minicode_harness::admission::RotationRequest,
        outcome: minicode_harness::admission::RotationOutcome,
    ) -> Result<minicode_harness::admission::RotationPreparation, BackendError> {
        self.core.finish_rotation(request, outcome).await
    }
    pub async fn rotation_refusals(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        credential: String,
    ) -> Result<Vec<String>, BackendError> {
        self.core
            .rotation_refusals(provider, place_id, credential)
            .await
    }
    pub async fn rotation_models(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        refused_only: bool,
    ) -> Result<Vec<String>, BackendError> {
        self.core
            .rotation_models(provider, place_id, refused_only)
            .await
    }
    pub async fn explain_rotation(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        reasons: Vec<(String, String)>,
    ) -> Result<(), BackendError> {
        self.core.explain_rotation(provider, reasons).await
    }
    pub async fn rotation_off(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> Result<(), BackendError> {
        self.core.rotation_off(provider).await
    }

    pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    pub fn ticks(&self) -> watch::Receiver<()> {
        self.events.ticks()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn harnesses(&self) -> Vec<HarnessId> {
        self.core.harness_ids()
    }

    pub fn quota_account_provider(&self, id: HarnessId) -> Option<&'static str> {
        self.core.quota_account_provider(id)
    }

    pub async fn catalog(
        &self,
        project_id: Option<&str>,
        harnesses: Option<&[HarnessId]>,
    ) -> Result<HostModelCatalog, BackendError> {
        self.core.catalog(project_id, harnesses).await
    }

    pub fn is_retiring(&self, id: &SessionId) -> bool {
        self.core.is_retiring(id)
    }

    pub fn grants(&self) -> GrantResolver {
        self.core.grants()
    }

    pub async fn stop_session_as(
        &self,
        id: &SessionId,
        grant: TurnGrant,
    ) -> Result<bool, BackendError> {
        self.core.stop_session_as(id, grant).await
    }

    pub async fn stop_for_request(
        &self,
        id: &SessionId,
        grant: TurnGrant,
        request: Option<String>,
    ) -> Result<bool, BackendError> {
        self.core.stop_as(id, Some(grant), None, request).await
    }

    pub async fn stop_child_turn(
        &self,
        id: &SessionId,
        grant: TurnGrant,
        run: String,
    ) -> Result<bool, BackendError> {
        self.core.stop_as(id, Some(grant), Some(run), None).await
    }

    pub async fn update_session_as(
        &self,
        id: &SessionId,
        patch: SessionPatch,
        grant: TurnGrant,
    ) -> Result<HostSessionSummary, BackendError> {
        self.core.update_session_as(id, patch, grant).await
    }

    pub async fn delete_session(&self, id: &SessionId) -> Result<(), BackendError> {
        self.core.delete_session(id).await
    }

    pub async fn delete_unannounced(&self, id: &SessionId) -> Result<(), BackendError> {
        self.core.delete_unannounced(id).await
    }

    pub async fn discard_unstarted_session(
        &self,
        id: &SessionId,
        automation_id: &str,
    ) -> Result<(), BackendError> {
        self.core.discard_unstarted_session(id, automation_id).await
    }

    pub async fn archive_session_as(
        &self,
        id: &SessionId,
        archived: bool,
        grant: TurnGrant,
    ) -> Result<(SessionUpdateResult, u32), BackendError> {
        self.core.archive_session_as(id, archived, grant).await
    }

    pub async fn archive_for_request(
        &self,
        id: &SessionId,
        archived: bool,
        grant: TurnGrant,
        request: Option<String>,
    ) -> Result<(SessionUpdateResult, u32), BackendError> {
        self.core
            .archive_for_request(id, archived, grant, request)
            .await
    }

    pub async fn show_visual(
        &self,
        grant: TurnGrant,
        show: VisualShow,
    ) -> Result<minicode_protocol::visuals::VisualBlock, BackendError> {
        self.core.show_visual(grant, show).await
    }

    pub async fn pause_tree(
        &self,
        grant: TurnGrant,
        save: impl FnOnce(
            &rusqlite::Transaction<'_>,
            &Value,
        ) -> Result<(), minicode_platform::store::StoreError>
        + Send
        + Sync
        + 'static,
    ) -> Result<Value, BackendError> {
        self.core.pause_tree(grant, Box::new(save)).await
    }

    pub async fn watch(
        &self,
        grant: TurnGrant,
        target: &str,
        watch: bool,
    ) -> Result<Watched, BackendError> {
        self.core.watch(grant, target, watch).await
    }

    pub async fn command(
        &self,
        method: &'static str,
        params: Value,
        ctx: CommandContext,
    ) -> Result<CommandReceipt, BackendError> {
        self.core.command(method, params, ctx).await
    }

    pub async fn update_session(
        &self,
        owner: AppId,
        id: &SessionId,
        patch: SessionPatch,
    ) -> Result<HostSessionSummary, BackendError> {
        self.core.update_session(owner, id, patch).await
    }

    pub fn attributes_for(&self, module: ModuleId) -> ModuleAttributes {
        ModuleAttributes::new(module, self.clone())
    }

    pub(crate) async fn patch_attributes(
        &self,
        owner: AppId,
        session: &SessionId,
        command_id: CommandId,
        patch: AttributePatch,
    ) -> Result<u64, BackendError> {
        let receipt = Receipt {
            command_id,
            signature: signature(
                SessionsUpdate::NAME,
                &json!({ "sessionId": session.0, "app": owner, "writer": patch.namespace,
                    "attributes": patch.changes }),
            ),
        };
        let change = Change {
            attributes: Some(patch),
            ..Change::default()
        };
        let summary = self
            .core
            .update(Some(owner), &session.0, None, change, Some(receipt), None)
            .await?;
        Ok(summary.session.revision)
    }

    pub async fn session(
        &self,
        owner: AppId,
        id: &SessionId,
    ) -> Result<Option<HostSession>, BackendError> {
        read::session(&self.store, owner, id).await
    }

    pub async fn session_any_app(
        &self,
        id: &SessionId,
    ) -> Result<Option<HostSession>, BackendError> {
        read::session_any_app(&self.store, id).await
    }

    pub async fn summary_any_app(
        &self,
        id: &SessionId,
    ) -> Result<Option<HostSessionSummary>, BackendError> {
        read::summary_any_app(&self.store, id).await
    }

    pub async fn waiting_sessions_any_app(&self) -> Result<Vec<String>, BackendError> {
        read::waiting_any_app(&self.store).await
    }

    pub async fn projects(&self) -> Result<Vec<HostProject>, BackendError> {
        self.core.projects().await
    }

    pub async fn project(&self, id: &str) -> Result<HostProject, BackendError> {
        self.core.project(id).await
    }

    pub async fn open_project(&self, cwd: String) -> Result<HostProject, BackendError> {
        self.core.open_project(cwd).await
    }

    pub fn text_runs(&self) -> &TextRuns {
        self.core.text_runs()
    }

    pub async fn apply_generated_title(
        &self,
        id: &SessionId,
        expected: String,
        title: Option<String>,
        linked: Option<LinkedWorkItem>,
    ) -> Result<(), BackendError> {
        self.core
            .apply_generated_title(id, expected, title, linked)
            .await
    }

    pub async fn branch_named(
        &self,
        id: &SessionId,
        temporary: String,
        branch: String,
    ) -> Result<(), BackendError> {
        self.core.branch_named(id, temporary, branch).await
    }

    pub fn begin_branch_switch(
        &self,
        hold: CheckoutHold,
    ) -> Result<BranchSwitchGuard, BackendError> {
        self.core.begin_branch_switch(hold)
    }

    pub async fn session_ids_in_path(
        &self,
        path: &Path,
        home: Option<&Path>,
    ) -> Result<Vec<String>, BackendError> {
        self.core.session_ids_in_path(path, home).await
    }

    pub fn providers_in_path<'a>(
        &'a self,
        path: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        self.core.providers_in_path(path)
    }

    pub fn forget_idle_providers(&self, ids: Vec<String>) -> BoxFuture<'_, ()> {
        self.core.forget_idle_providers(ids)
    }

    pub fn detach_for_removal<'a>(
        &'a self,
        path: &'a Path,
        main: &'a Path,
        home: Option<&'a Path>,
        identity: Option<removal::WorktreeIdentity>,
        expected: Option<Vec<String>>,
    ) -> BoxFuture<'a, Result<Vec<removal::RemovalJournalEntry>, BackendError>> {
        self.core
            .detach_for_removal(path, main, home, identity, expected)
    }

    pub fn finish_removal<'a>(
        &'a self,
        path: &'a Path,
        restore: Vec<removal::RemovalJournalEntry>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        self.core.finish_removal(path, restore)
    }

    pub async fn removal_journal(
        &self,
        path: &Path,
    ) -> Result<Option<RemovalJournal>, BackendError> {
        self.core.removal_journal(path).await
    }
}

pub fn queued_turn_anchor(session_id: &str, queue_id: &str) -> String {
    super::core::queue::drain_command_id(session_id, queue_id).0
}

pub fn fallback_continue_id(session_id: &str, run_id: &str) -> String {
    super::fallback::continue_id(session_id, run_id)
}

pub mod removal {
    pub use crate::removals::{
        Instance, RemovalJournalEntry, WorktreeIdentity, check, forget_marker, mark,
    };
}

pub mod read {
    pub use crate::read::{
        app, linked, project, session, session_any_app, summary, summary_any_app, waiting_any_app,
    };
}

pub mod tx {
    use rusqlite::Connection;

    use crate::store::SessionStore;
    use minicode_kernel::error::BackendError;
    use minicode_protocol::AppId;
    use minicode_protocol::sessions::{Block, HostProject, HostSession, HostSessionSummary};

    pub fn summary(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<HostSessionSummary>, BackendError> {
        Ok(SessionStore::summary(conn, id)?)
    }

    pub fn session(conn: &Connection, id: &str) -> Result<Option<HostSession>, BackendError> {
        Ok(SessionStore::find(conn, id)?)
    }

    pub fn queued_ids(conn: &Connection, id: &str) -> Result<Option<Vec<String>>, BackendError> {
        Ok(SessionStore::queued_ids(conn, id)?)
    }

    pub fn block(
        conn: &Connection,
        id: &str,
        block_id: &str,
    ) -> Result<Option<Block>, BackendError> {
        Ok(SessionStore::block(conn, id, block_id)?)
    }

    pub fn app(conn: &Connection, id: &str) -> Result<Option<AppId>, BackendError> {
        Ok(SessionStore::app(conn, id)?)
    }

    pub fn project(conn: &Connection, id: &str) -> Result<HostProject, BackendError> {
        Ok(SessionStore::project(conn, id)?)
    }
}
