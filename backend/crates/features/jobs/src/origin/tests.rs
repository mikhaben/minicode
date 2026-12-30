use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, EnvMap, GuardConfig, ManualClock};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::jobs::{
    JobLogChunk, JobLogParams, JobOutcome, JobRole, JobStatus, JobsAck, JobsGet,
};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::storage::{HomeVolume, Storage};
use minicode_runtime::{CallContext, ClientInfo, TopicStep, Via, WorkFence};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::OriginProgress;
use super::follow::{LOG_STILL_ARRIVING_WARNING, LogDrainResult, RunnerTiming, is_log_complete};
use crate::ports::{
    JobResultNotice, RemoteLinks, RemoteMachineRef, RemoteTopicStream, ResultDelivery,
};
use crate::runner::RunnerRuntime;
use crate::service::{JobsDeps, JobsPorts, JobsService};
use crate::store::{JobState, JobStore, NewJob};

struct ScriptedLogRemote {
    ack_calls: Arc<AtomicUsize>,
    log_mode: Arc<AtomicUsize>,
    job_get: Option<Value>,
}

impl RemoteLinks for ScriptedLogRemote {
    fn local_environment_id(&self) -> String {
        "env-origin".to_owned()
    }

    fn idle_machines(&self, _: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn resolve_machine<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<RemoteMachineRef, BackendError>> {
        async { Err(BackendError::new(ErrorCode::NotFound, "unused")) }.boxed()
    }

    fn call<'a>(
        &'a self,
        _: &'a str,
        _: AppId,
        method: &'a str,
        _: Value,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        let ack_calls = Arc::clone(&self.ack_calls);
        let job_get = self.job_get.clone();
        let method = method.to_owned();
        async move {
            if method == JobsAck::NAME {
                ack_calls.fetch_add(1, Ordering::SeqCst);
                return Ok(json!({ "ok": true }));
            }
            if method == JobsGet::NAME
                && let Some(job_get) = job_get
            {
                return Ok(job_get);
            }
            Ok(json!({ "files": [] }))
        }
        .boxed()
    }

    fn subscribe<'a>(
        &'a self,
        _: &'a str,
        _: AppId,
        _: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RemoteTopicStream, BackendError>> {
        let mode = self.log_mode.load(Ordering::SeqCst);
        let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
        async move {
            match mode {
                0 => {
                    if offset == 0 {
                        let s = futures::stream::once(async {
                            json!({
                                "offset": 0,
                                "droppedBefore": 0,
                                "dataBase64": BASE64.encode(b"part1\n"),
                                "eof": false
                            })
                        })
                        .chain(futures::stream::pending());
                        Ok(Box::pin(s) as RemoteTopicStream)
                    } else {
                        Ok(Box::pin(futures::stream::pending()) as RemoteTopicStream)
                    }
                }
                1 => Err(BackendError::new(ErrorCode::NotFound, "runner log removed")),
                _ => {
                    let s = futures::stream::once(async move {
                        json!({
                            "offset": offset,
                            "droppedBefore": 0,
                            "dataBase64": BASE64.encode(b"part2\n"),
                            "eof": true
                        })
                    });
                    Ok(Box::pin(s) as RemoteTopicStream)
                }
            }
        }
        .boxed()
    }
}

struct CapturedNotice {
    missing_files: Vec<String>,
    started: bool,
    duration_ms: Option<i64>,
    user_stopped: bool,
}

struct CaptureDelivery(Arc<std::sync::Mutex<Vec<CapturedNotice>>>);

