use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::BackendError;
use minicode_kernel::{ClientId, Clock};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowEvent, JobFollowParams, JobOutcome, JobStartedParams, JobStatus,
    JobStopBy, JobStopParams, JobSubmitParams, JobsListParams, ProcessRef,
};
use minicode_protocol::settings::{JobsBatteryPolicy, SettingChange};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::{
    CallContext, ClientInfo, GrantPolicy, GrantScope, TopicStep, Via, WorkFence,
};
use tokio_util::sync::CancellationToken;

use super::{
    BATTERY_POLL_INTERVAL, FOLLOW_CHANNEL_CAPACITY, JobsDeps, JobsPorts, JobsService,
    OWNER_FINISH_WINDOW,
};
use crate::ports::{
    AwakeKeeper, BatteryReader, BatteryReading, ProcessInspector, SessionAccess, SessionAccessInfo,
};
use crate::store::JobStore;

pub(super) struct ScriptedBattery(Mutex<io::Result<Option<BatteryReading>>>);

impl ScriptedBattery {
    pub(super) fn new(reading: io::Result<Option<BatteryReading>>) -> Arc<ScriptedBattery> {
        Arc::new(ScriptedBattery(Mutex::new(reading)))
    }

    fn set(&self, reading: io::Result<Option<BatteryReading>>) {
        *self.0.lock().unwrap() = reading;
    }
}

impl BatteryReader for ScriptedBattery {
    fn read(&self) -> io::Result<Option<BatteryReading>> {
        match &*self.0.lock().unwrap() {
            Ok(reading) => Ok(*reading),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
}

struct CountingAwake {
    held: Arc<AtomicUsize>,
}

struct GuardToken(Arc<AtomicUsize>);

impl Drop for GuardToken {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl AwakeKeeper for CountingAwake {
    fn acquire(&self, _reason: &str) -> io::Result<Box<dyn Send + Sync>> {
        self.held.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(GuardToken(Arc::clone(&self.held))))
    }
}

pub(super) struct ScriptedProcesses(Mutex<HashMap<u32, bool>>);

impl ScriptedProcesses {
    pub(super) fn all_alive() -> Arc<ScriptedProcesses> {
        Arc::new(ScriptedProcesses(Mutex::new(HashMap::new())))
    }

    pub(super) fn set_alive(&self, pid: u32, alive: bool) {
        self.0.lock().unwrap().insert(pid, alive);
    }
}

impl ProcessInspector for ScriptedProcesses {
    fn is_alive(&self, pid: u32, _started_at: &str) -> io::Result<bool> {
        Ok(*self.0.lock().unwrap().get(&pid).unwrap_or(&true))
    }
}

pub(super) struct FixedSessions(pub(super) HashMap<String, SessionAccessInfo>);

impl SessionAccess for FixedSessions {
    fn session_of(&self, token: &str) -> Option<SessionAccessInfo> {
        self.0.get(token).cloned()
    }

    fn descendants<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async { Ok(Vec::new()) }.boxed()
    }

    fn is_full_access<'a>(
        &'a self,
        _app: AppId,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        async { Ok(true) }.boxed()
    }
}

