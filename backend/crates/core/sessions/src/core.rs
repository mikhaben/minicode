pub(crate) mod agents;
mod auto_archive;
#[cfg(test)]
mod catalog_tests;
pub(crate) mod checkpoints;
mod commands;
pub(crate) mod composer;
pub mod configure;
mod decisions;
#[cfg(test)]
pub(crate) mod fixtures;
mod handle;
mod held_banner;
pub(crate) mod idle_compaction;
pub(crate) mod intents;
pub(crate) mod lifecycle;
#[cfg(test)]
#[cfg(target_os = "macos")]
pub(crate) mod memory_audit;
#[cfg(test)]
pub(crate) mod memory_tests;
mod messages;
mod native_calls;
mod pause_tree;
pub(crate) mod preparation;
mod processes;
pub(crate) mod queue;
mod report_batches;
mod report_budget;
mod report_dispatch;
mod report_policy;
mod reports;
pub(crate) mod rotation;
pub(crate) mod safe_input;
pub(crate) mod sending;
mod signals;
pub(crate) mod steer;
pub(crate) mod stop_all;
mod timers;
pub mod usage_resume;
pub(crate) mod visuals;
mod warm_history;
pub(crate) mod worktrees;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use self::agents::AgentsMsg;
use self::auto_archive::AutoArchive;
use self::checkpoints::{Checkpoints, JobOutcome};
use self::configure::{AppliedConfig, needs_reopen, on_process_signal};
use self::held_banner::{BackgroundHold, HeldBanner, HeldFacts, HeldStep};
use self::intents::EditStage;
use self::lifecycle::{Lifecycle, LifecycleMsg, Retiring};
use self::preparation::Preparations;
use self::stop_all::StopHold;
use self::warm_history::WarmHistories;
use self::worktrees::WorktreeMsg;
use super::agents::grants::GrantLedger;
use super::agents::{AgentEndpoint, AgentMode, app_instructions};
use super::api::SessionEvents;
use super::catalog::{
    CatalogInvalidation, CatalogSource, CatalogUpdate, CatalogVersion, Catalogs, Discovered,
};
use super::command::{ParsedCommand, check_registered, owned, parse_command};
use super::decide::{self, CommandContext, CoreState, Decision, FLUSH_MS, Run, SessionState};
use super::effects::{self, AnchoredQuestionAnswer, Effect};
use super::errors::SessionError;
use super::fallback;
use super::media::{self, SessionMedia, UploadPaths};
use super::module::WORK_SESSION;
use super::native;
use super::park::{
    BACKGROUND_BANNER_HOLD, BACKGROUND_PARK_CAP, BACKGROUND_WAKE_GRACE, Foreign, HARNESS_IDLE_PARK,
    Kickoff, Process, ProcessLogin, ProcessState, Runtime, Timer, Unwritten, WAKE_GRACE, after,
};
use super::ports::{
    ActionDetail, ActiveSessionWork, AfterCommit, Agents, AutoArchiveKeep, AutoArchivePolicy,
    CheckpointHooks, LinkedItemCheck, NamingRequest, NamingRequests, NoticeChange, PromptPreparer,
    SessionDeletions, SessionWorktrees, SettledTurns, UsageResets,
};
use super::projects::{self, BranchSwitchGuard, CheckoutHold, Switches};
use super::recovery::{self, Continue, PRUNE_EVERY_MS};
use super::removals;
use super::run::{self, Opening};
use super::store::{SaveEvent, SessionStore};
use super::text_runs::{TextRunPlace, TextRuns};
use minicode_harness::admission::{AccountGatePort, OccupantOwner};
use minicode_harness::api::{
    Admission, Continuity, ControlOutcome, GeneratedMediaSink, Harness, HarnessError, HarnessEvent,
    HarnessSession, HarnessSignal, NativeAction, NativeAdmission, NativeAgentObservation,
    NativeAgentOperation, NativeRefusal, OpenRequest, RestoreState, ResumeRef,
    SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerOutcome, TurnConfig, TurnInput, TurnOutcome,
};
use minicode_harness::shared::objectives;
use minicode_kernel::LogCause;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, CommandId, SessionId, testing};
use minicode_platform::store::Store;
use minicode_protocol::Method;
use minicode_protocol::sessions::SessionsSend;
use minicode_protocol::sessions::{
    AgentModeSetting, AgentModel, Block, CommandReceipt, HostModelCatalog, HostProject,
    LastUserChange, LinkedWorkItem, QueuedMessage, RequestId, Session, SessionSendParams,
    SessionStatus, Wake,
};
use minicode_protocol::settings::{FallbackModel, SettingChange, SettingKey};
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::blobs::{BlobOwner, BlobStore};
use minicode_runtime::fence::assert_not_reserved;
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{ModuleContext, WorkFence, receipts};
use minicode_transcript::apply::{ChangedBlocks, end_open_tools};
use minicode_transcript::continuation::CONTINUE_PROMPT;
use minicode_transcript::models::ModelOverlay;
use minicode_transcript::turns::running_subagents;

