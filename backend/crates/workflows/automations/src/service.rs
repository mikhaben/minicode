use minicode_kernel::LogCause;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures::FutureExt;
use futures::future::BoxFuture;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::events::{self, OfferedEvent};
use super::launcher::Launches;
use super::remote::RemoteHosts;
pub use super::store::Reach;
use super::store::{self, read, write};
use super::targets::{self, AutomationTargets};
use minicode_forges::{Forges, WorkItemEvent, WorkItemEventSink};
use minicode_git::automation::AutomationWorkspace;
use minicode_kernel::clock::ZoneSource;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, CommandId};
use minicode_notifications::service::NotificationService;
use minicode_organization::Organization;
use minicode_platform::store::Store;
use minicode_protocol::automations::{
    Acknowledged, Automation, AutomationIdParams, AutomationLink, AutomationRun, AutomationTrigger,
    AutomationTriggerKind, AutomationUpsert, AutomationWorkspaceMode,
    AutomationsDismissFailureParams, AutomationsGrantParams, AutomationsLinksParams,
    AutomationsMarkIssueSeenParams, AutomationsRunNow, AutomationsUpsertParams,
};
use minicode_protocol::inbox::InboxItem;
use minicode_protocol::notifications::Notification;
use minicode_protocol::sessions::TurnState;
use minicode_protocol::settings::{FallbackModel, SettingChange, SettingKey};
use minicode_protocol::{AppId, HarnessId, Method, Namespace};
use minicode_runtime::backend::presentation::Presentation;
use minicode_runtime::receipts;
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::storage::Storage;
use minicode_runtime::{Admitted, ModuleContext};
use minicode_sessions::api::{SessionsApi, fallback_continue_id};
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};

pub struct AutomationDeps {
    pub store: Store,
    pub clock: Clock,
    pub zone: Arc<dyn ZoneSource>,
    pub sessions: SessionsApi,
    pub organization: Organization,
    pub workspace: AutomationWorkspace,
    pub notifications: NotificationService,
    pub settings: SettingsService,
    pub remote: Option<Arc<dyn RemoteHosts>>,
    pub presentation: Presentation,
    pub forges: Forges,
    pub known: KnownIds,
    pub storage: Storage,
}

#[derive(Clone)]
pub struct AutomationsService {
    pub(super) inner: Arc<Inner>,
}

pub(super) struct Inner {
    pub(super) deps: AutomationDeps,
    pub(super) started: OnceLock<ModuleContext>,
    changes: watch::Sender<u64>,
    pub(super) recovery: tokio::sync::Mutex<bool>,
    pub(super) recovered: AtomicBool,
    closing: AtomicBool,
    pub(super) launches: Launches,
    scheduler: Mutex<Option<Owned>>,
    consumed: Mutex<Option<broadcast::Receiver<Vec<Notification>>>>,
}

pub(super) struct Owned {
    pub stop: CancellationToken,
    pub task: JoinHandle<()>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunNowReceipt {
    run_id: String,
}

impl AutomationsService {
    pub fn new(deps: AutomationDeps, outcomes: &AutomationOutcomes) -> AutomationsService {
        AutomationsService {
            inner: Arc::new(Inner {
                deps,
                started: OnceLock::new(),
                changes: outcomes.changes.clone(),
                recovery: tokio::sync::Mutex::new(false),
                recovered: AtomicBool::new(false),
                closing: AtomicBool::new(false),
                launches: Launches::default(),
                scheduler: Mutex::new(None),
                consumed: Mutex::new(None),
            }),
        }
    }

    pub(super) fn store(&self) -> &Store {
        &self.inner.deps.store
    }

    pub(super) fn now(&self) -> i64 {
        self.inner.deps.clock.now_ms()
    }

    pub(crate) fn start(&self, ctx: ModuleContext) {
        if self.inner.started.set(ctx).is_ok() {
            *lock(&self.inner.consumed) = Some(self.inner.deps.notifications.on_consumed());
        }
        self.ensure_scheduler();
    }

    pub(super) fn take_consumed(&self) -> Option<broadcast::Receiver<Vec<Notification>>> {
        lock(&self.inner.consumed).take()
    }

    pub(crate) fn ensure_scheduler(&self) {
        if self.closing() || !self.available() {
            return;
        }
        let mut scheduler = lock(&self.inner.scheduler);
        if scheduler.is_some() {
            return;
        }
        let stop = CancellationToken::new();
        *scheduler = Some(Owned {
            task: tokio::spawn(self.clone().run_scheduler(stop.clone())),
            stop,
        });
    }

