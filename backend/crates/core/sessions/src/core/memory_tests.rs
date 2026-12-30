use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use minicode_harness::admission::RotationRequest;
use minicode_harness::api::{
    AccountBinding, Admission, Harness, HarnessEvent, HarnessSignal, OpenRequest, ResumeRef,
    TurnConfig, TurnOutcome,
};
use minicode_kernel::{Clock, CommandId, EnvMap, GuardConfig, ManualClock, SessionId};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{
    AssistantBlock, Block, HostSession, RuntimeMode, Session, SessionCancelParams,
    SessionSendParams, SessionStatus, SessionsCancel, SessionsSend, UsageLimit,
};
use minicode_protocol::settings::SettingChange;
use minicode_protocol::{AppId, HarnessId, Method, Namespace};
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::{ClientRequests, Clients, DesktopPresence, ModuleContext, WorkFence};
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::store::{SaveEvent, SessionStore};
use minicode_transcript::apply::ChangedBlocks;

#[cfg(target_os = "macos")]
pub(crate) use super::memory_audit::OpeningBlocks;
#[cfg(target_os = "macos")]
#[path = "memory_audit/fixture.rs"]
mod audit_fixture;
#[cfg(target_os = "macos")]
#[path = "memory_audit/write_fixture.rs"]
mod write_fixture;

#[path = "warm_history/tests.rs"]
mod warm_history_tests;

#[cfg(not(target_os = "macos"))]
pub(crate) struct OpeningBlocks;

#[cfg(not(target_os = "macos"))]
impl OpeningBlocks {
    pub(crate) fn record(_: &Session) -> Self {
        Self
    }
}

pub(crate) struct Inspection(Box<dyn FnOnce(&mut SessionCore) + Send + Sync>);

impl Inspection {
    pub(super) fn run(self, core: &mut SessionCore) {
        (self.0)(core);
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct RetentionSnapshot {
    pub sessions: usize,
    pub session_block_bytes: usize,
    pub runtime: usize,
    pub runtime_processes: usize,
    pub park_timers: usize,
    pub wake_timers: usize,
    pub unread_messages: usize,
    pub runtime_prepared: usize,
    pub runtime_prepared_bytes: usize,
    pub idle_episodes: usize,
    pub idle_timers: usize,
    pub idle_activity: usize,
    pub idle_native_inputs: usize,
    pub usage_waits: usize,
    pub usage_looked_up: usize,
    pub usage_recoverable: usize,
    pub rotation_saved: usize,
    pub rotation_refused: usize,
    pub rotation_explained: usize,
    pub held_reports: usize,
    pub held_banners: usize,
    pub pending_recipients: usize,
    pub attention: usize,
    pub awaiting_wake: usize,
}

impl SessionCore {
    pub(super) fn retention_snapshot(&self) -> RetentionSnapshot {
        let session_block_bytes = self
            .state
            .sessions
            .values()
            .map(|state| {
                state
                    .value
                    .session
                    .blocks
                    .iter()
                    .map(|block| serde_json::to_string(&**block).map_or(0, |text| text.len()))
                    .sum::<usize>()
            })
            .sum();
        let runtime_processes = self
            .runtime
            .values()
            .filter(|runtime| runtime.process.is_some())
            .count();
        let runtime_prepared = self
            .runtime
            .values()
            .filter(|runtime| runtime.prepared.is_some())
            .count();
        let runtime_prepared_bytes = self
            .runtime
            .values()
            .filter_map(|runtime| runtime.prepared.as_ref())
            .map(|input| input.text.len())
            .sum();
        let (idle_episodes, idle_timers, idle_activity, idle_native_inputs) =
            self.idle.retention_counts();
        let (usage_waits, usage_looked_up, usage_recoverable) = self.usage.retention_counts();
        let (rotation_saved, rotation_refused, rotation_explained) =
            self.rotations.retention_counts();
        RetentionSnapshot {
            sessions: self.state.sessions.len(),
            session_block_bytes,
            runtime: self.runtime.len(),
            runtime_processes,
            park_timers: self
                .runtime
                .values()
                .filter(|runtime| runtime.park_timer.is_some())
                .count(),
            wake_timers: self
                .runtime
                .values()
                .filter(|runtime| runtime.wake_timer.is_some())
                .count(),
            unread_messages: self.histories.unread_messages(),
            runtime_prepared,
            runtime_prepared_bytes,
            idle_episodes,
            idle_timers,
            idle_activity,
            idle_native_inputs,
            usage_waits,
            usage_looked_up,
            usage_recoverable,
            rotation_saved,
            rotation_refused,
            rotation_explained,
            held_reports: self.held_reports.len(),
            held_banners: self.held_banners.len(),
            pending_recipients: self.pending_recipients.len(),
            attention: self.attention.len(),
            awaiting_wake: self.state.awaiting_wake.len(),
        }
    }
}

const ACCOUNT: &str = "account-1";

struct TestLauncher {
    harness: Arc<dyn Harness>,
    stamp: Option<String>,
    state_dir: PathBuf,
}

impl TestLauncher {
    fn open_for(&self, session: &Session, resume: Option<ResumeRef>) -> OpenRequest {
        OpenRequest {
            cwd: PathBuf::from(&session.cwd),
            binary: PathBuf::from("fake-harness"),
            env: EnvMap::default(),
            config: TurnConfig {
                model: Some(session.model.clone()),
                model_settings: session.model_settings.clone(),
                runtime_mode: session.runtime_mode,
            },
            instructions: None,
            objectives_delivered: None,
            account: Some(AccountBinding {
                usage: None,
                account_id: Some(ACCOUNT.to_owned()),
                place_id: "native".to_owned(),
                folder: None,
                oauth_token: None,
                resume: None,
            }),
            grant: None,
            resume,
            fork_from: None,
            resume_empty: false,
            new_session_id: None,
            resume_required: false,
            restore: None,
            media: None,
            edits: None,
            user_hooks: false,
            disable_builtin_subagents: false,
            session_id: SessionId(session.id.clone()),
            terminate: CancellationToken::new(),
            guard: GuardConfig {
                guard_exe: self.state_dir.join("guard"),
                admission: None,
            },
            state_dir: self.state_dir.clone(),
            reconnect_delay: None,
        }
    }
}

impl SessionLauncher for TestLauncher {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        (id == self.harness.descriptor().id).then(|| Arc::clone(&self.harness))
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        vec![Arc::clone(&self.harness)]
    }

    fn idle_compaction_stamp(&self, _: &Session) -> Option<String> {
        self.stamp.clone()
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        _: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let request = self.open_for(session, resume);
        futures::future::ready(Ok(request)).boxed()
    }

    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        let applied = AppliedConfig::of(&self.open_for(session, None));
        futures::future::ready(Ok(applied)).boxed()
    }
}

