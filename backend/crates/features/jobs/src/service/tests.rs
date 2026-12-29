use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use minicode_kernel::{ClientId, Clock};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::jobs::{
    JobFollowEvent, JobFollowParams, JobOutcome, JobStartedParams, JobStatus, JobStopBy,
    JobSubmitParams, JobsListParams, ProcessRef,
};
use minicode_protocol::settings::{JobsBatteryPolicy, SettingChange};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::{CallContext, ClientInfo, TopicStep, Via, WorkFence};
use tokio_util::sync::CancellationToken;

use super::{JobsDeps, JobsPorts, JobsService};
use crate::ports::{AwakeKeeper, BatteryReader, BatteryReading, ProcessInspector};
use crate::store::JobStore;

struct ScriptedBattery(Mutex<io::Result<Option<BatteryReading>>>);

impl ScriptedBattery {
    fn new(reading: io::Result<Option<BatteryReading>>) -> Arc<ScriptedBattery> {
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

struct FixedProcess(Arc<AtomicBool>);

impl ProcessInspector for FixedProcess {
    fn is_alive(&self, _pid: u32, _started_at: &str) -> io::Result<bool> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn cli_ctx() -> CallContext {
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

fn submit_params(id: &str) -> JobSubmitParams {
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
            battery,
            awake: Arc::new(CountingAwake { held: awake_held }),
            process: Arc::new(FixedProcess(process_alive)),
            ..JobsPorts::default()
        },
        default_slots: Some(1),
    }));
    service.initialize().await.unwrap();
    (dir, service, settings, fence)
}

#[tokio::test]
async fn battery_start_floor_blocks_admission_and_unreadable_battery_fails_closed() {
    let battery = ScriptedBattery::new(Ok(Some(BatteryReading {
        percent: 25,
        charging: false,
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
        .submit(&ctx, submit_params("low-batt"))
        .await
        .unwrap();
    assert!(!submitted.admitted);
    assert_eq!(submitted.job.status, JobStatus::Queued);
    assert_eq!(awake.load(Ordering::SeqCst), 0);

    battery.set(Err(io::Error::other("pmset unavailable")));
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
    service.schedule_local().await.unwrap();
    let state = service.active_state(AppId::MINICODE).await.unwrap();
    assert_eq!(state.battery_blocked, None);
    assert_eq!(state.running.len(), 1);
    assert_eq!(awake.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn battery_stop_floor_signals_running_job_and_no_battery_passes() {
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
    service.sweep().await.unwrap();
    let current = service.get(&ctx, "run-1", None).await.unwrap();
    assert_eq!(current.stop_requested, None);

    battery.set(Ok(Some(BatteryReading {
        percent: 10,
        charging: false,
    })));
    settings
        .set(SettingChange::JobsBattery(JobsBatteryPolicy {
            start: Some(30),
            stop: Some(20),
        }))
        .await
        .unwrap();
    service.reload_settings().await.unwrap();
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
            minicode_protocol::jobs::JobFinishedParams {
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