    pub(crate) async fn stop(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
        let scheduler = lock(&self.inner.scheduler).take();
        if let Some(scheduler) = scheduler {
            scheduler.stop.cancel();
            let _ = scheduler.task.await;
        }
        self.close_launches().await;
    }

    pub(super) fn closing(&self) -> bool {
        self.inner.closing.load(Ordering::SeqCst)
    }

    pub(super) fn available(&self) -> bool {
        self.inner.started.get().is_some_and(|ctx| {
            ctx.namespace != Namespace::Dev
                || ctx
                    .requests
                    .attached(None)
                    .iter()
                    .any(|client| client.kind.is_interactive())
        })
    }

    pub(super) fn require_available(&self) -> Result<&ModuleContext, BackendError> {
        let Some(ctx) = self.inner.started.get() else {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Automations haven't started yet.",
            )
            .retryable());
        };
        if !self.available() {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Automation launches require an attached desktop in dev.",
            ));
        }
        Ok(ctx)
    }

    pub(super) fn changed(&self) {
        self.inner.changes.send_modify(|revision| *revision += 1);
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    pub async fn list(&self, app: AppId, device: bool) -> Result<Vec<Automation>, BackendError> {
        read(self.store(), move |conn| {
            let mut automations = store::list(conn)?;
            automations.retain(|automation| {
                automation.app == app && !(device && store::is_remote(&automation.definition.cwd))
            });
            for automation in &mut automations {
                targets::describe(conn, automation)?;
            }
            Ok(automations)
        })
        .await
    }

    pub async fn upsert(
        &self,
        params: AutomationsUpsertParams,
        app: AppId,
        device: bool,
        reach: Reach,
    ) -> Result<Automation, BackendError> {
        let now = self.now();
        let mut input = params.automation;
        if device && store::is_remote(&input.cwd) {
            return Err(minicode_protocol::device_direct_only());
        }
        store::validate_upsert(&input, &self.inner.deps.known, &self.inner.deps.forges)?;
        self.check_listed_fallbacks(&input, app).await?;
        if let Some(worktree) = self.check_workspace(&input).await? {
            input.worktree_cwd = worktree;
        }
        self.check_forges(&input, app).await?;
        if input.fallback_models.is_none() {
            input.fallback_models = Some(self.unnamed_fallbacks(&input.id, app).await?);
        }
        let zone = self.zone_now().await?;
        let saved = write(self.store(), move |tx| {
            if device {
                store::refuse_remote(tx, &input.id, app)?;
            }
            store::require_reach(tx, &input.id, app, &reach)?;
            targets::validate_target(tx, &input, app)?;
            let mut saved = store::upsert(tx, input, app, params.must_exist, now, &zone)?;
            targets::forget_untargeted(tx)?;
            targets::describe(tx, &mut saved)?;
            Ok(saved)
        })
        .await?;
        self.changed();
        Ok(saved)
    }

    pub async fn delete(
        &self,
        params: AutomationIdParams,
        app: AppId,
        device: bool,
        reach: Reach,
    ) -> Result<Acknowledged, BackendError> {
        write(self.store(), move |tx| {
            if device {
                store::refuse_remote(tx, &params.id, app)?;
            }
            store::require_reach(tx, &params.id, app, &reach)?;
            store::delete(tx, &params.id, app)?;
            targets::forget_untargeted(tx)
        })
        .await?;
        self.changed();
        Ok(Acknowledged::ok())
    }

    async fn unnamed_fallbacks(
        &self,
        id: &str,
        app: AppId,
    ) -> Result<Vec<FallbackModel>, BackendError> {
        let id = id.to_owned();
        let stored = read(self.store(), move |conn| store::owned(conn, &id, app)).await?;
        if let Some(held) = stored.and_then(|stored| stored.definition.fallback_models) {
            return Ok(held);
        }
        let values = self
            .inner
            .deps
            .settings
            .values(vec![SettingKey::ModelsFallbacks])
            .await?;
        Ok(values
            .into_iter()
            .find_map(|change| match change {
                SettingChange::ModelsFallbacks(list) => Some(list),
                _ => None,
            })
            .unwrap_or_default())
    }

    async fn check_forges(&self, input: &AutomationUpsert, app: AppId) -> Result<(), BackendError> {
        let events: Vec<AutomationTrigger> = input
            .triggers
            .iter()
            .filter(|trigger| trigger.kind != AutomationTriggerKind::Time)
            .cloned()
            .collect();
        if events.is_empty() || store::is_remote(&input.cwd) {
            return Ok(());
        }
        let id = input.id.clone();
        let stored = read(self.store(), move |conn| store::owned(conn, &id, app)).await?;
        if stored.is_some_and(|stored| {
            stored.definition.cwd == input.cwd && stored.definition.triggers == input.triggers
        }) {
            return Ok(());
        }
        let unconnected = |message: String| {
            BackendError::new(ErrorCode::BadRequest, message)
                .with_reason("automation_forge_unconnected")
        };
        let cwd = &input.cwd;
        for forge in self.inner.deps.forges.iter() {
            let kind = forge.descriptor().events.trigger;
            let (Some(tracker), true) = (
                forge.tracker(),
                events.iter().any(|trigger| trigger.kind == kind),
            ) else {
                continue;
            };
            let label = forge.descriptor().label;
            if matches!(tracker.status().await, Ok(status) if !status.connected) {
                return Err(unconnected(format!(
                    "{label} isn't connected on this machine, so a {label} trigger of {cwd} can't \
                     fire. Sign in to {label}, then save again."
                )));
            }
            if matches!(tracker.repositories(cwd).await, Ok(repositories) if repositories.is_empty())
            {
                return Err(unconnected(format!(
                    "{cwd} has no {label} repository, so a {label} trigger there can't fire. \
                     Pick a project whose remote is on {label}, or a time trigger."
                )));
            }
        }
        Ok(())
    }

    async fn check_workspace(
        &self,
        input: &AutomationUpsert,
    ) -> Result<Option<String>, BackendError> {
        if store::is_remote(&input.cwd) {
            return Ok(None);
        }
        let workspace = &self.inner.deps.workspace;
        match input.workspace_mode {
            AutomationWorkspaceMode::Worktree => {
                let base = input.worktree_base.as_deref().unwrap_or("HEAD");
                workspace.check_fresh(&input.cwd, base).await.map(|()| None)
            }
            AutomationWorkspaceMode::Existing => workspace
                .check_existing(&input.cwd, &input.worktree_cwd)
                .await
                .map(Some),
            _ => Ok(None),
        }
    }

    async fn check_listed_fallbacks(
        &self,
        input: &AutomationUpsert,
        app: AppId,
    ) -> Result<(), BackendError> {
        let id = input.id.clone();
        let stored = read(self.store(), move |conn| store::owned(conn, &id, app)).await?;
        let new: Vec<FallbackModel> = input
            .fallback_models
            .iter()
            .flatten()
            .filter(|model| {
                stored.as_ref().is_none_or(|stored| {
                    let held = stored.definition.fallback_models.as_deref();
                    !held.unwrap_or_default().contains(model)
                })
            })
            .cloned()
            .collect();
        if new.is_empty() || store::is_remote(&input.cwd) {
            return Ok(());
        }
        let harnesses: Vec<HarnessId> = new.iter().map(|model| model.harness).collect();
        let catalog = self
            .inner
            .deps
            .sessions
            .catalog(None, Some(&harnesses))
            .await?;
        match targets::unlisted_fallback(&catalog, &new) {
            Some(unlisted) => Err(unlisted),
            None => Ok(()),
        }
    }

    pub async fn dismiss_failure(
        &self,
        params: AutomationsDismissFailureParams,
        app: AppId,
    ) -> Result<Acknowledged, BackendError> {
        let dismissed = write(self.store(), move |tx| {
            targets::dismiss_failure(tx, app, &params.id, &params.run_id)
        })
        .await?;
        if dismissed {
            self.changed();
        }
        Ok(Acknowledged::ok())
    }

    pub async fn mark_issue_seen(
        &self,
        params: AutomationsMarkIssueSeenParams,
        app: AppId,
    ) -> Result<Acknowledged, BackendError> {
        let marked = write(self.store(), move |tx| {
            targets::mark_issue_seen(tx, app, &params.id, params.at)
        })
        .await?;
        if marked {
            self.changed();
        }
        Ok(Acknowledged::ok())
    }

    pub async fn links(
        &self,
        params: AutomationsLinksParams,
        app: AppId,
    ) -> Result<Vec<AutomationLink>, BackendError> {
        let members = self.inner.deps.sessions.subtree(&params.session_id).await?;
        read(self.store(), move |conn| {
            targets::links(conn, app, &members)
        })
        .await
    }

    pub async fn grant(
        &self,
        params: AutomationsGrantParams,
        app: AppId,
    ) -> Result<Acknowledged, BackendError> {
        write(self.store(), move |tx| {
            targets::grant(tx, app, &params.id, &params.session_id)
        })
        .await?;
        Ok(Acknowledged::ok())
    }

    pub async fn granted(&self, session_id: &str) -> Result<Vec<String>, BackendError> {
        let session_id = session_id.to_owned();
        read(self.store(), move |conn| {
            targets::granted(conn, &session_id)
        })
        .await
    }

    pub async fn runs(
        &self,
        params: AutomationIdParams,
        app: AppId,
        device: bool,
        reach: Reach,
    ) -> Result<Vec<AutomationRun>, BackendError> {
        let runs = read(self.store(), move |conn| {
            if store::owned(conn, &params.id, app)?.is_none() {
                return Ok(Vec::new());
            }
            store::require_reach(conn, &params.id, app, &reach)?;
            if device {
                store::refuse_remote(conn, &params.id, app)?;
            }
            let mut runs = store::runs(conn, &params.id, None)?;
            targets::describe_runs(conn, app, &mut runs)?;
            Ok(runs)
        })
        .await?;
        Ok(runs
            .into_iter()
            .map(|run| AutomationRun {
                prompt: None,
                ..run
            })
            .collect())
    }

    pub async fn run_now(
        &self,
        command_id: CommandId,
        mut params: AutomationIdParams,
        app: AppId,
        device: bool,
        reach: Reach,
    ) -> Result<Admitted<AutomationRun>, BackendError> {
        self.require_available()?;
        self.ensure_recovered().await?;
        params.app = Some(app);
        let signature = receipts::signature(AutomationsRunNow::NAME, &params);
        let now = self.now();
        let (run_id, created) = write(self.store(), move |tx| {
            if device {
                store::refuse_remote(tx, &params.id, app)?;
            }
            if let Some(receipt) = receipts::lookup::<RunNowReceipt>(tx, &command_id, &signature)? {
                return Ok((receipt.run_id, false));
            }
            store::require_reach(tx, &params.id, app, &reach)?;
            targets::refuse_lost(tx, app, &params.id)?;
            let run = store::manual(tx, &params.id, app, now, &reach)?;
            let receipt = RunNowReceipt {
                run_id: run.id.clone(),
            };
            receipts::record(tx, &command_id, &signature, &receipt, now)?;
            Ok((run.id, true))
        })
        .await?;
        if created {
            self.changed();
        }
        let launch = self.dispatch(&run_id)?;
        let service = self.clone();
        Ok(Admitted::Effect(
            async move { service.wait(&run_id, launch).await }.boxed(),
        ))
    }

    pub(crate) async fn offer_event(
        &self,
        offered: OfferedEvent,
    ) -> Result<Vec<AutomationRun>, BackendError> {
        if self.closing() {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Automations are stopping.",
            ));
        }
        if !self.inner.recovered.load(Ordering::SeqCst) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Automations haven't recovered this run's state yet.",
            )
            .retryable());
        }
        self.require_available()?;
        let forges = &self.inner.deps.forges;
        events::check(forges, &offered)?;
        let now = self.now();
        let at = offered
            .seen_at
            .unwrap_or_else(|| events::happened_at(&offered.payload, now));
        let claims =
            events::claims_for(forges, read(self.store(), store::list).await?, &offered, at);
        if claims.is_empty() {
            return Ok(Vec::new());
        }
        let claimed = write(self.store(), move |tx| {
            store::claim_offered(tx, &claims, now)
        })
        .await?;
        self.changed();
        for run in &claimed {
            if let Err(error) = self.dispatch(&run.id) {
                tracing::warn!(error_kind = %error.cause(), event = "automations.offer", run = %run.id, "cannot dispatch an automation event run: {error}");
            }
        }
        Ok(claimed)
    }

    async fn trigger_projects(&self) -> Result<Vec<String>, BackendError> {
        let forges = self.inner.deps.forges.clone();
        self.projects_with(move |trigger| {
            forges.iter().any(|forge| {
                let words = forge.descriptor().events;
                words.trigger == trigger.kind && words.opened().any(|word| word == trigger.event)
            })
        })
        .await
    }

    async fn event_projects(&self, event: &str) -> Result<Vec<String>, BackendError> {
        self.projects_with(|trigger| {
            trigger.event == event
                && !matches!(
                    trigger.kind,
                    AutomationTriggerKind::Time | AutomationTriggerKind::Unknown
                )
        })
        .await
    }

    async fn projects_with(
        &self,
        wanted: impl Fn(&AutomationTrigger) -> bool,
    ) -> Result<Vec<String>, BackendError> {
        let automations = read(self.store(), store::list).await?;
        let mut folders: Vec<String> = automations
            .into_iter()
            .filter(|automation| {
                let definition = &automation.definition;
                definition.enabled
                    && !store::is_remote(&definition.cwd)
                    && definition.triggers.iter().any(&wanted)
            })
            .map(|automation| automation.definition.cwd)
            .collect();
        folders.sort();
        folders.dedup();
        Ok(folders)
    }

    pub(super) async fn stored_run(&self, id: &str) -> Result<AutomationRun, BackendError> {
        let id = id.to_owned();
        read(self.store(), move |conn| store::run(conn, &id)).await
    }

    pub(super) async fn write<T, F>(&self, job: F) -> Result<T, BackendError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, BackendError> + Send + 'static,
        T: Send + 'static,
    {
        write(self.store(), job).await
    }
}