impl ResultDelivery for CaptureDelivery {
    fn job_ended<'a>(
        &'a self,
        notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        let notice = CapturedNotice {
            missing_files: notice.missing_files.to_vec(),
            started: notice.started,
            duration_ms: notice.duration_ms,
            user_stopped: notice.user_stopped,
        };
        let store = Arc::clone(&self.0);
        async move {
            store.lock().unwrap().push(notice);
            Ok(())
        }
        .boxed()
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

async fn make_service(
    dir: &tempfile::TempDir,
    clock: Clock,
    remote: ScriptedLogRemote,
    delivery: CaptureDelivery,
) -> Arc<JobsService> {
    let db = dir.path().join("jobs.db");
    let schemas = [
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
    ];
    let store = Store::open(&db, &schemas).unwrap();
    let settings = SettingsService::new(store.clone(), clock.clone(), KnownIds::default());
    let fence = WorkFence::open(store.clone()).await.unwrap();
    let ports = JobsPorts {
        remote: Arc::new(remote),
        delivery: Arc::new(delivery),
        ..JobsPorts::default()
    };
    let login = Arc::new(LoginEnvironment::inherited_only(EnvMap::default()));
    let guard = GuardConfig {
        guard_exe: dir.path().join("no-guard"),
        admission: None,
    };
    let git = GitRunner::with_user_umask(Arc::clone(&login), guard.clone(), 0o022).unwrap();
    let storage = Storage::new(
        "test-origin".to_owned(),
        Arc::new(HomeVolume::new(dir.path().to_path_buf())),
    );
    let runtime = RunnerRuntime::new(dir.path().to_path_buf(), git, guard, login, storage);
    Arc::new(JobsService::new(JobsDeps {
        store: JobStore::new(store),
        settings,
        fence,
        clock,
        ports,
        runtime: Some(runtime),
        default_slots: None,
    }))
}

async fn insert_running_origin(service: &JobsService, id: &str) {
    let now = service.clock.now_ms();
    insert_origin(
        service,
        id,
        JobState::Running {
            queued_at: now,
            started_at: now,
            process: None,
        },
    )
    .await;
}

async fn insert_origin(service: &JobsService, id: &str, initial_state: JobState) {
    let now = service.clock.now_ms();
    let _ = service
        .store
        .insert_or_match(NewJob {
            id: id.to_owned(),
            role: JobRole::Origin,
            app: AppId::MINICODE,
            machine_id: Some("env-runner".to_owned()),
            machine_name: Some("box".to_owned()),
            origin_env: Some("env-origin".to_owned()),
            session_id: Some("sess-1".to_owned()),
            project_id: Some("proj-1".to_owned()),
            cwd: "/tmp/repo".to_owned(),
            rel_dir: None,
            title: format!("test {id}"),
            command: None,
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            commit_sha: Some("abc123".to_owned()),
            base_commit: None,
            initial_state,
            owner: None,
            transfer_manifest: None,
            detached: true,
            acknowledged: false,
            delivered: false,
            request_fingerprint: format!("fp-{id}"),
            created_at: now,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_delayed_runner_result_keeps_execution_times_and_the_stop_notice_duration() {
    let queued_at = 9_000;
    let started_at = 10_000;
    let receipt_at = 100_000;
    for (id, initial_state, ended_at, duration_ms) in [
        (
            "delayed-after-running",
            JobState::Running {
                queued_at,
                started_at,
                process: None,
            },
            12_500,
            Some(2_500),
        ),
        ("first-seen-ended", JobState::Preparing, 12_500, Some(2_500)),
        ("runner-clock-reversed", JobState::Preparing, 9_500, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ManualClock::new(1_000);
        let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = make_service(
            &dir,
            clock.clock(),
            ScriptedLogRemote {
                ack_calls: Arc::new(AtomicUsize::new(0)),
                log_mode: Arc::new(AtomicUsize::new(2)),
                job_get: Some(json!({
                    "job": {
                        "id": id, "seq": 1, "role": "runner", "app": "minicode",
                        "cwd": "/runner/repo", "title": id, "status": "ended",
                        "outcome": { "kind": "stopped", "by": "user" },
                        "createdAt": queued_at, "queuedAt": queued_at, "startedAt": started_at,
                        "endedAt": ended_at, "updatedAt": ended_at
                    }
                })),
            },
            CaptureDelivery(Arc::clone(&delivered)),
        )
        .await;
        insert_origin(&service, id, initial_state).await;
        let job = service.store.get(id).await.unwrap().unwrap();
        clock.set_ms(receipt_at);

        assert!(matches!(
            service
                .step_origin_job(&job, "env-runner", &Arc::new(Notify::new()), &mut None)
                .await,
            Ok(OriginProgress::Complete)
        ));
        let stored = service.store.get(id).await.unwrap().unwrap();
        assert_eq!(stored.state.ended_at(), Some(ended_at), "{id}");
        assert_eq!(stored.state.queued_at(), Some(queued_at), "{id}");
        assert_eq!(stored.state.started_at(), Some(started_at), "{id}");
        assert_eq!(stored.updated_at, receipt_at, "{id}");
        assert!(stored.acknowledged && stored.delivered, "{id}");
        let notices = delivered.lock().unwrap();
        assert_eq!(notices.len(), 1, "{id}");
        assert_eq!(notices[0].duration_ms, duration_ms, "{id}");
        assert!(notices[0].started, "{id}");
        assert!(notices[0].user_stopped, "{id}");
    }
}

#[tokio::test]
async fn incomplete_log_topic_streams_wait_for_eof_and_clear_still_arriving_warning() {
    let dir = tempfile::tempdir().unwrap();
    let ack_calls = Arc::new(AtomicUsize::new(0));
    let log_mode = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = make_service(
        &dir,
        Clock::system(),
        ScriptedLogRemote {
            ack_calls: Arc::clone(&ack_calls),
            log_mode: Arc::clone(&log_mode),
            job_get: None,
        },
        CaptureDelivery(Arc::clone(&delivered)),
    )
    .await;
    insert_running_origin(&service, "h11-eof-job").await;

    let (init_before, mut stream_before) = service
        .open_log(
            &cli_ctx(),
            JobLogParams {
                app: None,
                job_id: "h11-eof-job".to_owned(),
                offset: 0,
            },
        )
        .await
        .unwrap();
    let init_chunk: JobLogChunk = serde_json::from_value(init_before.data.to_value()).unwrap();
    assert!(!init_chunk.eof);

    let job = service.store.get("h11-eof-job").await.unwrap().unwrap();
    assert!(matches!(
        service
            .drain_remote_log_once("env-runner", &job)
            .await
            .unwrap(),
        LogDrainResult::TimedOut
    ));
    let step1 = stream_before.next().await.unwrap();
    let chunk1: JobLogChunk = match step1 {
        TopicStep::Event(item) => serde_json::from_value(item.data.to_value()).unwrap(),
        other => panic!("expected part1 chunk event, got {other:?}"),
    };
    assert_eq!(BASE64.decode(&chunk1.data_base64).unwrap(), b"part1\n");
    assert!(
        !chunk1.eof,
        "part1 must not mark eof while log is incomplete"
    );

    let res = service
        .finish_origin_ended(
            &job,
            "env-runner",
            JobOutcome::Exited { code: 0 },
            Vec::new(),
            vec![LOG_STILL_ARRIVING_WARNING.to_owned()],
            RunnerTiming::default(),
            false,
            false,
        )
        .await;
    assert!(res.is_err());
    let stored = service.store.get("h11-eof-job").await.unwrap().unwrap();
    assert_eq!(stored.state.status(), JobStatus::Ended);
    assert!(!is_log_complete(&stored));
    assert_eq!(ack_calls.load(Ordering::SeqCst), 0);

    let (init_after, mut stream_after) = service
        .open_log(
            &cli_ctx(),
            JobLogParams {
                app: None,
                job_id: "h11-eof-job".to_owned(),
                offset: 0,
            },
        )
        .await
        .unwrap();
    let after_chunk: JobLogChunk = serde_json::from_value(init_after.data.to_value()).unwrap();
    assert_eq!(BASE64.decode(&after_chunk.data_base64).unwrap(), b"part1\n");
    assert!(
        !after_chunk.eof,
        "subscriber opening after job ended must not get eof while remote log is still arriving"
    );

    assert!(
        tokio::time::timeout(Duration::from_millis(80), stream_before.next())
            .await
            .is_err(),
        "pre-end subscriber must stay open waiting for remaining log bytes"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(80), stream_after.next())
            .await
            .is_err(),
        "post-end subscriber must stay open waiting for remaining log bytes"
    );

    log_mode.store(2, Ordering::SeqCst);
    service
        .finalize_origin_post_end(
            &stored,
            "env-runner",
            JobOutcome::Exited { code: 0 },
            false,
            false,
        )
        .await
        .unwrap();
    assert_eq!(ack_calls.load(Ordering::SeqCst), 1);

    let mut before_rest = Vec::new();
    let mut before_eof = false;
    while !before_eof {
        match tokio::time::timeout(Duration::from_secs(2), stream_before.next())
            .await
            .unwrap()
            .unwrap()
        {
            TopicStep::Event(item) => {
                let c: JobLogChunk = serde_json::from_value(item.data.to_value()).unwrap();
                before_rest.extend_from_slice(&BASE64.decode(&c.data_base64).unwrap());
                before_eof = c.eof;
            }
            other => panic!("expected event before eof, got {other:?}"),
        }
    }
    assert_eq!(before_rest, b"part2\n");

    let mut after_rest = Vec::new();
    let mut after_eof = false;
    while !after_eof {
        match tokio::time::timeout(Duration::from_secs(2), stream_after.next())
            .await
            .unwrap()
            .unwrap()
        {
            TopicStep::Event(item) => {
                let c: JobLogChunk = serde_json::from_value(item.data.to_value()).unwrap();
                after_rest.extend_from_slice(&BASE64.decode(&c.data_base64).unwrap());
                after_eof = c.eof;
            }
            other => panic!("expected event before eof, got {other:?}"),
        }
    }
    assert_eq!(after_rest, b"part2\n");

    let completed = service.store.get("h11-eof-job").await.unwrap().unwrap();
    assert!(completed.acknowledged);
    assert!(is_log_complete(&completed));
    assert!(
        !completed
            .file_warnings
            .iter()
            .any(|w| w == LOG_STILL_ARRIVING_WARNING),
        "still-arriving warning must be removed once the log reaches EOF: {:?}",
        completed.file_warnings
    );
}

#[tokio::test]
async fn incomplete_log_delivers_outcome_without_acking_until_gone() {
    let dir = tempfile::tempdir().unwrap();
    let ack_calls = Arc::new(AtomicUsize::new(0));
    let log_mode = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = make_service(
        &dir,
        Clock::system(),
        ScriptedLogRemote {
            ack_calls: Arc::clone(&ack_calls),
            log_mode: Arc::clone(&log_mode),
            job_get: None,
        },
        CaptureDelivery(Arc::clone(&delivered)),
    )
    .await;
    insert_running_origin(&service, "h11-gone-job").await;

    let job = service.store.get("h11-gone-job").await.unwrap().unwrap();
    assert!(matches!(
        service
            .drain_remote_log_once("env-runner", &job)
            .await
            .unwrap(),
        LogDrainResult::TimedOut
    ));

    let res = service
        .finish_origin_ended(
            &job,
            "env-runner",
            JobOutcome::Exited { code: 0 },
            Vec::new(),
            vec![LOG_STILL_ARRIVING_WARNING.to_owned()],
            RunnerTiming::default(),
            false,
            false,
        )
        .await;
    assert!(res.is_err());
    assert_eq!(ack_calls.load(Ordering::SeqCst), 0);
    let stored = service.store.get("h11-gone-job").await.unwrap().unwrap();
    assert!(stored.delivered);
    assert!(!stored.acknowledged);
    assert!(
        delivered.lock().unwrap()[0]
            .missing_files
            .iter()
            .any(|w| w == LOG_STILL_ARRIVING_WARNING)
    );

    log_mode.store(1, Ordering::SeqCst);
    service
        .finalize_origin_post_end(
            &stored,
            "env-runner",
            JobOutcome::Exited { code: 0 },
            false,
            false,
        )
        .await
        .unwrap();
    assert_eq!(ack_calls.load(Ordering::SeqCst), 1);
    let after = service.store.get("h11-gone-job").await.unwrap().unwrap();
    assert!(after.acknowledged);
    assert!(
        !after
            .file_warnings
            .iter()
            .any(|w| w == LOG_STILL_ARRIVING_WARNING),
        "still-arriving warning must be replaced when the remote log is gone: {:?}",
        after.file_warnings
    );
    assert!(
        after
            .file_warnings
            .iter()
            .any(|w| w.contains("remote log incomplete"))
    );
}

struct FailAckOnceRemote {
    ack_calls: Arc<AtomicUsize>,
    fail_next_ack: Arc<std::sync::atomic::AtomicBool>,
}

impl RemoteLinks for FailAckOnceRemote {
    fn local_environment_id(&self) -> String {
        "env-origin".to_owned()
    }

    fn idle_machines(&self, _: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn resolve_machine<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<RemoteMachineRef, BackendError>> {
        async { Err(BackendError::new(ErrorCode::NotFound, "unused")) }.boxed()
    }

    fn call<'a>(
        &'a self,
        _: &'a str,
        _: AppId,
        method: &'a str,
        _: Value,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        let ack_calls = Arc::clone(&self.ack_calls);
        let fail_next = Arc::clone(&self.fail_next_ack);
        let method = method.to_owned();
        async move {
            if method == JobsAck::NAME {
                ack_calls.fetch_add(1, Ordering::SeqCst);
                if fail_next.swap(false, Ordering::SeqCst) {
                    return Err(BackendError::new(
                        ErrorCode::Unavailable,
                        "transient link drop during ack",
                    ));
                }
                return Ok(json!({ "ok": true }));
            }
            Ok(json!({ "files": [] }))
        }
        .boxed()
    }

    fn subscribe<'a>(
        &'a self,
        _: &'a str,
        _: AppId,
        _: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RemoteTopicStream, BackendError>> {
        let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
        async move {
            let s = futures::stream::once(async move {
                json!({
                    "offset": offset,
                    "droppedBefore": 0,
                    "dataBase64": "",
                    "eof": true
                })
            });
            Ok(Box::pin(s) as RemoteTopicStream)
        }
        .boxed()
    }
}

#[tokio::test]
async fn runner_reported_lost_retries_ack_until_runner_acknowledges() {
    let dir = tempfile::tempdir().unwrap();
    let ack_calls = Arc::new(AtomicUsize::new(0));
    let fail_next_ack = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let db = dir.path().join("jobs.db");
    let schemas = [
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
    ];
    let store = Store::open(&db, &schemas).unwrap();
    let clock = Clock::system();
    let settings = SettingsService::new(store.clone(), clock.clone(), KnownIds::default());
    let fence = WorkFence::open(store.clone()).await.unwrap();
    let ports = JobsPorts {
        remote: Arc::new(FailAckOnceRemote {
            ack_calls: Arc::clone(&ack_calls),
            fail_next_ack: Arc::clone(&fail_next_ack),
        }),
        ..JobsPorts::default()
    };
    let login = Arc::new(LoginEnvironment::inherited_only(EnvMap::default()));
    let guard = GuardConfig {
        guard_exe: dir.path().join("no-guard"),
        admission: None,
    };
    let git = GitRunner::with_user_umask(Arc::clone(&login), guard.clone(), 0o022).unwrap();
    let storage = Storage::new(
        "test-origin".to_owned(),
        Arc::new(HomeVolume::new(dir.path().to_path_buf())),
    );
    let runtime = RunnerRuntime::new(dir.path().to_path_buf(), git, guard, login, storage);
    let service = Arc::new(JobsService::new(JobsDeps {
        store: JobStore::new(store),
        settings,
        fence,
        clock,
        ports,
        runtime: Some(runtime),
        default_slots: None,
    }));
    insert_running_origin(&service, "runner-lost-ack").await;
    let job = service.store.get("runner-lost-ack").await.unwrap().unwrap();
    let lost = JobOutcome::Lost {
        message: "runner daemon restarted".to_owned(),
    };
    let first = service
        .finish_origin_ended(
            &job,
            "env-runner",
            lost.clone(),
            Vec::new(),
            Vec::new(),
            RunnerTiming::default(),
            false,
            true,
        )
        .await;
    assert!(first.is_err(), "first ack fails transiently");
    assert_eq!(ack_calls.load(Ordering::SeqCst), 1);
    let stored = service.store.get("runner-lost-ack").await.unwrap().unwrap();
    assert_eq!(stored.state.status(), JobStatus::Ended);
    assert!(
        !stored.acknowledged,
        "runner-reported Lost must remain unacknowledged until runner acknowledges"
    );

    service
        .finalize_origin_post_end(&stored, "env-runner", lost, false, false)
        .await
        .unwrap();
    assert_eq!(
        ack_calls.load(Ordering::SeqCst),
        2,
        "retry must send jobs.ack to the runner"
    );
    let after = service.store.get("runner-lost-ack").await.unwrap().unwrap();
    assert!(after.acknowledged);
}
