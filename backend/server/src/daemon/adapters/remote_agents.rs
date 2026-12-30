use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_agents::{AgentCaller, AgentRemoteChildren, RemoteChildrenDb, RemoteStartInput};
use minicode_jobs::JobStore;
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::agent::WatchedSession;
use minicode_protocol::sessions::AgentMessage;
use minicode_remote_agents::{
    ProjectMachineAccess, RemoteAgentsService, RemoteOutcomeWriter, RemoteTreePauseCheck,
    StartRemoteChildRequest, has_link_conn, has_working_child_conn, live_child_count_conn,
    mark_children_archiving_for_parents, stop_children_for_parents, watching_for_conn,
};
use minicode_sessions::agents::AgentMode;
use rusqlite::{Connection, Transaction};
use serde_json::{Value, json};

pub(crate) struct DaemonRemoteChildrenDb {
    clock: Clock,
}

impl DaemonRemoteChildrenDb {
    pub(crate) fn new(clock: Clock) -> DaemonRemoteChildrenDb {
        DaemonRemoteChildrenDb { clock }
    }
}

impl RemoteChildrenDb for DaemonRemoteChildrenDb {
    fn has_link(
        &self,
        conn: &Connection,
        watcher_id: &str,
        child_id: &str,
    ) -> rusqlite::Result<bool> {
        has_link_conn(conn, watcher_id, child_id)
    }

    fn has_working_child(&self, conn: &Connection, parent_id: &str) -> rusqlite::Result<bool> {
        has_working_child_conn(conn, parent_id)
    }

    fn live_child_count(&self, conn: &Connection, parent_id: &str) -> rusqlite::Result<usize> {
        live_child_count_conn(conn, parent_id)
    }

    fn watching_for(
        &self,
        conn: &Connection,
        parent_id: &str,
    ) -> rusqlite::Result<Vec<WatchedSession>> {
        watching_for_conn(conn, parent_id)
    }

    fn on_parent_archived(&self, tx: &Transaction<'_>, parent_id: &str) -> rusqlite::Result<()> {
        let now = self.clock.now_ms();
        let _ = mark_children_archiving_for_parents(tx, &[parent_id.to_owned()], now)?;
        Ok(())
    }

    fn stop_children(
        &self,
        tx: &Transaction<'_>,
        parent_ids: &[String],
        command: &str,
    ) -> rusqlite::Result<Vec<(String, String)>> {
        stop_children_for_parents(tx, parent_ids, command, self.clock.now_ms())
    }
}

pub(crate) struct DaemonRemoteOutcomeWriter;

impl RemoteOutcomeWriter for DaemonRemoteOutcomeWriter {
    fn enqueue_remote_outcome(
        &self,
        tx: &Transaction<'_>,
        delivery_id: &str,
        parent_id: &str,
        child_id: &str,
        turn_id: &str,
        message: &AgentMessage,
    ) -> rusqlite::Result<bool> {
        minicode_agents::ledger::enqueue_remote_outcome(
            tx,
            delivery_id,
            parent_id,
            child_id,
            turn_id,
            message,
        )
    }
}

pub(crate) struct DaemonRemoteTreePauseCheck;

impl RemoteTreePauseCheck for DaemonRemoteTreePauseCheck {
    fn is_tree_paused(&self, tx: &Transaction<'_>, session_id: &str) -> rusqlite::Result<bool> {
        minicode_agents::ledger::tree_paused_tx(tx, session_id)
    }
}

pub(crate) struct DaemonProjectMachineAccess {
    job_store: JobStore,
}

impl DaemonProjectMachineAccess {
    pub(crate) fn new(job_store: JobStore) -> DaemonProjectMachineAccess {
        DaemonProjectMachineAccess { job_store }
    }
}

impl ProjectMachineAccess for DaemonProjectMachineAccess {
    fn is_machine_allowed<'a>(
        &'a self,
        project_id: &'a str,
        environment_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let project_id = project_id.to_owned();
        let env_id = environment_id.to_owned();
        async move {
            let allowed = self.job_store.allowed_machines(&project_id).await?;
            Ok(allowed.iter().any(|id| id == &env_id))
        }
        .boxed()
    }
}

pub(crate) struct DaemonAgentRemoteChildren {
    service: Arc<RemoteAgentsService>,
}

impl DaemonAgentRemoteChildren {
    pub(crate) fn new(service: Arc<RemoteAgentsService>) -> DaemonAgentRemoteChildren {
        DaemonAgentRemoteChildren { service }
    }