struct Links;

impl LinkedItemCheck for Links {
    fn parse(&self, _: &str) -> Option<LinkedWorkItem> {
        None
    }
}

struct HarnessRig {
    _root: tempfile::TempDir,
    cwd: PathBuf,
    store: Store,
    core: SessionCoreHandle,
    settings: SettingsService,
}

impl HarnessRig {
    async fn start(harness: Arc<dyn Harness>, clock: Clock) -> HarnessRig {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let store = Store::open(
            &root.path().join("host.db"),
            &[
                ModuleSchema {
                    id: "backend",
                    schema: minicode_runtime::backend::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "settings",
                    schema: minicode_runtime::settings::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "sessions",
                    schema: crate::SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        let fence = WorkFence::open(store.clone()).await.unwrap();
        let harnesses: BTreeSet<HarnessId> = [harness.descriptor().id].into_iter().collect();
        let settings = SettingsService::new(store.clone(), clock.clone(), KnownIds { harnesses });
        let events = SessionEvents::new();
        let launcher = Arc::new(TestLauncher {
            harness,
            stamp: Some("stamp-1".to_owned()),
            state_dir: root.path().to_owned(),
        });
        let (core, inbox) = SessionCoreHandle::new(
            store.clone(),
            launcher,
            events,
            fence.clone(),
            Arc::new(Links),
            CoreDeps::default(),
        );
        let clients = Clients::new();
        let ctx = ModuleContext {
            store: store.clone(),
            fence,
            clock: clock.clone(),
            data_dir: root.path().to_owned(),
            namespace: Namespace::Dev,
            desktops: DesktopPresence::watch(&clients),
            requests: ClientRequests::new(clients, clock.clone()),
            blobs: Blobs::new(store.clone(), root.path(), clock),
        };
        let cwd_text = cwd.to_string_lossy().into_owned();
        SessionStore::write(&store, move |tx| {
            tx.execute(
                "INSERT INTO projects (id, cwd, name) VALUES ('p1', ?1, 'repo')",
                [cwd_text],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        super::start(&core, inbox, &ctx, settings.clone())
            .await
            .unwrap();
        HarnessRig {
            _root: root,
            cwd,
            store,
            core,
            settings,
        }
    }

    async fn retention(&self) -> RetentionSnapshot {
        self.inspect(|core| core.retention_snapshot()).await
    }

    async fn inspect<T: Send + 'static>(
        &self,
        look: impl FnOnce(&mut SessionCore) -> T + Send + Sync + 'static,
    ) -> T {
        let (reply, answer) = oneshot::channel();
        let inspection = Inspection(Box::new(move |core| {
            let _ = reply.send(look(core));
        }));
        self.core
            .inbox
            .send(CoreMsg::Inspect(inspection))
            .await
            .unwrap();
        answer.await.unwrap()
    }

    async fn seed_session(&self, value: HostSession) {
        SessionStore::write(&self.store, move |tx| {
            SessionStore::save(
                tx,
                &value,
                None,
                &ChangedBlocks::default(),
                &SaveEvent::Changed,
                None,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn retry_seen(&self) {
        while self.retention().await.unread_messages == 0 {
            tokio::task::yield_now().await;
        }
    }

    async fn send(&self, id: &str, command: &str) {
        self.core
            .command(
                SessionsSend::NAME,
                serde_json::to_value(SessionSendParams {
                    session_id: id.to_owned(),
                    text: "hello".to_owned(),
                    ..SessionSendParams::default()
                })
                .unwrap(),
                CommandContext::system(CommandId(format!("{command}-{id}")), AppId::MINICODE),
            )
            .await
            .unwrap();
    }

    async fn wait_background(&self, id: &str, task: &str) {
        self.wait_saved(id, |value| value.session.background_tasks == [task])
            .await;
    }

    async fn wait_idle(&self, id: &str) {
        self.wait_saved(id, |value| value.status == SessionStatus::Idle)
            .await;
    }

    async fn wait_saved(&self, id: &str, ready: impl Fn(&HostSession) -> bool) {
        let mut events = self.core.events.subscribe();
        loop {
            let key = id.to_owned();
            let current =
                SessionStore::read(&self.store, move |conn| SessionStore::find(conn, &key))
                    .await
                    .unwrap()
                    .unwrap();
            if ready(&current) {
                return;
            }
            let _ = events.recv().await;
        }
    }
}

async fn quiet(rig: &HarnessRig) -> RetentionSnapshot {
    rig.retention().await;
    tokio::time::pause();
    tokio::time::advance(super::warm_history::HISTORY_QUIET).await;
    tokio::time::resume();
    rig.core.inbox.send(CoreMsg::HistoryQuiet).await.unwrap();
    rig.retention().await
}

async fn until_histories_dropped(rig: &HarnessRig) -> RetentionSnapshot {
    let quiet_periods_before_park =
        HARNESS_IDLE_PARK.as_secs() / super::warm_history::HISTORY_QUIET.as_secs();
    let mut snapshot = quiet(rig).await;
    for _ in 2..quiet_periods_before_park {
        if snapshot.session_block_bytes == 0 {
            break;
        }
        snapshot = quiet(rig).await;
    }
    snapshot
}

fn heavy_session(
    id: &str,
    cwd: &str,
    harness: HarnessId,
    model: &str,
    payload_bytes: usize,
) -> HostSession {
    let payload = "x".repeat(payload_bytes);
    HostSession {
        app: AppId::MINICODE,
        attributes: Default::default(),
        project_id: "p1".to_owned(),
        revision: 1,
        run_id: Some(format!("run-{id}")),
        status: SessionStatus::Idle,
        objectives: Vec::new(),
        created_at: 1_000,
        updated_at: 2_000,
        archived: false,
        archived_at: None,
        archived_by: None,
        seen_at: None,
        checkpoint: None,
        auto_worktree_branch: None,
        session: Session {
            id: id.to_owned(),
            harness,
            model: model.to_owned(),
            model_settings: BTreeMap::new(),
            runtime_mode: RuntimeMode::Supervised,
            title: id.to_owned(),
            cwd: cwd.to_owned(),
            busy: false,
            background_tasks: Vec::new(),
            background_agents: 0,
            native_agents: Vec::new(),
            provider_retry: None,
            pending_agent_messages: Vec::new(),
            queued_messages: Vec::new(),
            sending: Vec::new(),
            queue_status: None,
            queue_pause: None,
            uncertain_queue_ids: Vec::new(),
            editing_queued_message_id: None,
            usage_limit: None,
            provider_session_id: Some(format!("native-{id}")),
            provider_transcript: None,
            handoff: None,
            context: None,
            linked_work_item: None,
            pending_question: None,
            branch: None,
            worktree_cwd: None,
            workspace_mode: None,
            worktree_base: None,
            worktree_removed: false,
            automation_id: None,
            inbox_ask: None,
            blocks: vec![Arc::new(Block::Assistant(AssistantBlock {
                id: format!("b-{id}"),
                text: payload,
                streaming: false,
            }))],
            parent_session_id: None,
            fallback_disabled: false,
            fallback_models: Vec::new(),
        },
        agent_mode: None,
    }
}

fn completed_turn(reply: &str) -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Bound {
            resume: ResumeRef("native-1".to_owned()),
            model: None,
            transcript: None,
        }),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
            text: reply.to_owned(),
        })),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        }),
    ]
}

#[tokio::test]
async fn rotation_queries_and_stop_all_release_idle_sessions() {
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(Vec::new()).with_account_provider("claude"));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let root = heavy_session("root", &cwd, harness_id, &model, 16 * 1024);
    rig.seed_session(root).await;
    for index in 0..12 {
        let mut child = heavy_session(
            &format!("child-{index}"),
            &cwd,
            harness_id,
            &model,
            16 * 1024,
        );
        child.session.parent_session_id = Some("root".to_owned());
        child.archived = index % 2 == 0;
        rig.seed_session(child).await;
    }
    for index in 0..8 {
        let mut limited = heavy_session(
            &format!("limited-{index}"),
            &cwd,
            harness_id,
            &model,
            16 * 1024,
        );
        limited.session.usage_limit = Some(UsageLimit {
            resets_at: Some(90_000),
            resume_at_reset: false,
            account_block: None,
            rotation_error: Some("no spare account".to_owned()),
        });
        rig.seed_session(limited).await;
    }

