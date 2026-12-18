use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use futures::future::join_all;
use tokio::sync::{mpsc, oneshot};

use super::super::agents::grants::TurnGrant;
use super::super::attributes::{self, AttributePatch};
use super::super::decide::{SessionState, fields_changed, stamp_stopped_by};
use super::super::delete::{self, Deleted, subtree};
use super::super::errors::SessionError;
use super::super::metadata::SessionPatch;
use super::super::ports::{ActionDetail, ActionFact, AfterCommit, AutomationDeliveries, Deletion};
use super::super::store::{SaveEvent, SessionStore, publish_saved};
use super::{CoreMsg, SessionCore, SessionCoreHandle};
use crate::api::SessionEvent;
use minicode_harness::admission::{OccupantOwner, StopOccupant};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    Actor, HostSession, HostSessionSummary, SessionDeleteResult, SessionStatus, SessionUpdateResult,
};
use minicode_runtime::blobs::{BlobId, BlobOwner};
use minicode_runtime::receipts;
use minicode_transcript::apply::ChangedBlocks;

mod deliveries;
mod retiring;
mod saving;

const DELETE_RETIRED: &str = "sessions.delete.retired";

const DELETE_STOPPED: &str = "sessions.delete.stopped";

const DELETE_COMMIT_REFUSED: &str = "sessions.delete.commit_refused";

const DELETE_BEFORE_COLLECT: &str = "sessions.delete.before_collect";

#[derive(Debug, Clone, Default)]
pub(crate) struct Retiring(Arc<Mutex<retiring::Ids>>);

#[derive(Debug, Clone)]
pub(crate) struct Receipt {
    pub command_id: CommandId,
    pub signature: String,
}

pub(crate) enum LifecycleMsg {
    Stop {
        session_id: String,
        grant: Option<TurnGrant>,
        child_run: Option<String>,
        reply: oneshot::Sender<Result<bool, SessionError>>,
    },
    Update {
        session_id: String,
        owner: Option<AppId>,
        project_id: Option<String>,
        change: Box<Change>,
        receipt: Option<Receipt>,
        grant: Option<TurnGrant>,
        reply: oneshot::Sender<Result<SessionUpdateResult, SessionError>>,
    },
    Archive {
        session_id: String,
        archived: bool,
        grant: TurnGrant,
        reply: oneshot::Sender<Result<(SessionUpdateResult, u32), SessionError>>,
    },
    MarkSeen {
        session_id: String,
        owner: AppId,
        project_id: String,
        reply: oneshot::Sender<Result<HostSessionSummary, SessionError>>,
    },
    Delete {
        session_id: String,
        members: Vec<String>,
        receipt: Option<Receipt>,
        kept_uploads: Vec<BlobId>,
        reply: oneshot::Sender<Result<SessionDeleteResult, SessionError>>,
    },
}

impl LifecycleMsg {
    pub(super) fn session_id(&self) -> &str {
        match self {
            LifecycleMsg::Stop { session_id, .. }
            | LifecycleMsg::Update { session_id, .. }
            | LifecycleMsg::Archive { session_id, .. }
            | LifecycleMsg::MarkSeen { session_id, .. }
            | LifecycleMsg::Delete { session_id, .. } => session_id,
        }
    }

    pub(crate) fn delete_undone_create(
        session_id: &str,
        kept_uploads: Vec<BlobId>,
        reply: oneshot::Sender<Result<SessionDeleteResult, SessionError>>,
    ) -> LifecycleMsg {
        LifecycleMsg::Delete {
            session_id: session_id.to_owned(),
            members: vec![session_id.to_owned()],
            receipt: None,
            kept_uploads,
            reply,
        }
    }
}

pub(crate) enum Retired {
    Replayed(SessionDeleteResult),
    Members(Vec<String>),
}

struct Stop {
    reply: oneshot::Sender<Result<bool, SessionError>>,
    ran: bool,
}

pub(crate) struct Lifecycle {
    pub retiring: Retiring,
    stops: HashMap<String, Vec<Stop>>,
    deliveries: Option<Arc<dyn AutomationDeliveries>>,
}