impl WorkItemEventSink for AutomationsService {
    fn offer<'a>(&'a self, event: WorkItemEvent) -> BoxFuture<'a, Result<(), BackendError>> {
        async move {
            let payload: InboxItem = serde_json::from_value(event.payload).map_err(|error| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    format!("the stored item doesn't decode: {error}"),
                )
            })?;
            let offered = OfferedEvent {
                source: self.inner.deps.forges.trigger_kind(event.source),
                event: event.event,
                key: event.key,
                payload,
                seen_at: event.seen_at,
            };
            self.offer_event(offered).await.map(drop)
        }
        .boxed()
    }

    fn trigger_projects<'a>(&'a self) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        AutomationsService::trigger_projects(self).boxed()
    }

    fn event_projects<'a>(
        &'a self,
        event: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        AutomationsService::event_projects(self, event).boxed()
    }
}

#[derive(Clone)]
pub struct AutomationOutcomes {
    changes: watch::Sender<u64>,
}

impl Default for AutomationOutcomes {
    fn default() -> AutomationOutcomes {
        AutomationOutcomes::new()
    }
}

impl AutomationOutcomes {
    pub fn new() -> AutomationOutcomes {
        AutomationOutcomes {
            changes: watch::Sender::new(0),
        }
    }

    pub fn targets(&self, clock: Clock) -> AutomationTargets {
        AutomationTargets::new(clock, self.changes.clone())
    }