    rig.core
        .rotation_off(AccountProvider::Claude)
        .await
        .unwrap();
    let _ = rig
        .core
        .prepare_rotation(RotationRequest {
            operation_id: "op-1".to_owned(),
            provider: AccountProvider::Claude,
            place_id: "native".to_owned(),
            from_account_id: "a1".to_owned(),
            to_account_id: "a2".to_owned(),
            session_ids: vec!["root".to_owned()],
        })
        .await;
    let _ = rig
        .core
        .command(
            SessionsCancel::NAME,
            serde_json::to_value(SessionCancelParams {
                app: None,
                session_id: "root".to_owned(),
                run_id: None,
                agents: Some(true),
            })
            .unwrap(),
            CommandContext::system(CommandId("stop-all-1".into()), AppId::MINICODE),
        )
        .await;

    let snapshot = rig.retention().await;
    assert_eq!(
        snapshot.sessions, 0,
        "idle sessions remained loaded after rotation/stop_all: {snapshot:?}"
    );
    assert_eq!(
        snapshot.runtime, 0,
        "idle runtimes remained loaded after rotation/stop_all: {snapshot:?}"
    );
    rig.core.shutdown().await;
}

#[tokio::test]
async fn delete_and_unscheduled_idle_compaction_release_side_maps() {
    let clock = ManualClock::new(10_000);
    let mut script = Vec::new();
    for _ in 0..8 {
        script.extend(completed_turn("ok"));
    }
    let harness = Arc::new(ScriptedHarness::new(script).with_account_provider("claude"));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    rig.settings
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let mut ids = Vec::new();
    for index in 0..8 {
        let id = format!("sess-{index}");
        let mut session = heavy_session(&id, &cwd, harness_id, &model, 8 * 1024);
        session.session.usage_limit = Some(UsageLimit {
            resets_at: Some(90_000),
            resume_at_reset: false,
            account_block: None,
            rotation_error: Some("no spare".to_owned()),
        });
        rig.seed_session(session).await;
        rig.core
            .command(
                SessionsSend::NAME,
                serde_json::to_value(SessionSendParams {
                    session_id: id.clone(),
                    text: "hello".to_owned(),
                    ..SessionSendParams::default()
                })
                .unwrap(),
                CommandContext::system(CommandId(format!("cmd-{index}")), AppId::MINICODE),
            )
            .await
            .unwrap();
        rig.wait_idle(&id).await;
        ids.push(id);
    }

    for id in &ids[..4] {
        rig.core
            .delete_session(&SessionId(id.clone()))
            .await
            .unwrap();
    }
    for id in &ids[4..] {
        let _ = rig.core.stop_session(&SessionId(id.clone())).await;
    }
    tokio::time::pause();
    tokio::time::advance(HARNESS_IDLE_PARK + Duration::from_secs(1)).await;
    tokio::task::yield_now().await;

    let snapshot = rig.retention().await;
    assert_eq!(
        snapshot.idle_episodes, 0,
        "unscheduled or deleted idle_compaction episodes retained: {snapshot:?}"
    );
    assert_eq!(
        snapshot.usage_recoverable, 0,
        "deleted/cleared usage_recoverable entries retained: {snapshot:?}"
    );
    assert_eq!(
        snapshot.rotation_explained, 0,
        "deleted rotation_explained entries retained: {snapshot:?}"
    );
    rig.core.shutdown().await;
}

