use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicUsize;

use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::jobs::{JobOutcome, JobStartedParams};
use minicode_runtime::WorkFence;
use minicode_runtime::storage::{HomeVolume, Storage};

use super::super::tests::{
    FixedSessions, ScriptedBattery, ScriptedProcesses, cli_ctx, harness_with, submit_params,
};
use super::*;
use crate::runner::RunnerRuntime;

const JOB: &str = "logged";

struct Fixture {
    service: JobsService,
    dir: tempfile::TempDir,
    _fence: WorkFence,
}

async fn admitted_job() -> Fixture {
    let (dir, service, _settings, fence) = harness_with(
        ScriptedBattery::new(Ok(None)),
        Arc::new(AtomicUsize::new(0)),
        ScriptedProcesses::all_alive(),
        Arc::new(FixedSessions(HashMap::new())),
        1,
    )
    .await;
    let data = dir.path().to_path_buf();
    let login = Arc::new(LoginEnvironment::inherited_only(EnvMap::default()));
    let guard = GuardConfig {
        guard_exe: data.join("no-guard"),
        admission: None,
    };
    let git = GitRunner::with_user_umask(Arc::clone(&login), guard.clone(), 0o022).unwrap();
    let storage = Storage::new(
        "test-local".to_owned(),
        Arc::new(HomeVolume::new(data.clone())),
    );
    let mut service = (*service).clone();
    service.runtime = Some(RunnerRuntime::new(data, git, guard, login, storage));
    let submitted = service
        .submit(&cli_ctx(), submit_params(JOB))
        .await
        .unwrap();
    assert!(submitted.admitted);
    Fixture {
        service,
        dir,
        _fence: fence,
    }
}

impl Fixture {
    async fn start(&self) {
        self.service
            .started(
                &cli_ctx(),
                JobStartedParams {
                    app: None,
                    job_id: JOB.to_owned(),
                    pid: 4242,
                    started_at: "t-start".to_owned(),
                },
            )
            .await
            .unwrap();
    }

    fn append(
        &self,
        offset: u64,
        output: &str,
    ) -> impl Future<Output = Result<JobLogAppendResult, BackendError>> + Send + use<> {
        let service = self.service.clone();
        let params = JobLogAppendParams {
            app: None,
            job_id: JOB.to_owned(),
            offset,
            data_base64: BASE64.encode(output),
        };
        async move { service.append_log(&cli_ctx(), params).await }
    }

    async fn writer(&self) -> Arc<tokio::sync::Mutex<LogWriter>> {
        let mut live = self.service.live.lock().await;
        Arc::clone(live.log_writers.entry(JOB.to_owned()).or_default())
    }

    fn log_meta(&self) -> PathBuf {
        self.dir
            .path()
            .join("jobs/logs")
            .join(JOB)
            .join("meta.json")
    }

    async fn assert_refused(&self, offset: u64) {
        let refused = self.append(offset, "refused").await.unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("job_not_running"));
    }
}

struct HeldRead {
    path: PathBuf,
    stored: Vec<u8>,
    fifo: File,
}

fn replace_with_fifo(path: &Path) -> Vec<u8> {
    let stored = fs::read(path).unwrap();
    fs::remove_file(path).unwrap();
    let made = Command::new("/usr/bin/mkfifo").arg(path).status().unwrap();
    assert!(made.success());
    stored
}

impl HeldRead {
    async fn reached(path: PathBuf, stored: Vec<u8>) -> HeldRead {
        tokio::task::spawn_blocking(move || {
            let fifo = OpenOptions::new().write(true).open(&path).unwrap();
            HeldRead { path, stored, fifo }
        })
        .await
        .unwrap()
    }

    fn release(mut self) {
        let restored = self.path.with_extension("restored");
        fs::write(&restored, &self.stored).unwrap();
        fs::rename(&restored, &self.path).unwrap();
        self.fifo.write_all(&self.stored).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_ends_after_the_output_being_stored_and_takes_none_later() {
    let fixture = admitted_job().await;
    fixture.start().await;
    assert_eq!(fixture.append(0, "one ").await.unwrap().total_bytes, 4);

    let stored = replace_with_fifo(&fixture.log_meta());
    let appending = tokio::spawn(fixture.append(4, "two"));
    let held = HeldRead::reached(fixture.log_meta(), stored).await;
    let writer = fixture.writer().await;
    let service = fixture.service.clone();
    let finishing = tokio::spawn(async move {
        service
            .finish_job(JOB, JobOutcome::Exited { code: 0 })
            .await
    });
    while !finishing.is_finished() && Arc::strong_count(&writer) < 4 {
        tokio::task::yield_now().await;
    }
    assert!(
        !finishing.is_finished(),
        "the job ended while its output was still being stored"
    );

    held.release();
    assert_eq!(appending.await.unwrap().unwrap().total_bytes, 7);
    let (record, recorded) = finishing.await.unwrap().unwrap();
    assert!(recorded);
    assert_eq!(record.log_bytes, 7);

    fixture.assert_refused(7).await;
    let dir = fixture.service.job_log_dir(JOB).unwrap();
    assert_eq!(JobLog::open(dir).unwrap().total_bytes().unwrap(), 7);
    assert!(fixture.service.live.lock().await.log_writers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_early_append_leaves_the_job_with_one_writer() {
    let fixture = admitted_job().await;
    let writer = fixture.writer().await;
    fixture.assert_refused(0).await;
    fixture.start().await;

    let writing = writer.lock().await;
    let appending = tokio::spawn(fixture.append(0, "one"));
    while !appending.is_finished() && Arc::strong_count(&writer) < 3 {
        tokio::task::yield_now().await;
    }
    assert!(
        !appending.is_finished(),
        "two appends wrote the log at once"
    );
    drop(writing);
    assert_eq!(appending.await.unwrap().unwrap().total_bytes, 3);

    fixture
        .service
        .finish_job(JOB, JobOutcome::Exited { code: 0 })
        .await
        .unwrap();
    assert!(fixture.service.live.lock().await.log_writers.is_empty());
}