    async fn visible_link(
        &self,
        caller: &AgentCaller,
        child_id: &str,
    ) -> Result<Option<minicode_remote_agents::LinkRecord>, BackendError> {
        let Some(link) = self.service.store().get_link(child_id).await? else {
            return Ok(None);
        };
        if link.app != caller.app {
            return Ok(None);
        }
        if caller.mode != AgentMode::Operator && link.parent_session_id != caller.session.0 {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("session {child_id} was not found"),
            ));
        }
        Ok(Some(link))
    }
}

impl AgentRemoteChildren for DaemonAgentRemoteChildren {
    fn start<'a>(&'a self, input: RemoteStartInput) -> BoxFuture<'a, Result<Value, BackendError>> {
        async move {
            let title = input.title.clone();
            let reply = self
                .service
                .start_remote_child(StartRemoteChildRequest {
                    app: input.app,
                    parent_session_id: input.parent_session_id,
                    project_id: input.project_id,
                    checkout_root: input.checkout_root,
                    repository_key: input.repository_key,
                    machine: input.machine,
                    title: input.title,
                    prompt: input.prompt,
                    harness: input.harness,
                    model: input.model,
                    model_settings: input.model_settings,
                    runtime_mode: input.runtime_mode,
                    caller_is_remote_child: input.caller_is_remote_child,
                })
                .await?;
            Ok(json!({
                "sessionId": reply.child_id,
                "name": title,
                "machine": reply.machine_name,
                "harness": reply.harness,
                "model": reply.model,
                "next": format!(
                    "Working on {}. Its outcome and branch arrive here as <minicode kind=\"outcome\"> when its turn ends, so don't poll. Follow up: minicode-cli sessions send --to {} --prompt <text>",
                    reply.machine_name, reply.child_id
                ),
            }))
        }
        .boxed()
    }

    fn list<'a>(
        &'a self,
        caller: &'a AgentCaller,
        include_archived: bool,
    ) -> BoxFuture<'a, Result<Vec<Value>, BackendError>> {
        async move {
            let parent =
                (caller.mode == AgentMode::Orchestrate).then_some(caller.session.0.as_str());
            let links = self
                .service
                .store()
                .list_links(caller.app, parent, include_archived)
                .await?;
            Ok(links
                .iter()
                .map(RemoteAgentsService::describe_link)
                .collect())
        }
        .boxed()
    }

    fn get<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>> {
        async move {
            let Some(link) = self.visible_link(caller, child_id).await? else {
                return Ok(None);
            };
            Ok(Some(RemoteAgentsService::describe_link(&link)))
        }
        .boxed()
    }

    fn read<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        limit: usize,
        max_chars: usize,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>> {
        async move {
            if self.visible_link(caller, child_id).await?.is_none() {
                return Ok(None);
            }
            let page = self
                .service
                .read_remote_child(
                    caller.app,
                    &caller.session.0,
                    caller.mode == AgentMode::Operator,
                    child_id,
                    limit,
                    max_chars,
                )
                .await?;
            Ok(Some(page))
        }
        .boxed()
    }

    fn send<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        command_id: &'a str,
        prompt: &'a str,
        steer: bool,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>> {
        async move {
            if self.visible_link(caller, child_id).await?.is_none() {
                return Ok(None);
            }
            let res = self
                .service
                .send_to_remote_child(
                    caller.app,
                    &caller.session.0,
                    caller.mode == AgentMode::Operator,
                    child_id,
                    command_id,
                    prompt,
                    steer,
                )
                .await?;
            Ok(Some(res))
        }
        .boxed()
    }

    fn stop<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        command_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>> {
        async move {
            if self.visible_link(caller, child_id).await?.is_none() {
                return Ok(None);
            }
            let res = self
                .service
                .stop_remote_child(
                    caller.app,
                    &caller.session.0,
                    caller.mode == AgentMode::Operator,
                    child_id,
                    command_id,
                )
                .await?;
            Ok(Some(res))
        }
        .boxed()
    }

    fn archive<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
        force: bool,
    ) -> BoxFuture<'a, Result<Option<Value>, BackendError>> {
        async move {
            if self.visible_link(caller, child_id).await?.is_none() {
                return Ok(None);
            }
            let res = self
                .service
                .archive_remote_child(
                    caller.app,
                    &caller.session.0,
                    caller.mode == AgentMode::Operator,
                    child_id,
                    force,
                    false,
                )
                .await?;
            Ok(Some(res))
        }
        .boxed()
    }

    fn is_remote_child<'a>(
        &'a self,
        caller: &'a AgentCaller,
        child_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        async move {
            let Some(link) = self.service.store().get_link(child_id).await? else {
                return Ok(false);
            };
            if link.app != caller.app {
                return Ok(false);
            }
            Ok(caller.mode == AgentMode::Operator || link.parent_session_id == caller.session.0)
        }
        .boxed()
    }
}