#[tokio::test]
async fn warm_session_clears_prepared_turn_input_after_acceptance() {
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(completed_turn("done")));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let session = heavy_session("warm-1", &cwd, harness_id, &model, 4 * 1024);
    rig.seed_session(session).await;
    let big_prompt = "p".repeat(128 * 1024);
    rig.core
        .command(
            SessionsSend::NAME,
            serde_json::to_value(SessionSendParams {
                session_id: "warm-1".to_owned(),
                text: big_prompt,
                ..SessionSendParams::default()
            })
            .unwrap(),
            CommandContext::system(CommandId("warm-cmd-1".into()), AppId::MINICODE),
        )
        .await
        .unwrap();
    rig.wait_idle("warm-1").await;

    let snapshot = rig.retention().await;
    assert_eq!(
        snapshot.runtime_processes, 1,
        "warm process should remain alive until HARNESS_IDLE_PARK: {snapshot:?}"
    );
    assert_eq!(
        snapshot.runtime_prepared, 0,
        "warm session retained prepared TurnInput ({} bytes): {snapshot:?}",
        snapshot.runtime_prepared_bytes
    );
    assert_eq!(snapshot.runtime_prepared_bytes, 0);
    rig.core.shutdown().await;
}

#[tokio::test]
async fn background_updates_keep_one_park_timer() {
    const UPDATES: usize = 600;
    let background = |task: usize| {
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
            tasks: vec![format!("task {task}")],
            agents: 0,
        }))
    };
    let clock = ManualClock::new(10_000);
    let flood = Gate::default();
    let mut script = completed_turn("done");
    script.push(background(0));
    script.push(ScriptStep::Wait(flood.clone()));
    script.extend((1..=UPDATES).map(background));
    let harness = Arc::new(ScriptedHarness::new(script));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();
    rig.seed_session(heavy_session("background", &cwd, harness_id, &model, 16))
        .await;
    rig.send("background", "first").await;
    rig.wait_background("background", "task 0").await;
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let before = tasks();

    flood.release();
    rig.wait_background("background", &format!("task {UPDATES}"))
        .await;
    let snapshot = rig.retention().await;
    let after = tasks();

    assert_eq!(snapshot.park_timers, 1, "{snapshot:?}");
    assert!(
        after < before + 8,
        "{UPDATES} background updates left {after} live tasks, {before} before them"
    );
    rig.core.shutdown().await;
}