pub(super) fn cli_ctx() -> CallContext {
    CallContext {
        client: ClientInfo {
            id: ClientId("cli".to_owned()),
            kind: ClientKind::Cli,
            name: "cli".to_owned(),
            app: Some(AppId::MINICODE),
            features: vec![],
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 1,
        env: None,
        grant: None,
        command_id: None,
        cancel: CancellationToken::new(),
    }
}

struct AllowAllPolicy;

impl GrantPolicy for AllowAllPolicy {
    fn allows_method(&self, _name: &str) -> bool {
        true
    }

    fn allows_topic(&self, _name: &str) -> bool {
        true
    }
}

pub(super) fn agent_ctx(token: &str) -> CallContext {
    CallContext {
        client: ClientInfo {
            id: ClientId(format!("agent-{token}")),
            kind: ClientKind::Agent,
            name: "agent".to_owned(),
            app: None,
            features: vec![],
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 2,
        env: None,
        grant: Some(GrantScope {
            token: token.to_owned(),
            policy: Arc::new(AllowAllPolicy),
        }),
        command_id: None,
        cancel: CancellationToken::new(),
    }
}

pub(super) fn submit_params(id: &str) -> JobSubmitParams {
    JobSubmitParams {
        app: None,
        job_id: id.to_owned(),
        cwd: "/tmp/project".to_owned(),
        title: "cargo test".to_owned(),
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        owner: ProcessRef {
            pid: 99,
            started_at: "t0".to_owned(),
        },
        on: None,
        remote: None,
    }
}

pub(super) async fn harness_with(
    battery: Arc<ScriptedBattery>,
    awake_held: Arc<AtomicUsize>,
    processes: Arc<ScriptedProcesses>,
    sessions: Arc<dyn SessionAccess>,
    slots: u32,
) -> (
    tempfile::TempDir,
    Arc<JobsService>,
    SettingsService,
    WorkFence,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("host.db"),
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
                id: "jobs",
                schema: include_str!("../schema.sql"),
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let clock = Clock::system();
    let settings = SettingsService::new(store.clone(), clock.clone(), KnownIds::default());
    let fence = WorkFence::open(store.clone()).await.unwrap();
    let service = Arc::new(JobsService::new(JobsDeps {
        store: JobStore::new(store),
        settings: settings.clone(),
        fence: fence.clone(),
        clock,
        ports: JobsPorts {
            sessions,
            battery,
            awake: Arc::new(CountingAwake { held: awake_held }),
            process: processes,
            ..JobsPorts::default()
        },
        runtime: None,
        default_slots: Some(slots),
    }));
    service.initialize().await.unwrap();
    (dir, service, settings, fence)
}

async fn harness(
    battery: Arc<ScriptedBattery>,
    awake_held: Arc<AtomicUsize>,
    process_alive: Arc<AtomicBool>,
) -> (
    tempfile::TempDir,
    Arc<JobsService>,
    SettingsService,
    WorkFence,
) {
    let processes = ScriptedProcesses::all_alive();
    if !process_alive.load(Ordering::SeqCst) {
        processes.set_alive(99, false);
        processes.set_alive(100, false);
    }
    harness_with(
        battery,
        awake_held,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn battery_start_floor_blocks_charging_and_unreadable_battery_fails_closed() {
    let battery = ScriptedBattery::new(Ok(Some(BatteryReading {
        percent: 25,
        charging: true,
    })));
    let awake = Arc::new(AtomicUsize::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let (_dir, service, settings, _fence) =
        harness(Arc::clone(&battery), Arc::clone(&awake), alive).await;

    settings
        .set(SettingChange::JobsBattery(JobsBatteryPolicy {
            start: Some(30),
            stop: Some(15),
        }))
        .await
        .unwrap();
    service.reload_settings().await.unwrap();

    let ctx = cli_ctx();
    let submitted = service
        .submit(&ctx, submit_params("low-batt-charging"))
        .await
        .unwrap();
    assert!(!submitted.admitted);
    assert_eq!(submitted.job.status, JobStatus::Queued);
    assert_eq!(awake.load(Ordering::SeqCst), 0);

    battery.set(Err(io::Error::other("pmset unavailable")));
    tokio::time::advance(BATTERY_POLL_INTERVAL).await;
    service.schedule_local().await.unwrap();
    let state = service.active_state(AppId::MINICODE).await.unwrap();
    assert!(
        state
            .battery_blocked
            .as_deref()
            .is_some_and(|msg| msg.contains("pmset unavailable"))
    );
    assert!(state.running.is_empty());

    battery.set(Ok(Some(BatteryReading {
        percent: 35,
        charging: false,
    })));
    tokio::time::advance(BATTERY_POLL_INTERVAL).await;
    service.schedule_local().await.unwrap();
    let state = service.active_state(AppId::MINICODE).await.unwrap();
    assert_eq!(state.battery_blocked, None);
    assert_eq!(state.running.len(), 1);
    assert_eq!(awake.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn battery_stop_floor_signals_even_when_charging_and_no_battery_passes() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let (_dir, service, settings, _fence) =
        harness(Arc::clone(&battery), Arc::clone(&awake), alive).await;

    settings
        .set(SettingChange::JobsBattery(JobsBatteryPolicy {
            start: Some(30),
            stop: Some(20),
        }))
        .await
        .unwrap();
    service.reload_settings().await.unwrap();

    let ctx = cli_ctx();
    let submitted = service.submit(&ctx, submit_params("run-1")).await.unwrap();
    assert!(submitted.admitted);
    service
        .started(
            &ctx,
            JobStartedParams {
                app: None,
                job_id: "run-1".to_owned(),
                pid: 100,
                started_at: "t1".to_owned(),
            },
        )
        .await
        .unwrap();
    let (_, mut stream) = service
        .open_follow(
            &ctx,
            JobFollowParams {
                app: None,
                job_id: "run-1".to_owned(),
            },
        )
        .await
        .unwrap();

    battery.set(Err(io::Error::other("read glitch")));
    tokio::time::advance(BATTERY_POLL_INTERVAL).await;
    service.sweep().await.unwrap();
    let current = service.get(&ctx, "run-1", None).await.unwrap();
    assert_eq!(current.stop_requested, None);

    battery.set(Ok(Some(BatteryReading {
        percent: 10,
        charging: true,
    })));
    tokio::time::advance(BATTERY_POLL_INTERVAL).await;
    service.sweep().await.unwrap();

    let step = stream.next().await.unwrap();
    let TopicStep::Event(item) = step else {
        panic!("expected stop event, got {step:?}");
    };
    let event: JobFollowEvent = serde_json::from_value(item.data.to_value()).unwrap();
    assert_eq!(
        event,
        JobFollowEvent::Stop {
            by: JobStopBy::Battery,
            grace_ms: 5_000,
        }
    );
}

#[tokio::test]
async fn starting_and_running_jobs_block_updates_and_update_reservation_blocks_admission() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let (_dir, service, _settings, fence) = harness(battery, Arc::clone(&awake), alive).await;
    let ctx = cli_ctx();

    let first = service.submit(&ctx, submit_params("job-1")).await.unwrap();
    assert!(first.admitted);
    let declined = fence.reserve("build-next").await.unwrap();
    assert!(matches!(
        declined,
        minicode_runtime::ReserveOutcome::Declined {
            reason: minicode_runtime::DeclineReason::RunningWork,
            ..
        }
    ));

    service
        .finished(
            &ctx,
            JobFinishedParams {
                app: None,
                job_id: "job-1".to_owned(),
                outcome: JobOutcome::Exited { code: 0 },
            },
        )
        .await
        .unwrap();
    assert_eq!(awake.load(Ordering::SeqCst), 0);
    assert_eq!(
        fence.reserve("build-next").await.unwrap(),
        minicode_runtime::ReserveOutcome::Reserved
    );

    let second = service.submit(&ctx, submit_params("job-2")).await.unwrap();
    assert!(!second.admitted);
    assert_eq!(second.job.status, JobStatus::Queued);

    fence.release().await.unwrap();
    service.schedule_local().await.unwrap();
    let listed = service.list(&ctx, JobsListParams::default()).await.unwrap();
    assert!(
        listed
            .jobs
            .iter()
            .any(|job| job.id == "job-2" && job.status == JobStatus::Starting)
    );
}

#[tokio::test]
async fn lagged_follow_stream_recovers_fresh_snapshot_and_never_loses_admission() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    let ctx = cli_ctx();

    service.submit(&ctx, submit_params("hold")).await.unwrap();
    service.submit(&ctx, submit_params("waiter")).await.unwrap();

    let (_initial, mut stream) = service
        .open_follow(
            &ctx,
            JobFollowParams {
                app: None,
                job_id: "waiter".to_owned(),
            },
        )
        .await
        .unwrap();

    {
        let mut live = service.live.lock().await;
        let tx = live.follower_tx("waiter");
        for idx in 0..(FOLLOW_CHANNEL_CAPACITY + 10) {
            let _ = tx.send(JobFollowEvent::Queued {
                position: (idx + 2) as u32,
                ahead: (idx + 1) as u32,
                idle_machines: Vec::new(),
                wait_reason: None,
            });
        }
    }

    service
        .finished(
            &ctx,
            JobFinishedParams {
                app: None,
                job_id: "hold".to_owned(),
                outcome: JobOutcome::Exited { code: 0 },
            },
        )
        .await
        .unwrap();

    let step = stream.next().await.unwrap();
    let TopicStep::Event(item) = step else {
        panic!("expected recovered admitted event, got {step:?}");
    };
    let event: JobFollowEvent = serde_json::from_value(item.data.to_value()).unwrap();
    assert_eq!(event, JobFollowEvent::Admitted);
}

#[tokio::test]
async fn concurrent_schedule_passes_never_over_admit_slots_across_locks() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        2,
    )
    .await;
    let ctx = cli_ctx();

    let mut j0 = submit_params("j0");
    j0.locks = vec!["L".to_owned(), "M".to_owned()];
    assert!(service.submit(&ctx, j0).await.unwrap().admitted);

    let mut j1 = submit_params("j1");
    j1.locks = vec!["L".to_owned()];
    assert!(!service.submit(&ctx, j1).await.unwrap().admitted);

    let mut j2 = submit_params("j2");
    j2.locks = vec!["M".to_owned()];
    assert!(!service.submit(&ctx, j2).await.unwrap().admitted);

    let j3 = submit_params("j3");
    assert!(service.submit(&ctx, j3).await.unwrap().admitted);

    let (finish_res, sched_a, sched_b) = tokio::join!(
        service.finished(
            &ctx,
            JobFinishedParams {
                app: None,
                job_id: "j0".to_owned(),
                outcome: JobOutcome::Exited { code: 0 },
            },
        ),
        service.schedule_local(),
        service.schedule_local(),
    );
    finish_res.unwrap();
    sched_a.unwrap();
    sched_b.unwrap();

    let state = service.active_state(AppId::MINICODE).await.unwrap();
    assert!(
        state.running.len() <= 2,
        "over-admitted {} jobs on 2 slots",
        state.running.len()
    );
}

#[tokio::test(start_paused = true)]
async fn abandoned_running_job_waits_finish_window_while_owner_lives() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        Arc::clone(&processes),
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    let ctx = cli_ctx();

    let mut params = submit_params("short-run");
    params.owner = ProcessRef {
        pid: 500,
        started_at: "owner".to_owned(),
    };
    assert!(service.submit(&ctx, params).await.unwrap().admitted);
    service
        .started(
            &ctx,
            JobStartedParams {
                app: None,
                job_id: "short-run".to_owned(),
                pid: 501,
                started_at: "child".to_owned(),
            },
        )
        .await
        .unwrap();

    processes.set_alive(501, false);
    service.sweep().await.unwrap();
    let still_running = service.get(&ctx, "short-run", None).await.unwrap();
    assert_eq!(still_running.status, JobStatus::Running);

    tokio::time::advance(OWNER_FINISH_WINDOW - Duration::from_secs(1)).await;
    service.sweep().await.unwrap();
    assert_eq!(
        service.get(&ctx, "short-run", None).await.unwrap().status,
        JobStatus::Running
    );

    tokio::time::advance(Duration::from_secs(2)).await;
    service.sweep().await.unwrap();
    let ended = service.get(&ctx, "short-run", None).await.unwrap();
    assert_eq!(ended.status, JobStatus::Ended);
    assert!(matches!(ended.outcome, Some(JobOutcome::Lost { .. })));
}

#[tokio::test]
async fn jobs_started_refuses_job_with_pending_stop_and_ends_it_stopped() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    let ctx = cli_ctx();

    assert!(
        service
            .submit(&ctx, submit_params("pre-stopped"))
            .await
            .unwrap()
            .admitted
    );
    service
        .stop(
            &ctx,
            JobStopParams {
                app: None,
                job_id: "pre-stopped".to_owned(),
                by: Some(JobStopBy::User),
            },
        )
        .await
        .unwrap();

    let err = service
        .started(
            &ctx,
            JobStartedParams {
                app: None,
                job_id: "pre-stopped".to_owned(),
                pid: 4242,
                started_at: "t-start".to_owned(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("job_stopped"));

    let row = service.get(&ctx, "pre-stopped", None).await.unwrap();
    assert_eq!(row.status, JobStatus::Ended);
    assert_eq!(
        row.outcome,
        Some(JobOutcome::Stopped {
            by: JobStopBy::User,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn five_hour_wait_without_max_wait_stays_queued_and_admits_when_slot_frees() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    let ctx = cli_ctx();

    assert!(
        service
            .submit(&ctx, submit_params("long-holder"))
            .await
            .unwrap()
            .admitted
    );
    service
        .started(
            &ctx,
            JobStartedParams {
                app: None,
                job_id: "long-holder".to_owned(),
                pid: 1,
                started_at: "t0".to_owned(),
            },
        )
        .await
        .unwrap();
    let waiter = service
        .submit(&ctx, submit_params("patient"))
        .await
        .unwrap();
    assert!(!waiter.admitted);

    let (_initial, mut stream) = service
        .open_follow(
            &ctx,
            JobFollowParams {
                app: None,
                job_id: "patient".to_owned(),
            },
        )
        .await
        .unwrap();

    for _ in 0..5 {
        tokio::time::advance(Duration::from_secs(3600)).await;
        service.sweep().await.unwrap();
    }
    assert_eq!(
        service.get(&ctx, "patient", None).await.unwrap().status,
        JobStatus::Queued
    );

    service
        .finished(
            &ctx,
            JobFinishedParams {
                app: None,
                job_id: "long-holder".to_owned(),
                outcome: JobOutcome::Exited { code: 0 },
            },
        )
        .await
        .unwrap();

    let step = stream.next().await.unwrap();
    let TopicStep::Event(item) = step else {
        panic!("expected admitted after 5h wait, got {step:?}");
    };
    let event: JobFollowEvent = serde_json::from_value(item.data.to_value()).unwrap();
    assert_eq!(event, JobFollowEvent::Admitted);
}

#[tokio::test]
async fn agent_list_reports_slots_and_other_counts_and_stop_rejects_user_by() {
    let mut sessions = HashMap::new();
    sessions.insert(
        "tok-a".to_owned(),
        SessionAccessInfo {
            session_id: "sess-a".to_owned(),
            app: AppId::MINICODE,
        },
    );
    sessions.insert(
        "tok-b".to_owned(),
        SessionAccessInfo {
            session_id: "sess-b".to_owned(),
            app: AppId::MINICODE,
        },
    );
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(sessions)),
        1,
    )
    .await;

    let ctx_a = agent_ctx("tok-a");
    let ctx_b = agent_ctx("tok-b");

    let mut job_a = submit_params("job-a");
    job_a.title = "secret-build-a".to_owned();
    assert!(service.submit(&ctx_a, job_a).await.unwrap().admitted);

    let mut job_b = submit_params("job-b");
    job_b.title = "build-b".to_owned();
    assert!(!service.submit(&ctx_b, job_b).await.unwrap().admitted);

    let list_b = service
        .list(
            &ctx_b,
            JobsListParams {
                include_ended: Some(false),
                ..JobsListParams::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(list_b.slots, 1);
    assert_eq!(list_b.other_running, 1);
    assert_eq!(list_b.other_queued, 0);
    assert_eq!(list_b.jobs.len(), 1);
    assert_eq!(list_b.jobs[0].id, "job-b");

    let err = service
        .stop(
            &ctx_a,
            JobStopParams {
                app: None,
                job_id: "job-a".to_owned(),
                by: Some(JobStopBy::User),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("stop_by_refused"));
}

#[tokio::test]
async fn battery_stop_floor_stops_runner_hosted_job() {
    let battery = ScriptedBattery::new(Ok(Some(BatteryReading {
        percent: 80,
        charging: false,
    })));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, settings, _fence) = harness_with(
        Arc::clone(&battery),
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    settings
        .set(SettingChange::JobsBattery(JobsBatteryPolicy {
            start: Some(30),
            stop: Some(25),
        }))
        .await
        .unwrap();
    service.reload_settings().await.unwrap();

    let now = service.clock.now_ms();
    let runner_job = crate::store::NewJob {
        id: "runner-batt-1".to_owned(),
        role: minicode_protocol::jobs::JobRole::Runner,
        app: AppId::MINICODE,
        machine_id: None,
        machine_name: None,
        origin_env: Some("env-origin".to_owned()),
        session_id: None,
        project_id: None,
        cwd: "ws-key".to_owned(),
        rel_dir: None,
        title: "remote build".to_owned(),
        command: None,
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        commit_sha: Some("abc123".to_owned()),
        base_commit: None,
        initial_state: crate::store::JobState::Running {
            queued_at: now,
            started_at: now,
            process: Some(ProcessRef {
                pid: 4242,
                started_at: "t1".to_owned(),
            }),
        },
        owner: None,
        transfer_manifest: None,
        detached: false,
        acknowledged: false,
        delivered: true,
        request_fingerprint: "fp-batt".to_owned(),
        created_at: now,
    };
    let _ = service.store.insert_or_match(runner_job).await.unwrap();
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut live = service.live.lock().await;
        live.has_unfinished = true;
        live.runner_handles
            .insert("runner-batt-1".to_owned(), stop_tx);
    }

    battery.set(Ok(Some(BatteryReading {
        percent: 20,
        charging: true,
    })));
    service.sweep().await.unwrap();

    assert_eq!(
        stop_rx.try_recv().ok(),
        Some(JobStopBy::Battery),
        "battery stop floor must signal runner-hosted jobs through runner_handles"
    );
    let stored = service.store.get("runner-batt-1").await.unwrap().unwrap();
    assert_eq!(stored.stop_requested, Some(JobStopBy::Battery));
}

#[tokio::test]
async fn new_active_subscriber_does_not_suppress_live_update_and_list_summaries_omits_files() {
    let battery = ScriptedBattery::new(Ok(None));
    let awake = Arc::new(AtomicUsize::new(0));
    let processes = ScriptedProcesses::all_alive();
    let (_dir, service, _settings, _fence) = harness_with(
        battery,
        awake,
        processes,
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;

    let ctx = cli_ctx();
    let mut sub1 = service.subscribe_active(&ctx, None).await.unwrap();
    let _ = sub1.borrow_and_update();

    assert!(
        service
            .submit(&ctx, submit_params("m1-job"))
            .await
            .unwrap()
            .admitted
    );
    let _ = sub1.changed().await;
    let _ = sub1.borrow_and_update();

    let now = service.clock.now_ms();
    let many_files: Vec<minicode_protocol::jobs::JobFileEntry> = (0..50)
        .map(|i| minicode_protocol::jobs::JobFileEntry {
            path: format!("out/file-{i}.txt"),
            size: 10,
            sha256: "deadbeef".to_owned(),
        })
        .collect();
    service
        .store
        .update_files("m1-job", many_files, now)
        .await
        .unwrap();
    let _ = service
        .store
        .mark_ended("m1-job", JobOutcome::Exited { code: 0 }, now + 1)
        .await
        .unwrap();

    let _sub2 = service.subscribe_active(&ctx, None).await.unwrap();
    assert!(
        sub1.has_changed().unwrap(),
        "new subscriber must update watch channel together with equality cache so existing subscribers do not miss updates"
    );

    let summaries = service.store.list_summaries().await.unwrap();
    let row = summaries.iter().find(|r| r.id == "m1-job").unwrap();
    assert!(
        row.files.is_empty(),
        "list_summaries must omit files manifest"
    );
    assert!(row.command.is_none(), "list_summaries must omit command");
    assert_eq!(
        row.files_count, 50,
        "list_summaries must preserve files_count via json_array_length"
    );
}