impl Lifecycle {
    pub(crate) fn new(
        retiring: Retiring,
        deliveries: Option<Arc<dyn AutomationDeliveries>>,
    ) -> Lifecycle {
        Lifecycle {
            retiring,
            stops: HashMap::new(),
            deliveries,
        }
    }
}

impl SessionCoreHandle {
    pub async fn stop_session(&self, id: &SessionId) -> Result<bool, BackendError> {
        self.stop_as(id, None, None).await
    }

    pub async fn stop_session_as(
        &self,
        id: &SessionId,
        grant: TurnGrant,
    ) -> Result<bool, BackendError> {
        self.stop_as(id, Some(grant), None).await
    }

    pub(crate) async fn stop_as(
        &self,
        id: &SessionId,
        grant: Option<TurnGrant>,
        child_run: Option<String>,
    ) -> Result<bool, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Stop {
            session_id: id.0.clone(),
            grant,
            child_run,
            reply,
        };
        self.ask(message, answer).await
    }

    pub async fn update_session(
        &self,
        owner: AppId,
        id: &SessionId,
        patch: SessionPatch,
    ) -> Result<HostSessionSummary, BackendError> {
        patch.check(self.linked())?;
        self.update(Some(owner), &id.0, None, Change::of(patch), None, None)
            .await
            .map(|updated| updated.session)
    }

    pub async fn update_session_as(
        &self,
        id: &SessionId,
        patch: SessionPatch,
        grant: TurnGrant,
    ) -> Result<HostSessionSummary, BackendError> {
        patch.check(self.linked())?;
        let owner = grant.app;
        self.update(
            Some(owner),
            &id.0,
            None,
            Change::of(patch),
            None,
            Some(grant),
        )
        .await
        .map(|updated| updated.session)
    }

    pub async fn archive_session_as(
        &self,
        id: &SessionId,
        archived: bool,
        grant: TurnGrant,
    ) -> Result<(SessionUpdateResult, u32), BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Archive {
            session_id: id.0.clone(),
            archived,
            grant,
            reply,
        };
        self.ask(message, answer).await
    }

    pub(crate) async fn stop_and_archive(
        &self,
        owner: AppId,
        session_id: &str,
        project_id: &str,
        change: Change,
        receipt: Receipt,
    ) -> Result<SessionUpdateResult, BackendError> {
        let stored = receipt.clone();
        let replayed = self
            .store
            .read(move |conn| {
                let tx = conn.unchecked_transaction()?;
                Ok(receipts::lookup::<SessionUpdateResult>(
                    &tx,
                    &stored.command_id,
                    &stored.signature,
                ))
            })
            .await
            .map_err(SessionError::from)?
            .map_err(SessionError::from)?;
        if let Some(summary) = replayed {
            return Ok(summary);
        }
        let retired = self
            .retire(session_id, Some(owner), Some(project_id), None)
            .await?;
        let members = match retired {
            Retired::Members(members) => members,
            Retired::Replayed(_) => Vec::new(),
        };
        let ids: Vec<SessionId> = members.iter().cloned().map(SessionId).collect();
        let stops = ids.iter().map(|member| self.stop_session(member));
        let stopped: Result<Vec<bool>, BackendError> = join_all(stops).await.into_iter().collect();
        let archived = match stopped {
            Ok(_) => {
                self.update(
                    Some(owner),
                    session_id,
                    Some(project_id),
                    change,
                    Some(receipt),
                    None,
                )
                .await
            }
            Err(error) => Err(error),
        };
        self.retiring.remove(&members);
        if archived.is_err() {
            self.retire_failed(&members).await;
        }
        archived
    }

    pub async fn delete_session(&self, id: &SessionId) -> Result<(), BackendError> {
        match self.retire(&id.0, None, None, None).await? {
            Retired::Members(members) => self.delete_retired(&id.0, members, None).await.map(drop),
            Retired::Replayed(_) => Ok(()),
        }
    }

    pub fn is_retiring(&self, id: &SessionId) -> bool {
        self.retiring.contains(&id.0)
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    pub(crate) async fn update(
        &self,
        owner: Option<AppId>,
        session_id: &str,
        project_id: Option<&str>,
        change: Change,
        receipt: Option<Receipt>,
        grant: Option<TurnGrant>,
    ) -> Result<SessionUpdateResult, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Update {
            session_id: session_id.to_owned(),
            owner,
            project_id: project_id.map(str::to_owned),
            change: Box::new(change),
            receipt,
            grant,
            reply,
        };
        self.ask(message, answer).await
    }

    pub(crate) async fn mark_seen(
        &self,
        owner: AppId,
        session_id: &str,
        project_id: &str,
    ) -> Result<HostSessionSummary, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::MarkSeen {
            session_id: session_id.to_owned(),
            owner,
            project_id: project_id.to_owned(),
            reply,
        };
        self.ask(message, answer).await
    }

    pub(crate) async fn retire(
        &self,
        session_id: &str,
        owner: Option<AppId>,
        project_id: Option<&str>,
        receipt: Option<&Receipt>,
    ) -> Result<Retired, BackendError> {
        let (id, project, receipt, agents) = (
            session_id.to_owned(),
            project_id.map(str::to_owned),
            receipt.cloned(),
            self.deps.agents.clone(),
        );
        let found = self
            .store
            .read(move |conn| {
                let tx = conn.unchecked_transaction()?;
                Ok(retiring::admit_deletion(
                    &tx,
                    &id,
                    owner,
                    project.as_deref(),
                    receipt.as_ref(),
                    agents.as_deref(),
                ))
            })
            .await
            .map_err(SessionError::from)??;
        if let Retired::Members(members) = &found {
            self.retiring.insert(members);
            tracing::info!(
                event = "sessions.delete",
                subsystem = "sessions",
                outcome = "preparing",
                session = session_id,
                members = members.len(),
            );
        }
        Ok(found)
    }

    pub(crate) async fn delete_retired(
        &self,
        session_id: &str,
        members: Vec<String>,
        receipt: Option<Receipt>,
    ) -> Result<SessionDeleteResult, BackendError> {
        let deleted = self.stop_and_delete(session_id, &members, receipt).await;
        self.retiring.remove(&members);
        if let Err(error) = &deleted {
            self.retire_failed(&members).await;
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.delete",
                subsystem = "sessions",
                outcome = "error",
                session = session_id,
                "the deletion failed, and its sessions take commands again: {error}"
            );
        }
        deleted
    }

    async fn stop_and_delete(
        &self,
        session_id: &str,
        members: &[String],
        receipt: Option<Receipt>,
    ) -> Result<SessionDeleteResult, BackendError> {
        testing::pause(DELETE_RETIRED);
        let ids: Vec<SessionId> = members.iter().cloned().map(SessionId).collect();
        let stops = ids.iter().map(|member| self.stop_session(member));
        for stopped in join_all(stops).await {
            stopped?;
        }
        testing::pause(DELETE_STOPPED);
        if testing::fault(DELETE_COMMIT_REFUSED) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "The test refused the deletion's commit.",
            ));
        }
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Delete {
            session_id: session_id.to_owned(),
            members: members.to_vec(),
            receipt,
            kept_uploads: Vec::new(),
            reply,
        };
        self.ask(message, answer).await
    }

    async fn ask<T>(
        &self,
        message: LifecycleMsg,
        answer: oneshot::Receiver<Result<T, SessionError>>,
    ) -> Result<T, BackendError> {
        self.inbox
            .send(CoreMsg::Lifecycle(message))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Change {
    pub patch: SessionPatch,
    pub user_unarchive: bool,
    pub attributes: Option<AttributePatch>,
    pub expected_revision: Option<u64>,
    pub unless_kept: bool,
    pub unless_held: bool,
}

impl Change {
    pub(crate) fn of(patch: SessionPatch) -> Change {
        Change {
            patch,
            ..Change::default()
        }
    }
}

pub(crate) fn updated(
    current: &HostSession,
    saved_revision: u64,
    patch: &SessionPatch,
    actor: &Actor,
    now: i64,
) -> HostSession {
    let mut next = current.clone();
    next.revision = saved_revision + 1;
    if let Some(title) = &patch.title {
        next.session.title = title.trim().to_owned();
    }
    if let Some(archived) = patch.archived
        && archived != next.archived
    {
        next.archived = archived;
        next.archived_at = archived.then_some(now);
        next.archived_by = (archived && !actor.is_user()).then(|| actor.clone());
        if archived {
            next.session.sending.clear();
            if let Some(limit) = next.session.usage_limit.as_mut() {
                limit.resume_at_reset = false;
            }
        }
    }
    if let Some(link) = &patch.linked_work_item {
        next.session.linked_work_item = link.clone();
    }
    if let Some(models) = &patch.fallback_models {
        next.session.fallback_disabled = models.as_ref().is_some_and(Vec::is_empty);
        next.session.fallback_models = models.clone().unwrap_or_default();
    }
    if let Some(automation) = &patch.automation_id {
        next.session.automation_id = Some(automation.clone());
    }
    if let Some(seen_at) = patch.seen_at {
        next.seen_at = Some(seen_at);
    }
    next
}

pub(crate) fn stop_outcome(process: bool, running: bool, settle_retry: bool) -> Option<bool> {
    if process || (running && !settle_retry) {
        None
    } else {
        Some(!running)
    }
}

enum Committed {
    Replayed(SessionDeleteResult),
    Deleted(Deleted, SessionDeleteResult, Option<AfterCommit>),
}

impl SessionCore {
    pub(super) async fn lifecycle(&mut self, message: LifecycleMsg) -> Option<String> {
        match message {
            LifecycleMsg::Stop {
                session_id,
                grant,
                child_run,
                reply,
            } => {
                if let Some(expected) = &child_run {
                    let state = self.state.sessions.get(&session_id);
                    let allowed = state.is_some_and(|s| {
                        let host = &s.value;
                        let session = &host.session;
                        grant.as_ref().is_some_and(|g| {
                            g.mode == crate::agents::AgentMode::Orchestrate
                                && g.app == AppId::MINICODE
                                && session.parent_session_id.as_ref() == Some(&g.session_id)
                        }) && s
                            .run
                            .as_ref()
                            .is_some_and(|r| r.id == *expected && !r.cancelled && !r.storage_failed)
                            && !host.archived
                            && !session.worktree_removed
                            && !self.reports_held(&session_id)
                            && !self.lifecycle.retiring.contains(&session_id)
                            && !self.rotation_admission_held(host)
                            && session.usage_limit.is_none()
                            && session.queue_status
                                != Some(minicode_protocol::sessions::QueueStatus::Paused)
                            && !self.state.holds.contains_key(&session_id)
                            && session.sending.is_empty()
                            && crate::agents::interactions::pending_interaction(session).is_none()
                    });
                    if !allowed {
                        let _ = reply.send(Err(SessionError::Unsupported {
                            reason: "child_interrupt_unavailable",
                            message: "Only an eligible running turn of the caller's attached child can be interrupted".into(),
                        }));
                        return None;
                    }
                }
                let refused = match &grant {
                    Some(grant) => match self.check_grant(grant).await {
                        Ok(()) => self.check_agent_target(&session_id, grant.app).await.err(),
                        Err(error) => Some(error),
                    },
                    None => None,
                };
                match refused {
                    Some(error) => {
                        let _ = reply.send(Err(error));
                    }
                    None => match self.supersede_rotation(&session_id).await {
                        Ok(()) => match self.settle_left_running(&session_id, None).await {
                            Ok(Some(_)) => {
                                let _ = reply.send(Ok(true));
                            }
                            Ok(None) => {
                                let actor = match &grant {
                                    Some(grant) => Actor::agent(&grant.session_id),
                                    None => Actor::user(),
                                };
                                self.stop_by(&session_id, Some(actor), reply);
                            }
                            Err(error) => {
                                let _ = reply.send(Err(error));
                            }
                        },
                        Err(error) => {
                            let _ = reply.send(Err(error));
                        }
                    },
                }
                Some(session_id)
            }
            LifecycleMsg::Update {
                session_id,
                owner,
                project_id,
                change,
                receipt,
                grant,
                reply,
            } => {
                let updated = match &grant {
                    Some(grant) => self.check_grant(grant).await,
                    None => Ok(()),
                };
                let actor = match &grant {
                    Some(grant) => Actor::agent(&grant.session_id),
                    None => Actor::user(),
                };
                let updated = match updated {
                    Ok(()) => {
                        self.update(
                            &session_id,
                            owner,
                            project_id.as_deref(),
                            &change,
                            receipt,
                            actor,
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                let _ = reply.send(updated.map(|(summary, _)| summary));
                Some(session_id)
            }
            LifecycleMsg::Archive {
                session_id,
                archived,
                grant,
                reply,
            } => {
                let change = Change {
                    unless_held: archived,
                    ..Change::of(SessionPatch {
                        archived: Some(archived),
                        ..SessionPatch::default()
                    })
                };
                let updated = match self.check_grant(&grant).await {
                    Ok(()) => {
                        self.update(
                            &session_id,
                            Some(grant.app),
                            None,
                            &change,
                            None,
                            Actor::agent(&grant.session_id),
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                let _ = reply.send(updated);
                Some(session_id)
            }
            LifecycleMsg::MarkSeen {
                session_id,
                owner,
                project_id,
                reply,
            } => {
                let updated = self
                    .mark_seen(&session_id, owner, &project_id, self.clock.now_ms())
                    .await;
                let _ = reply.send(updated);
                Some(session_id)
            }
            LifecycleMsg::Delete {
                session_id,
                members,
                receipt,
                kept_uploads,
                reply,
            } => {
                for member in &members {
                    self.grants.forget(member);
                }
                match self
                    .delete(&session_id, &members, receipt, kept_uploads)
                    .await
                {
                    Ok((result, orphans, removed)) => {
                        let (blobs, hooks) = (Arc::clone(&self.blobs), self.hooks.clone());
                        let launcher = Arc::clone(&self.launcher);
                        tokio::spawn(async move {
                            testing::pause(DELETE_BEFORE_COLLECT);
                            blobs.collect(orphans).await;
                            for deleted in removed {
                                if let Err(error) = launcher.remove_objectives_file(&deleted) {
                                    tracing::warn!(
                                        error_kind = %error.cause(),
                                        event = "sessions.delete",
                                        subsystem = "sessions",
                                        outcome = "error",
                                        session = %deleted,
                                        "cannot remove the deleted session's objectives file: {error}"
                                    );
                                }
                                if let Some(hooks) = &hooks
                                    && let Err(error) = hooks.forget(&deleted).await
                                {
                                    tracing::warn!(
                                        error_kind = %error.cause(),
                                        event = "sessions.delete",
                                        subsystem = "sessions",
                                        outcome = "error",
                                        session = %deleted,
                                        "cannot remove the deleted session's checkpoint: {error}"
                                    );
                                }
                            }
                            let _ = reply.send(Ok(result));
                        });
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                for member in &members {
                    self.release_if_idle(member);
                }
                Some(session_id)
            }
        }
    }

    pub(super) fn stop(
        &mut self,
        session_id: &str,
        reply: oneshot::Sender<Result<bool, SessionError>>,
    ) {
        self.stop_by(session_id, None, reply);
    }

    pub(super) fn stop_by(
        &mut self,
        session_id: &str,
        actor: Option<Actor>,
        reply: oneshot::Sender<Result<bool, SessionError>>,
    ) {
        if let (Some(actor), Some(state)) = (actor, self.state.sessions.get_mut(session_id)) {
            let current = state.clone();
            if let Some(id) = stamp_stopped_by(&mut state.value.session, &current, actor) {
                state.pending.ids.push(id);
            }
        }
        let ran = match self.running_mut(session_id) {
            Some(run) => {
                run.cancelled = true;
                let run_id = run.id.clone();
                if let Some(runtime) = self.runtime.get(session_id) {
                    runtime.stop_submit(&run_id);
                }
                true
            }
            None => false,
        };
        self.lifecycle
            .stops
            .entry(session_id.to_owned())
            .or_default()
            .push(Stop { reply, ran });
        self.park(session_id);
    }

    pub(super) fn stopping(&self, session_id: &str) -> bool {
        self.lifecycle.stops.contains_key(session_id)
    }

    pub(super) fn answer_stops(&mut self, session_id: &str) {
        if !self.stopping(session_id) {
            return;
        }
        let runtime = self.runtime.get(session_id);
        let process = runtime.is_some_and(|runtime| runtime.process.is_some());
        let retrying = runtime.is_some_and(|runtime| runtime.settle_retry);
        let running = self.running(session_id).is_some();
        let Some(settled) = stop_outcome(process, running, retrying) else {
            return;
        };
        for Stop { reply, ran } in self.lifecycle.stops.remove(session_id).unwrap_or_default() {
            let _ = reply.send(if settled {
                Ok(ran)
            } else {
                Err(SessionError::NotSettled(session_id.to_owned()))
            });
        }
    }

    pub(super) async fn attached_below(&self, id: &str) -> Result<Vec<String>, SessionError> {
        let (root, agents) = (id.to_owned(), self.agents.clone());
        let mut members = self
            .store
            .read(move |conn| Ok(subtree(conn, &root, agents.as_deref())))
            .await??;
        members.remove(0);
        Ok(members)
    }

    async fn delete(
        &mut self,
        session_id: &str,
        members: &[String],
        receipt: Option<Receipt>,
        kept_uploads: Vec<BlobId>,
    ) -> Result<(SessionDeleteResult, Vec<BlobId>, Vec<String>), SessionError> {
        if self.state.closing {
            return Err(SessionError::Stopping);
        }
        if let Some(receipt) = &receipt
            && let Some(result) = self.stored(receipt).await?
        {
            return Ok((result, Vec::new(), Vec::new()));
        }
        for member in members {
            let process = self
                .runtime
                .get(member)
                .is_some_and(|runtime| runtime.process.is_some());
            if process || self.running(member).is_some() {
                return Err(SessionError::NotSettled(member.clone()));
            }
            self.flush(member).await?;
        }
        let result = SessionDeleteResult {
            session_id: session_id.to_owned(),
            deleted: true,
            paused_automations: Vec::new(),
        };
        let (blobs, now) = (Arc::clone(&self.blobs), self.clock.now_ms());
        let mut recorded = result.clone();
        let (retired, agents) = (members.to_vec(), self.agents.clone());
        let (deletions, deliveries) = (self.deletions.clone(), self.lifecycle.deliveries.clone());
        let app = self
            .state
            .sessions
            .get(session_id)
            .map(|state| state.value.app);
        let undone_owner = BlobOwner::Session(SessionId(session_id.to_owned()));
        let deletion = Deletion {
            operation: receipt.as_ref().map_or_else(
                || format!("delete-{session_id}"),
                |receipt| receipt.command_id.0.clone(),
            ),
            actor: Actor::user(),
        };
        let told = !self.lifecycle.retiring.unannounced(session_id);
        let committed = SessionStore::write(&self.store, move |tx| {
            if let Some(receipt) = &receipt
                && let Some(result) = receipts::lookup(tx, &receipt.command_id, &receipt.signature)?
            {
                return Ok(Committed::Replayed(result));
            }
            blobs.unbind_and_keep(tx, &undone_owner, &kept_uploads)?;
            let deleted = delete::delete_rows(
                tx,
                &retired,
                &*blobs,
                agents.as_deref(),
                deletions.as_deref(),
                told.then_some(&deletion),
            )?;
            let paused = match deleted.removed.first().map(|removed| removed.app).or(app) {
                Some(app) => deliveries::pause(deliveries.as_deref(), tx, app, &retired, true)?,
                None => (Vec::new(), None),
            };
            recorded.paused_automations = paused.0;
            if let Some(receipt) = &receipt {
                receipts::record(tx, &receipt.command_id, &receipt.signature, &recorded, now)?;
            }
            Ok(Committed::Deleted(deleted, recorded, paused.1))
        })
        .await?;
        let (deleted, result) = match committed {
            Committed::Replayed(result) => return Ok((result, Vec::new(), Vec::new())),
            Committed::Deleted(deleted, result, wake) => {
                deliveries::woken(wake);
                (deleted, result)
            }
        };
        let mut projects: Vec<&str> = Vec::new();
        for removed in &deleted.removed {
            self.state.sessions.remove(&removed.id);
            self.runtime.remove(&removed.id);
            self.rotations.forget_member(&removed.id);
            self.usage.forget(&removed.id);
            self.idle.forget(&removed.id);
            self.checkpoints.release(&removed.id);
            self.preparations.release(&removed.id);
            self.unwritten.forget(&removed.id);
            self.drop_background_news(&removed.id);
            self.pending_recipients.remove(&removed.id);
            self.wake_ends.remove(&removed.id);
            self.held_reports.remove(&removed.id);
            self.held_banners.remove(&removed.id);
            self.attention.remove(&removed.id);
            self.state.holds.remove(&removed.id);
            self.state.awaiting_wake.remove(&removed.id);
            self.state.native_safe_ready.remove(&removed.id);
            self.state.native_safe_disabled.remove(&removed.id);
            self.events.publish(SessionEvent::Changed {
                session_id: SessionId(removed.id.clone()),
                app: removed.app,
                revision: removed.revision + 1,
            });
            self.events.publish(SessionEvent::ListChanged {
                project_id: removed.project_id.clone(),
                session: Some(SessionId(removed.id.clone())),
            });
            if !projects.contains(&removed.project_id.as_str()) {
                projects.push(&removed.project_id);
            }
        }
        for project_id in projects {
            self.events.publish(SessionEvent::Deleted {
                project_id: project_id.to_owned(),
            });
        }
        let removed: Vec<String> = deleted.removed.into_iter().map(|gone| gone.id).collect();
        self.release_rotation_admissions().await;
        Ok((result, deleted.orphans, removed))
    }

    async fn stored<R>(&self, receipt: &Receipt) -> Result<Option<R>, SessionError>
    where
        R: serde::de::DeserializeOwned + Send + 'static,
    {
        let receipt = receipt.clone();
        let found = self
            .store
            .read(move |conn| {
                let tx = conn.unchecked_transaction()?;
                Ok(receipts::lookup(
                    &tx,
                    &receipt.command_id,
                    &receipt.signature,
                ))
            })
            .await?;
        Ok(found?)
    }
}

pub(crate) fn session_owner(
    outbox: &mpsc::Sender<CoreMsg>,
    session_id: SessionId,
) -> OccupantOwner {
    let stopper = SessionStopper(outbox.downgrade());
    let id = session_id.clone();
    let stop: StopOccupant = Arc::new(move || {
        let (stopper, id) = (stopper.clone(), id.clone());
        async move {
            if let Err(error) = stopper.stop(&id).await {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.account_stop",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %id,
                    "an account change couldn't settle the session: {error}"
                );
            }
        }
        .boxed()
    });
    OccupantOwner::SessionTurn { session_id, stop }
}

#[derive(Clone)]
struct SessionStopper(mpsc::WeakSender<CoreMsg>);

impl SessionStopper {
    async fn stop(&self, id: &SessionId) -> Result<bool, BackendError> {
        let Some(inbox) = self.0.upgrade() else {
            return Ok(false);
        };
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Stop {
            session_id: id.0.clone(),
            grant: None,
            child_run: None,
            reply,
        };
        inbox
            .send(CoreMsg::Lifecycle(message))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
}

#[cfg(test)]
mod tests;