const INBOX: usize = SIGNAL_CHANNEL_CAPACITY;

const RETRY_SETTLE: Duration = Duration::from_secs(1);

#[inline(never)]
fn boxed<F: Future>(make: impl FnOnce() -> F) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}

const ADMIT_BEFORE_COMMIT: &str = "sessions.admit.before_commit";

const FLUSH_BETWEEN_EFFECTS: &str = "sessions.flush.between_effects";

const OUTPUT_AFTER_APPLY: &str = "sessions.output.after_apply";

const QUEUE_AFTER_ADMIT: &str = "sessions.queue.after_admit";

const WAKE_HELD: &str = "sessions.wake.held";

const EDIT_BEFORE_REWIND: &str = "sessions.edit.before_rewind";

static FULL_LOADS: AtomicU64 = AtomicU64::new(0);

pub fn full_loads() -> u64 {
    FULL_LOADS.load(Ordering::Relaxed)
}

pub trait SessionLauncher: Send + Sync {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>>;
    fn registered(&self) -> Vec<Arc<dyn Harness>>;
    fn idle_compaction_stamp(&self, _session: &Session) -> Option<String> {
        self.gate().and_then(|gate| gate.maintenance_stamp())
    }
    fn remove_objectives_file(&self, _session_id: &str) -> Result<(), BackendError> {
        Ok(())
    }
    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>>;
    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>>;
    fn catalog(&self) -> Option<&dyn CatalogSource> {
        None
    }
    fn text_run_place(&self, id: HarnessId) -> BoxFuture<'_, Result<TextRunPlace, BackendError>> {
        let refused = BackendError::new(
            ErrorCode::Unsupported,
            format!("{} runs no text here", id.as_str()),
        );
        Box::pin(async move { Err(refused) })
    }
    fn gate(&self) -> Option<&dyn AccountGatePort> {
        None
    }
}

type OpenedProcess = Result<
    (
        Arc<dyn HarnessSession>,
        AppliedConfig,
        Continuity,
        ProcessLogin,
        Option<minicode_harness::api::ResumeAccount>,
    ),
    TurnOutcome,
>;