#[tokio::test]
async fn deleted_limited_session_clears_usage_and_rotation_side_maps() {
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(Vec::new()).with_account_provider("claude"));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let mut armed = heavy_session("armed-1", &cwd, harness_id, &model, 8 * 1024);
    armed.session.usage_limit = Some(UsageLimit {
        resets_at: Some(90_000),
        resume_at_reset: true,
        account_block: None,
        rotation_error: Some("no spare".to_owned()),
    });
    rig.seed_session(armed).await;

    let mut unscheduled = heavy_session("unsched-1", &cwd, harness_id, &model, 8 * 1024);
    unscheduled.session.usage_limit = Some(UsageLimit {
        resets_at: Some(90_000),
        resume_at_reset: false,
        account_block: None,
        rotation_error: Some("no spare".to_owned()),
    });
    rig.seed_session(unscheduled).await;

    rig.core
        .update_session(
            AppId::MINICODE,
            &SessionId("armed-1".into()),
            crate::metadata::SessionPatch {
                title: Some("t1".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    rig.core
        .update_session(
            AppId::MINICODE,
            &SessionId("unsched-1".into()),
            crate::metadata::SessionPatch {
                title: Some("t2".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    rig.core
        .explain_rotation(
            AccountProvider::Claude,
            vec![("unsched-1:run-unsched-1".into(), "busy".into())],
        )
        .await
        .unwrap();

    rig.core
        .delete_session(&SessionId("armed-1".into()))
        .await
        .unwrap();
    rig.core
        .delete_session(&SessionId("unsched-1".into()))
        .await
        .unwrap();

    let snapshot = rig.retention().await;
    assert_eq!(
        snapshot.usage_waits, 0,
        "deleted armed session left usage_waits: {snapshot:?}"
    );
    assert_eq!(
        snapshot.usage_recoverable, 0,
        "deleted unscheduled session left usage_recoverable: {snapshot:?}"
    );
    assert_eq!(
        snapshot.rotation_explained, 0,
        "deleted session left rotation_explained: {snapshot:?}"
    );
    rig.core.shutdown().await;
}

#[tokio::test]
async fn native_accepted_answer_persists_when_newer_operation_replaced_last_operation() {
    use minicode_harness::api::{NativeAdmission, NativeRefusal};
    use minicode_protocol::sessions::{
        Actor, NativeAdmissionState, NativeAgent, NativeAvailability, NativeControlProfile,
        NativeOperation, NativeOperationKind, NativeReporter, QuestionAnswer, QuestionAnswerItem,
    };

    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(Vec::new()));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let mut session = heavy_session("native-qa-1", &cwd, harness_id, &model, 16);
    session.session.native_agents.push(NativeAgent {
        id: "agent-1".to_owned(),
        parent_agent_id: None,
        source_call_ids: Vec::new(),
        name: "Worker".to_owned(),
        agent_type: None,
        model: None,
        effort: None,
        profile: NativeControlProfile::StopOnly,
        availability: NativeAvailability::Addressable,
        execution: None,
        interactions: Vec::new(),
        last_operation: Some(NativeOperation {
            operation_id: "op-newer".to_owned(),
            action: NativeOperationKind::Stop,
            actor: Actor::user(),
            at: 2_000,
            execution_id: Some("exec-1".to_owned()),
            admission: NativeAdmissionState::Requested,
            reported_by: NativeReporter::Harness,
            reason: None,
        }),
    });
    rig.seed_session(session).await;

    let make_record = |block_id: &str, prompt: &str| AnchoredQuestionAnswer {
        block_id: block_id.to_owned(),
        after_block_id: Some("b-native-qa-1".to_owned()),
        answer: QuestionAnswer {
            title: None,
            agent_id: Some("agent-1".to_owned()),
            agent_name: Some("Worker".to_owned()),
            answered_at: 10_000,
            items: vec![QuestionAnswerItem {
                header: None,
                prompt: prompt.to_owned(),
                selected: vec!["Yes".to_owned()],
                custom: None,
                files: Vec::new(),
            }],
        },
    };
    let make_record =
        |id: &str, prompt: &str| native::AdmissionRecord::Answer(make_record(id, prompt));

    rig.core
        .inbox
        .send(CoreMsg::NativeAdmitted {
            session_id: "native-qa-1".to_owned(),
            operation_id: "op-older".to_owned(),
            admission: NativeAdmission::Accepted,
            record: Some(make_record("qa-op-older", "First?")),
        })
        .await
        .unwrap();
    rig.core
        .inbox
        .send(CoreMsg::NativeAdmitted {
            session_id: "native-qa-1".to_owned(),
            operation_id: "op-second".to_owned(),
            admission: NativeAdmission::Accepted,
            record: Some(make_record("qa-op-second", "Second?")),
        })
        .await
        .unwrap();
    rig.core
        .inbox
        .send(CoreMsg::NativeAdmitted {
            session_id: "native-qa-1".to_owned(),
            operation_id: "op-refused".to_owned(),
            admission: NativeAdmission::Refused {
                reason: NativeRefusal::Unavailable,
                message: "closed".to_owned(),
            },
            record: Some(make_record("qa-op-refused", "Never?")),
        })
        .await
        .unwrap();
    let _ = rig.retention().await;

    let stored = SessionStore::read(&rig.store, |conn| SessionStore::find(conn, "native-qa-1"))
        .await
        .unwrap()
        .unwrap();
    let qa_ids: Vec<&str> = stored
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) if system.question_answer.is_some() => Some(system.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(qa_ids, vec!["qa-op-older", "qa-op-second"]);
    let last_op = stored.session.native_agents[0]
        .last_operation
        .as_ref()
        .unwrap();
    assert_eq!(last_op.operation_id, "op-newer");
    assert_eq!(last_op.admission, NativeAdmissionState::Requested);
    rig.core.shutdown().await;
}