    fn wake(&self, changed: Vec<String>) -> Option<AfterCommit> {
        if changed.is_empty() {
            return None;
        }
        let changes = self.changes.clone();
        Some(Box::new(move || {
            changes.send_modify(|revision| *revision += 1);
        }))
    }
}

pub(super) fn required(error: BackendError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

impl SettledTurns for AutomationOutcomes {
    fn settled(
        &self,
        tx: &Transaction<'_>,
        turn: &SettledTurn<'_>,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let session = &turn.saved.session.id;
        let mut changed = Vec::new();
        if let Some(info) = &turn.turn {
            changed = match &info.fallback {
                Some(fallback) => store::continue_runs(
                    tx,
                    None,
                    session,
                    &info.anchor,
                    fallback,
                    &fallback_continue_id(session, &info.run_id),
                ),
                None if turn.retiring && info.state == TurnState::Stopped => Ok(Vec::new()),
                None => store::settle_turn(
                    tx,
                    None,
                    session,
                    &info.anchor,
                    store::TurnEnd {
                        state: info.state,
                        error: info.error.as_deref(),
                        stopping: turn.stopping,
                    },
                    now,
                ),
            }
            .map_err(required)?;
        }
        let queued: Vec<&str> = turn
            .saved
            .session
            .queued_messages
            .iter()
            .map(|message| message.id.as_str())
            .collect();
        changed.extend(store::fail_dropped_targets(tx, session, &queued, now).map_err(required)?);
        Ok(self.wake(changed))
    }

    fn requeued(
        &self,
        tx: &Transaction<'_>,
        session_id: &str,
        anchor: &str,
    ) -> Result<(), rusqlite::Error> {
        store::requeued(tx, session_id, anchor).map_err(required)
    }

    fn steer_delivered(
        &self,
        tx: &Transaction<'_>,
        session_id: &str,
        message_id: &str,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let changed = store::steer_delivered(tx, session_id, message_id, now).map_err(required)?;
        Ok(self.wake(changed))
    }

    fn steer_lost(
        &self,
        tx: &Transaction<'_>,
        session_id: &str,
        message_id: &str,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let changed = store::steer_lost(tx, session_id, message_id, now).map_err(required)?;
        Ok(self.wake(changed))
    }

    fn queue_discarded(
        &self,
        tx: &Transaction<'_>,
        session_id: &str,
        queue_id: &str,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let changed = store::queue_discarded(tx, session_id, queue_id, now).map_err(required)?;
        Ok(self.wake(changed))
    }
}

pub(super) use minicode_kernel::lock;
