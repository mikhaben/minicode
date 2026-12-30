use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::jobs::{
    JobFinishedParams, JobOutcome, JobRole, JobStartedParams, JobStatus, JobStopBy, JobStopParams,
};
use minicode_runtime::{CallContext, WorkFence};
use tokio::sync::{Mutex, mpsc};

use crate::ports::{JobResultNotice, ResultDelivery, SessionAccessInfo};
use crate::service::JobsService;
use crate::service::tests::{
    FixedSessions, ScriptedBattery, ScriptedProcesses, agent_ctx, cli_ctx, harness_with,
    submit_params,
};
use crate::store::{JobRecord, JobState, NewJob};

const TOKEN: &str = "tok";
const SESSION: &str = "sess";
const OWNER_PID: u32 = 99;

#[derive(Debug, PartialEq, Eq)]
struct Sent {
    session_id: String,
    job_id: String,
    title: String,
    machine: Option<String>,
    outcome: JobOutcome,
    started: bool,
    user_stopped: bool,
}

struct ScriptedDelivery {
    sent: mpsc::UnboundedSender<Sent>,
    failures: Mutex<usize>,
}

impl ResultDelivery for ScriptedDelivery {
    fn job_ended<'a>(
        &'a self,
        notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        async move {
            let mut failures = self.failures.lock().await;
            if *failures > 0 {
                *failures -= 1;
                return Err(BackendError::new(ErrorCode::Unavailable, "sessions busy"));
            }
            self.sent
                .send(Sent {
                    session_id: notice.session_id.to_owned(),
                    job_id: notice.job_id.to_owned(),
                    title: notice.title.to_owned(),
                    machine: notice.machine.map(str::to_owned),
                    outcome: notice.outcome.clone(),
                    started: notice.duration_ms.is_some(),
                    user_stopped: notice.user_stopped,
                })
                .unwrap();
            Ok(())
        }
        .boxed()
    }
}

struct Fixture {
    service: JobsService,
    sent: mpsc::UnboundedReceiver<Sent>,
    processes: Arc<ScriptedProcesses>,
    agent: CallContext,
    user: CallContext,
    _dir: tempfile::TempDir,
    _fence: WorkFence,
}

async fn fixture(failures: usize) -> Fixture {
    let processes = ScriptedProcesses::all_alive();
    let sessions = HashMap::from([(
        TOKEN.to_owned(),
        SessionAccessInfo {
            session_id: SESSION.to_owned(),
            app: AppId::MINICODE,
        },
    )]);
    let (dir, service, _settings, fence) = harness_with(
        ScriptedBattery::new(Ok(None)),
        Arc::new(AtomicUsize::new(0)),
        Arc::clone(&processes),
        Arc::new(FixedSessions(sessions)),
        1,
    )
    .await;
    let (tx, sent) = mpsc::unbounded_channel();
    let mut service = (*service).clone();
    service.ports.delivery = Arc::new(ScriptedDelivery {
        sent: tx,
        failures: Mutex::new(failures),
    });
    Fixture {
        service,
        sent,
        processes,
        agent: agent_ctx(TOKEN),
        user: cli_ctx(),
        _dir: dir,
        _fence: fence,
    }
}

impl Fixture {
    async fn submit(&self, ctx: &CallContext, id: &str) -> bool {
        self.service
            .submit(ctx, submit_params(id))
            .await
            .unwrap()
            .admitted
    }

    async fn start(&self, id: &str) {
        self.service
            .started(
                &self.agent,
                JobStartedParams {
                    app: None,
                    job_id: id.to_owned(),
                    pid: 4242,
                    started_at: "t-start".to_owned(),
                },
            )
            .await
            .unwrap();
    }

    async fn stop(&self, ctx: &CallContext, id: &str) {
        self.service
            .stop(
                ctx,
                JobStopParams {
                    app: None,
                    job_id: id.to_owned(),
                    by: None,
                },
            )
            .await
            .unwrap();
    }

    async fn finish(&self, id: &str, outcome: JobOutcome) {
        self.service
            .finished(
                &self.agent,
                JobFinishedParams {
                    app: None,
                    job_id: id.to_owned(),
                    outcome,
                },
            )
            .await
            .unwrap();
    }

    async fn record(&self, id: &str) -> JobRecord {
        self.service.store.get(id).await.unwrap().unwrap()
    }
}

fn user_stop() -> JobOutcome {
    JobOutcome::Stopped {
        by: JobStopBy::User,
    }
}

fn stopped(id: &str, started: bool) -> Sent {
    Sent {
        session_id: SESSION.to_owned(),
        job_id: id.to_owned(),
        title: "cargo test".to_owned(),
        machine: None,
        outcome: user_stop(),
        started,
        user_stopped: true,
    }
}