pub(crate) enum CoreMsg {
    SafeInputPrepared {
        session_id: String,
        id: String,
        prepared: Result<String, BackendError>,
    },
    SafeInputWritten {
        session_id: String,
        id: String,
        outcome: minicode_harness::api::InputWrite,
    },
    Rotation(rotation::RotationMsg),
    Command {
        command: ParsedCommand,
        ctx: Box<CommandContext>,
        reply: oneshot::Sender<Result<CommandReceipt, SessionError>>,
    },
    Signal {
        session_id: String,
        process: u64,
        signal: HarnessSignal,
    },
    Opened {
        session_id: String,
        process: u64,
        opened: OpenedProcess,
    },
    Compacted {
        session_id: String,
        process: u64,
        run_id: String,
        outcome: Result<ControlOutcome, HarnessError>,
    },
    Rewound {
        session_id: String,
        process: u64,
        run_id: String,
        outcome: Result<ControlOutcome, HarnessError>,
        input: TurnInput,
        original: Vec<Arc<Block>>,
    },
    QuestionKept {
        session_id: String,
        run_id: String,
        outcome: Result<ControlOutcome, HarnessError>,
    },
    Responded {
        session_id: String,
        process: u64,
        record: Option<AnchoredQuestionAnswer>,
    },
    Submitted {
        session_id: String,
        process: u64,
        run_id: String,
        admission: Admission,
    },
    Parked {
        session_id: String,
        process: u64,
        resume: Option<ResumeRef>,
    },
    InterruptRefused {
        session_id: String,
        process: u64,
        run_id: Option<String>,
    },
    NativeAdmitted {
        session_id: String,
        operation_id: String,
        admission: NativeAdmission,
        record: Option<native::AdmissionRecord>,
    },
    Gone {
        session_id: String,
        process: u64,
    },
    Flush {
        session_id: String,
    },
    ParkDue {
        session_id: String,
        timer: u64,
    },
    WakeGraceDue {
        session_id: String,
        timer: u64,
    },
    HeldBannerDue {
        session_id: String,
        timer: u64,
    },
    SendingDue {
        session_id: String,
        id: String,
        attempt: u32,
    },
    IdleCompactionSetting,
    IdleCompactionDue {
        session_id: String,
        timer: u64,
    },
    AutoArchiveTick,
    AutoArchiveCandidate {
        policy: AutoArchivePolicy,
        session_id: String,
    },
    UsageResumeDue {
        session_id: String,
        timer: u64,
    },
    UsageResetFound {
        session_id: String,
        run_id: Option<String>,
        resets_at: Option<i64>,
    },
    UsageRecoveryCheck,
    HistoryQuiet,
    HistoryUnwatched,
    HistoryRetry {
        session_id: String,
    },
    RetrySettle {
        session_id: String,
        run_id: String,
        outcome: TurnOutcome,
    },
    Models {
        harness: HarnessId,
        models: Vec<AgentModel>,
    },
    CatalogModels {
        harness: HarnessId,
        models: Vec<AgentModel>,
        version: CatalogVersion,
    },
    ClientDetached {
        client_id: ClientId,
    },
    HoldsLost,
    FenceReleased,
    Steered {
        session_id: String,
        run_id: String,
        outcome: Result<SteerOutcome, HarnessError>,
    },
    Prepared {
        session_id: String,
        run_id: String,
        prepared: Result<String, BackendError>,
    },
    SteerPrepared {
        session_id: String,
        steer_id: String,
        prepared: Result<String, BackendError>,
    },
    Titled {
        session_id: String,
        expected: String,
        title: Option<String>,
        linked: Option<LinkedWorkItem>,
    },
    CheckpointEnsured {
        session_id: String,
        run_id: String,
        notice: Option<String>,
    },
    CheckpointDone {
        session_id: String,
        run_id: Option<String>,
        cwd: String,
        outcome: JobOutcome,
    },
    CheckpointChanged {
        session_id: String,
        cwd: Option<PathBuf>,
    },
    Lifecycle(LifecycleMsg),
    Worktrees(WorktreeMsg),
    Agents(AgentsMsg),
    Visuals(visuals::VisualsMsg),
    #[cfg(test)]
    Inspect(memory_tests::Inspection),
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

#[derive(Clone)]
pub struct SessionCoreHandle {
    inbox: mpsc::Sender<CoreMsg>,
    launcher: Arc<dyn SessionLauncher>,
    store: Store,
    events: SessionEvents,
    rotation_changes: watch::Sender<()>,
    switches: Arc<Switches>,
    retiring: Retiring,
    text_runs: TextRuns,
    catalogs: Arc<Catalogs>,
    linked: Arc<dyn LinkedItemCheck>,
    deps: CoreDeps,
    grants: Arc<GrantLedger>,
}

#[derive(Clone, Default)]
pub struct CoreDeps {
    pub catalog_invalidation: CatalogInvalidation,
    pub worktrees: Option<Arc<dyn SessionWorktrees>>,
    pub paths: Option<Arc<PathLifecycle>>,
    pub checkpoints: Option<Arc<dyn CheckpointHooks>>,
    pub preparer: Option<Arc<dyn PromptPreparer>>,
    pub settled: Arc<[Arc<dyn SettledTurns>]>,
    pub naming: Option<Arc<dyn NamingRequests>>,
    pub usage: Option<Arc<dyn UsageResets>>,
    pub agents: Agents,
    pub deletions: Option<Arc<dyn SessionDeletions>>,
    pub agent_endpoint: Option<AgentEndpoint>,
    pub auto_archive: Vec<AutoArchivePolicy>,
    pub auto_archive_keep: Option<Arc<dyn AutoArchiveKeep>>,
    pub deliveries: Option<Arc<dyn super::ports::AutomationDeliveries>>,
    pub active_jobs: Option<Arc<dyn ActiveSessionWork>>,
}

pub(crate) struct CoreInbox(mpsc::Receiver<CoreMsg>);

pub(crate) async fn start(
    handle: &SessionCoreHandle,
    inbox: CoreInbox,
    ctx: &ModuleContext,
    settings: SettingsService,
) -> Result<(), BackendError> {
    let agents = &handle.deps.agents;
    removals::reconcile(&ctx.store, &handle.events, agents).await?;
    let mut continues = recovery::recover(
        &ctx.store,
        &handle.events,
        &ctx.fence,
        &ctx.clock,
        agents,
        &handle.deps.settled,
    )
    .await?;
    queue::end_saved_holds(&ctx.store, &handle.events, &ctx.clock, agents).await?;
    let drains = queue::drainable(&ctx.store).await?;
    let (resumes, recoverable) = usage_resume::limits_at_boot(&ctx.store).await?;
    let sendings = sending::armed_at_boot(&ctx.store).await?;
    let held_reports = stop_all::held_at_boot(&ctx.store).await?;
    continues.retain(|entry| {
        held_reports
            .get(&entry.session_id)
            .is_none_or(|hold| hold.pauses.is_empty())
    });
    if let Some(hooks) = &handle.deps.checkpoints {
        checkpoints::sweep_orphans(&**hooks, &ctx.store).await;
        let (hooks, store) = (Arc::clone(hooks), ctx.store.clone());
        checkpoints::forward_changes(hooks, store, handle.inbox.clone());
    }
    let registered = handle.launcher.registered();
    let models = ModelOverlay::new(
        registered
            .iter()
            .map(|harness| (harness.descriptor().id, harness.descriptor().models))
            .collect(),
    );
    let harnesses = registered
        .iter()
        .map(|harness| (harness.descriptor().id, harness.descriptor().clone()))
        .collect();
    let media: Arc<dyn GeneratedMediaSink> =
        Arc::new(SessionMedia::new(handle.clone(), Arc::clone(&ctx.blobs)));
    tokio::spawn(idle_compaction::forward_setting(
        settings.changes(),
        handle.inbox.clone(),
    ));
    if let Some(changes) = handle
        .deps
        .usage
        .as_ref()
        .and_then(|usage| usage.recovery_changes())
    {
        tokio::spawn(usage_resume::forward_recovery(
            changes,
            handle.inbox.clone(),
        ));
    }
    tokio::spawn(warm_history::forward_unwatched(
        handle.events.recent.clone(),
        handle.inbox.clone(),
    ));
    let core = SessionCore {
        store: ctx.store.clone(),
        events: handle.events.clone(),
        rotation_changes: handle.rotation_changes.clone(),
        fence: ctx.fence.clone(),
        clock: ctx.clock.clone(),
        blobs: Arc::clone(&ctx.blobs),
        media,
        launcher: Arc::clone(&handle.launcher),
        catalogs: Arc::clone(&handle.catalogs),
        switches: Arc::clone(&handle.switches),
        settings,
        naming: handle.deps.naming.clone(),
        usage_resets: handle.deps.usage.clone(),
        usage: usage_resume::UsageResumes::default(),
        rotations: rotation::Rotations::default(),
        idle: idle_compaction::IdleCompactions::default(),
        paths: handle.deps.paths.clone(),
        hooks: handle.deps.checkpoints.clone(),
        checkpoints: Checkpoints::default(),
        preparer: handle.deps.preparer.clone(),
        settled: Arc::clone(&handle.deps.settled),
        preparations: Preparations::default(),
        agents: handle.deps.agents.clone(),
        deletions: handle.deps.deletions.clone(),
        auto_archive: AutoArchive::new(
            handle.deps.auto_archive.clone(),
            handle.deps.auto_archive_keep.clone(),
        ),
        agent_endpoint: handle.deps.agent_endpoint.clone(),
        active_jobs: handle.deps.active_jobs.clone(),
        grants: Arc::clone(&handle.grants),
        reports_dirty: true,
        pending_recipients: SessionStore::read(&ctx.store, |conn| {
            Ok(conn.prepare_cached("SELECT id FROM sessions WHERE json_valid(body) AND json_type(body,'$.session.pendingAgentMessages')='array'")?
                .query_map([], |row| row.get::<_,String>(0))?.collect::<rusqlite::Result<_>>()?)
        }).await?,
        wake_ends: HashSet::new(),
        background_news: HashMap::new(),
        held_reports,
        released_stops: Vec::new(),
        stopping_all: false,
        held_banners: HashMap::new(),
        attention: HashSet::new(),
        inbox: inbox.0,
        outbox: handle.inbox.clone(),
        state: CoreState {
            harnesses,
            safe_inputs: registered
                .iter()
                .filter(|harness| harness.safe_input())
                .map(|harness| harness.descriptor().id)
                .collect(),
            receipt_required: registered
                .iter()
                .filter(|harness| harness.steer_requires_receipt())
                .map(|harness| harness.descriptor().id)
                .collect(),
            retained_steers: registered
                .iter()
                .filter(|harness| harness.retain_steer())
                .map(|harness| harness.descriptor().id)
                .collect(),
            models,
            uploads: UploadPaths::new(Arc::clone(&ctx.blobs)),
            ..CoreState::default()
        },
        runtime: HashMap::new(),
        uncertain_pause: HashMap::new(),
        report_writes: HashMap::new(),
        next_id: 0,
        next_prune: ctx.clock.now_ms() + PRUNE_EVERY_MS,
        stopped: Vec::new(),
        answers_due: 0,
        lifecycle: Lifecycle::new(handle.retiring.clone(), handle.deps.deliveries.clone()),
        unwritten: Unwritten::default(),
        awaiting_release: false,
        histories: WarmHistories::default(),
    };
    tokio::spawn(core.run(continues, drains, resumes, recoverable, sendings));
    Ok(())
}

struct Rewind {
    process: u64,
    run_id: String,
    input: TurnInput,
    original: Vec<Arc<Block>>,
}

enum Committed {
    Admitted(Vec<NoticeChange>, Vec<AfterCommit>),
    Replayed(CommandReceipt),
}

struct SessionCore {
    catalogs: Arc<Catalogs>,
    store: Store,
    events: SessionEvents,
    rotation_changes: watch::Sender<()>,
    fence: WorkFence,
    clock: Clock,
    blobs: Arc<dyn BlobStore>,
    media: Arc<dyn GeneratedMediaSink>,
    launcher: Arc<dyn SessionLauncher>,
    switches: Arc<Switches>,
    settings: SettingsService,
    naming: Option<Arc<dyn NamingRequests>>,
    usage_resets: Option<Arc<dyn UsageResets>>,
    usage: usage_resume::UsageResumes,
    rotations: rotation::Rotations,
    idle: idle_compaction::IdleCompactions,
    paths: Option<Arc<PathLifecycle>>,
    hooks: Option<Arc<dyn CheckpointHooks>>,
    checkpoints: Checkpoints,
    preparer: Option<Arc<dyn PromptPreparer>>,
    settled: Arc<[Arc<dyn SettledTurns>]>,
    preparations: Preparations,
    agents: Agents,
    deletions: Option<Arc<dyn SessionDeletions>>,
    auto_archive: AutoArchive,
    agent_endpoint: Option<AgentEndpoint>,
    active_jobs: Option<Arc<dyn ActiveSessionWork>>,
    grants: Arc<GrantLedger>,
    reports_dirty: bool,
    pending_recipients: HashSet<String>,
    wake_ends: HashSet<String>,
    background_news: HashMap<String, Vec<String>>,
    held_reports: HashMap<String, StopHold>,
    released_stops: Vec<String>,
    stopping_all: bool,
    held_banners: HashMap<String, HeldBanner>,
    attention: HashSet<String>,
    inbox: mpsc::Receiver<CoreMsg>,
    outbox: mpsc::Sender<CoreMsg>,
    state: CoreState,
    runtime: HashMap<String, Runtime>,
    uncertain_pause: HashMap<String, safe_input::UncertainPause>,
    report_writes: HashMap<String, (String, u64)>,
    next_id: u64,
    next_prune: i64,
    stopped: Vec<oneshot::Sender<()>>,
    answers_due: usize,
    lifecycle: Lifecycle,
    unwritten: Unwritten,
    awaiting_release: bool,
    histories: WarmHistories,
}

impl SessionCore {
    async fn check_owner(&self, id: &str, owner: AppId) -> Result<(), SessionError> {
        match self.stored_app(id).await? {
            Some(app) if app != owner => Err(SessionError::SessionNotFound(id.to_owned())),
            _ => Ok(()),
        }
    }

