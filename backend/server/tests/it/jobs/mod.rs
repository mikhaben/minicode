mod devices;
mod devices_hardening;
mod hardening;
mod output;
mod reconnect;
mod recovery;
mod reliability;
mod remote;
mod run;
mod stop_notice;
pub(crate) mod two_daemon;
mod two_daemon_faults;

use minicode_client::Step;
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowEvent, JobFollowParams, JobGetParams, JobOutcome, JobStartedParams,
    JobStatus, JobSubmitParams, JobsFinished, JobsFollowTopic, JobsGet, JobsStarted, JobsSubmit,
    ProcessRef,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use crate::support::daemon::{Daemon, DaemonOptions};

fn owner() -> ProcessRef {
    ProcessRef {
        pid: std::process::id(),
        started_at: minicode_platform::process::started_at(std::process::id())
            .unwrap_or_else(|| "self".to_owned()),
    }
}

fn submit(id: &str, cwd: &str, locks: Vec<String>) -> JobSubmitParams {
    JobSubmitParams {
        app: None,
        job_id: id.to_owned(),
        cwd: cwd.to_owned(),
        title: format!("test {id}"),
        locks,
        timeout_ms: None,
        max_wait_ms: None,
        owner: owner(),
        on: None,
        remote: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_submissions_on_one_slot_admit_in_order_and_second_admits_after_first_finishes() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    let first = client
        .call::<JobsSubmit>(submit("job-first", &cwd, vec![]))
        .await
        .unwrap();
    assert!(first.admitted);
    assert_eq!(first.job.status, JobStatus::Starting);

    let second = client
        .call::<JobsSubmit>(submit("job-second", &cwd, vec![]))
        .await
        .unwrap();
    assert!(!second.admitted);
    assert_eq!(second.job.status, JobStatus::Queued);
    assert_eq!(second.position, Some(1));

    let mut follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: "job-second".to_owned(),
        })
        .await
        .unwrap();
    let snap = follow.next().await;
    assert!(matches!(
        snap,
        Step::Snapshot {
            data: JobFollowEvent::Queued { position: 1, .. },
            ..
        }
    ));

    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "job-first".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
    let finished = client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "job-first".to_owned(),
            outcome: JobOutcome::Exited { code: 0 },
        })
        .await
        .unwrap();
    assert!(finished.recorded);

    let repeat = client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "job-first".to_owned(),
            outcome: JobOutcome::Exited { code: 9 },
        })
        .await
        .unwrap();
    assert!(!repeat.recorded);

    let admitted = follow.next().await;
    assert!(matches!(
        admitted,
        Step::Event {
            data: JobFollowEvent::Admitted,
            ..
        }
    ));

    let first_row = client
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: "job-first".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(first_row.job.outcome, Some(JobOutcome::Exited { code: 0 }));
}