#[tokio::test]
async fn a_queued_job_the_user_cancels_is_reported_once_however_often_it_is_stopped() {
    let mut f = fixture(0).await;
    assert!(f.submit(&f.agent, "holder").await);
    assert!(!f.submit(&f.agent, "waiting").await);

    f.stop(&f.user, "waiting").await;
    f.stop(&f.user, "waiting").await;
    assert_eq!(f.sent.recv().await.unwrap(), stopped("waiting", false));

    f.start("holder").await;
    f.stop(&f.user, "holder").await;
    f.finish("holder", user_stop()).await;
    f.finish("holder", user_stop()).await;
    assert_eq!(f.sent.recv().await.unwrap(), stopped("holder", true));
    assert!(f.sent.try_recv().is_err());
}

#[tokio::test]
async fn stops_the_user_did_not_make_and_jobs_without_a_session_owe_no_notice() {
    let f = fixture(0).await;
    assert!(f.submit(&f.agent, "holder").await);
    assert!(!f.submit(&f.agent, "agent-stop").await);
    assert!(!f.submit(&f.user, "terminal").await);

    f.stop(&f.agent, "agent-stop").await;
    f.stop(&f.user, "terminal").await;

    for id in ["agent-stop", "terminal"] {
        let record = f.record(id).await;
        assert_eq!(record.state.status(), JobStatus::Ended);
        assert!(record.delivered, "{id} must not owe a notice");
    }
}

#[tokio::test]
async fn a_command_that_finished_before_the_stop_reached_it_owes_no_notice() {
    let f = fixture(0).await;
    assert!(f.submit(&f.agent, "quick").await);
    f.start("quick").await;
    f.stop(&f.user, "quick").await;
    f.finish("quick", JobOutcome::Exited { code: 0 }).await;

    let record = f.record("quick").await;
    assert_eq!(record.stop_requested, Some(JobStopBy::User));
    assert_eq!(
        record.state.outcome(),
        Some(&JobOutcome::Exited { code: 0 })
    );
    assert!(record.delivered);
}

#[tokio::test]
async fn a_cancel_that_races_the_start_is_the_users_even_when_the_cli_dies() {
    let mut f = fixture(0).await;
    assert!(f.submit(&f.agent, "starting").await);
    f.stop(&f.user, "starting").await;
    assert_eq!(
        f.record("starting").await.state.status(),
        JobStatus::Starting
    );

    f.processes.set_alive(OWNER_PID, false);
    f.service.sweep().await.unwrap();

    assert_eq!(f.sent.recv().await.unwrap(), stopped("starting", false));
}

#[tokio::test(start_paused = true)]
async fn a_failed_delivery_is_retried_and_then_settled() {
    let mut f = fixture(2).await;
    assert!(f.submit(&f.agent, "holder").await);
    assert!(!f.submit(&f.agent, "waiting").await);
    f.stop(&f.user, "waiting").await;

    assert_eq!(f.sent.recv().await.unwrap(), stopped("waiting", false));
    assert!(f.sent.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn a_notice_owed_when_the_daemon_stopped_is_sent_on_the_next_start() {
    let mut f = fixture(0).await;
    assert!(f.submit(&f.agent, "running").await);
    f.start("running").await;
    let now = f.service.clock.now_ms();
    let (record, recorded, _) = f
        .service
        .store
        .mark_ended("running", user_stop(), now)
        .await
        .unwrap();
    assert!(recorded && !record.delivered);
    assert!(f.sent.try_recv().is_err());

    f.service.initialize().await.unwrap();
    assert_eq!(f.sent.recv().await.unwrap(), stopped("running", true));
}

#[tokio::test]
async fn an_attached_remote_job_owes_a_notice_only_for_the_users_stop() {
    let f = fixture(0).await;
    let now = f.service.clock.now_ms();
    for (id, outcome, owed) in [
        ("remote-user", user_stop(), true),
        (
            "remote-timeout",
            JobOutcome::Stopped {
                by: JobStopBy::Timeout,
            },
            false,
        ),
        ("remote-exit", JobOutcome::Exited { code: 1 }, false),
    ] {
        insert_attached_origin(&f.service, id, now).await;
        let (record, _, _) = f
            .service
            .store
            .mirror_origin_state(
                id,
                JobStatus::Ended,
                None,
                Some(outcome),
                None,
                None,
                None,
                None,
                None,
                Some(now),
                false,
                now,
            )
            .await
            .unwrap();
        assert_eq!(!record.delivered, owed, "{id}");
    }
}

async fn insert_attached_origin(service: &JobsService, id: &str, now: i64) {
    service
        .store
        .insert_or_match(NewJob {
            id: id.to_owned(),
            role: JobRole::Origin,
            app: AppId::MINICODE,
            machine_id: Some("env-runner".to_owned()),
            machine_name: Some("box".to_owned()),
            origin_env: Some("env-origin".to_owned()),
            session_id: Some(SESSION.to_owned()),
            project_id: None,
            cwd: "/tmp/repo".to_owned(),
            rel_dir: None,
            title: id.to_owned(),
            command: None,
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            commit_sha: None,
            base_commit: None,
            initial_state: JobState::Running {
                queued_at: now,
                started_at: now,
                process: None,
            },
            owner: None,
            transfer_manifest: None,
            detached: false,
            acknowledged: false,
            delivered: true,
            request_fingerprint: id.to_owned(),
            created_at: now,
        })
        .await
        .unwrap();
}