    async fn check_agent_target(&self, id: &str, owner: AppId) -> Result<(), SessionError> {
        match self.stored_app(id).await? {
            Some(app) if app == owner => Ok(()),
            _ => Err(SessionError::SessionNotFound(id.to_owned())),
        }
    }

    async fn stored_app(&self, id: &str) -> Result<Option<AppId>, SessionError> {
        if let Some(state) = self.state.sessions.get(id) {
            return Ok(Some(state.value.app));
        }
        let key = id.to_owned();
        SessionStore::read(&self.store, move |conn| SessionStore::app(conn, &key)).await
    }

    async fn app_of(&self, id: &str) -> Result<AppId, SessionError> {
        self.stored_app(id)
            .await?
            .ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))
    }

    async fn run(
        mut self,
        continues: Vec<Continue>,
        drains: Vec<String>,
        resumes: Vec<String>,
        recoverable: Vec<String>,
        sendings: Vec<(String, String, i64)>,
    ) {
        for Continue {
            session_id,
            command_id,
        } in continues
        {
            let _ = self
                .run_effect(&session_id, Effect::AutoContinue { command_id }, false)
                .await;
            self.release_if_idle(&session_id);
        }
        let _ = self.pending_rotations().await;
        self.seed_recoverable_limits(recoverable);
        self.reconcile_usage_limits().await;
        for session_id in drains {
            self.drain(&session_id).await;
            self.release_if_idle(&session_id);
        }
        self.arm_usage_resumes(resumes).await;
        let now = self.clock.now_ms();
        for (session_id, id, until) in sendings {
            let delay = u64::try_from(until.saturating_sub(now)).unwrap_or(0);
            after(
                Duration::from_millis(delay),
                self.outbox.clone(),
                CoreMsg::SendingDue {
                    session_id,
                    id,
                    attempt: 0,
                },
            );
        }
        if let Err(error) = self.arm_idle_compactions().await {
            tracing::debug!(
                event = "sessions.idle_compaction",
                subsystem = "sessions",
                outcome = "skipped",
                "{error}"
            );
        }
        self.start_auto_archive().await;
        self.deliver_reports().await;
        self.release_idle_sessions();
        self.release_claims();
        while let Some(message) = self.inbox.recv().await {
            self.prune_daily().await;
            self.handle(message).await;
            self.release_claims();
            if self.stop_if_done() {
                return;
            }
        }
    }

    async fn prune_daily(&mut self) {
        let now = self.clock.now_ms();
        if now < self.next_prune {
            return;
        }
        self.next_prune = now + PRUNE_EVERY_MS;
        if let Err(error) = recovery::prune(&self.store, &self.clock).await {
            tracing::warn!(
                event = "sessions.prune",
                subsystem = "sessions",
                outcome = "error",
                "cannot prune old command receipts: {error}"
            );
        }
    }

    async fn load_project(&mut self, id: &str) -> Result<(), SessionError> {
        let key = id.to_owned();
        let project =
            SessionStore::read(&self.store, move |conn| SessionStore::project(conn, &key)).await?;
        self.state.projects.insert(id.to_owned(), project);
        Ok(())
    }

    async fn load(&mut self, id: &str) -> Result<(), SessionError> {
        if self.history_shed(id) {
            return boxed(|| self.restore_history(id)).await;
        }
        if self.state.sessions.contains_key(id) {
            return Ok(());
        }
        let key = id.to_owned();
        let (
            value,
            objectives_delivered,
            rotation,
            resume_account,
            fork_source,
            unknown_reset_auto_guard,
        ) = SessionStore::read(&self.store, move |conn| {
            let value = SessionStore::find(conn, &key)?;
            let unknown_reset_auto_guard = value
                .as_ref()
                .filter(|value| crate::store::keeps_unknown_reset_auto_guard(value))
                .map(|_| SessionStore::unknown_reset_auto_guard(conn, &key))
                .transpose()?
                .unwrap_or(false);
            Ok((
                value,
                SessionStore::objectives_delivered(conn, &key)?,
                rotation::read_continuation(conn, &key)?,
                SessionStore::resume_account(conn, &key)?,
                SessionStore::fork_source(conn, &key)?,
                unknown_reset_auto_guard,
            ))
        })
        .await?;
        let value = value.ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))?;
        if testing::test_mode() {
            FULL_LOADS.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(rotation) = rotation {
            self.rotations.saved.insert(id.to_owned(), rotation);
        }
        let mut loaded = SessionState::saved(value);
        loaded.objectives_delivered = objectives_delivered;
        loaded.resume_account = resume_account;
        loaded.fork_source = fork_source;
        loaded.unknown_reset_auto_guard = unknown_reset_auto_guard;
        self.state.sessions.insert(id.to_owned(), loaded);
        Ok(())
    }

    async fn flush(&mut self, session_id: &str) -> Result<(), SessionError> {
        let Some(state) = self.state.sessions.get(session_id) else {
            return Ok(());
        };
        if state.pending.is_empty() {
            return Ok(());
        }
        self.apply(session_id, decide::saves_now()).await
    }

    fn open_process(&self, session_id: &str) -> Option<(u64, Arc<dyn HarnessSession>)> {
        self.runtime.get(session_id)?.open()
    }

    fn running(&self, session_id: &str) -> Option<&Run> {
        self.state.sessions.get(session_id)?.run.as_ref()
    }

    async fn fallbacks_for(
        &mut self,
        session_id: &str,
        outcome: &TurnOutcome,
    ) -> Vec<FallbackModel> {
        let unavailable = self
            .running(session_id)
            .and_then(|run| run.unavailable)
            .or_else(|| outcome.unavailable());
        if unavailable.is_none() || self.rotation_holds(session_id) {
            return Vec::new();
        }
        if matches!(
            unavailable,
            Some(
                minicode_protocol::sessions::FallbackReason::UsageLimit
                    | minicode_protocol::sessions::FallbackReason::Billing
            )
        ) && self.rotation_takes_refusal(session_id).await
        {
            return Vec::new();
        }
        self.session_fallbacks(session_id).await
    }

    async fn machine_fallbacks(&self, session_id: &str) -> Vec<FallbackModel> {
        match self
            .settings
            .values(vec![SettingKey::ModelsFallbacks])
            .await
        {
            Ok(values) => values
                .into_iter()
                .find_map(|change| match change {
                    SettingChange::ModelsFallbacks(list) => Some(list),
                    _ => None,
                })
                .unwrap_or_default(),
            Err(error) => {
                tracing::warn!(
                    event = "sessions.fallback_settings",
                    error_kind = %error.cause(),
                    session_id,
                    "cannot read models.fallbacks, so the turn ends without a fallback: {error}"
                );
                Vec::new()
            }
        }
    }

    fn harness_of(&self, session_id: &str) -> Option<&str> {
        Some(
            self.state
                .sessions
                .get(session_id)?
                .value
                .session
                .harness
                .as_str(),
        )
    }

    fn running_mut(&mut self, session_id: &str) -> Option<&mut Run> {
        self.state.sessions.get_mut(session_id)?.run.as_mut()
    }

    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn release_claims(&self) {
        self.switches.retain(|session_id| {
            self.running(session_id)?;
            let session = &self.state.sessions.get(session_id)?.value.session;
            Some(self.claim_of(session).1)
        });
    }

    fn session_idle(&self, session_id: &str) -> bool {
        let runtime_idle = self.runtime.get(session_id).is_none_or(Runtime::idle);
        let state_idle = self
            .state
            .sessions
            .get(session_id)
            .is_none_or(|state| state.run.is_none() && state.pending.is_empty());
        runtime_idle && state_idle && !self.held_banners.contains_key(session_id)
    }

    fn release_if_idle(&mut self, session_id: &str) {
        if self.session_idle(session_id) {
            self.runtime.remove(session_id);
            self.state.sessions.remove(session_id);
            self.checkpoints.release(session_id);
            self.preparations.release(session_id);
            self.release_idle_compaction(session_id);
        }
    }

    fn release_idle_sessions(&mut self) {
        let mut idle: Vec<String> = self
            .state
            .sessions
            .keys()
            .filter(|id| self.session_idle(id))
            .cloned()
            .collect();
        for id in self.runtime.keys() {
            if !self.state.sessions.contains_key(id) && self.session_idle(id) {
                idle.push(id.clone());
            }
        }
        for session_id in idle {
            self.release_if_idle(&session_id);
        }
    }

    fn begin_shutdown(&mut self, done: oneshot::Sender<()>) {
        self.state.closing = true;
        self.grants.clear();
        self.stopped.push(done);
        let ids: Vec<String> = self.runtime.keys().cloned().collect();
        for session_id in ids {
            self.park(&session_id);
        }
    }

    fn stop_if_done(&mut self) -> bool {
        let done = self.state.closing
            && self.answers_due == 0
            && self
                .runtime
                .values()
                .all(|runtime| runtime.process.is_none())
            && self
                .state
                .sessions
                .values()
                .all(|state| state.run.is_none());
        if done {
            for caller in self.stopped.drain(..) {
                let _ = caller.send(());
            }
        }
        done
    }
}
