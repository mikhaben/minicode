use minicode_connection::minicode_protocol::AppId;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobOutcome, JobRole, JobStatus, JobStopBy,
};

use super::state::{
    JobDisplayState, LOG_VIEW_MAX_BYTES, LogBuffer, can_stop, classify_job, local_output_notice,
};

fn sample_job(status: JobStatus, role: JobRole) -> Job {
    Job {
        id: "job-1".to_owned(),
        seq: 1,
        role,
        app: AppId::MINICODE,
        machine_id: (role == JobRole::Origin).then(|| "env-remote".to_owned()),
        machine_name: (role == JobRole::Origin).then(|| "Other Mac".to_owned()),
        origin_env: None,
        session_id: Some("sess-1".to_owned()),
        project_id: Some("proj-1".to_owned()),
        cwd: "/tmp/repo".to_owned(),
        rel_dir: None,
        title: "cargo test".to_owned(),
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        commit_sha: Some("abcdef123456".to_owned()),
        status,
        queue_position: (status == JobStatus::Queued).then_some(2),
        outcome: None,
        owner: None,
        process: None,
        detached: false,
        stop_requested: None,
        log_bytes: 0,
        files_count: 0,
        files: vec![],
        created_at: 1,
        queued_at: Some(1),
        started_at: Some(2),
        ended_at: None,
        updated_at: 2,
    }
}

#[test]
fn every_job_display_state_classifies_accurately_and_offline_never_reads_finished() {
    let waiting = sample_job(JobStatus::Queued, JobRole::Local);
    assert_eq!(
        classify_job(&waiting, false),
        JobDisplayState::Waiting { position: Some(2) }
    );
    assert_eq!(classify_job(&waiting, false).label(), "Waiting #2");
    assert!(can_stop(&waiting));

    let sending = sample_job(JobStatus::Preparing, JobRole::Origin);
    assert_eq!(
        classify_job(&sending, false),
        JobDisplayState::SendingSource
    );

    let running = sample_job(JobStatus::Running, JobRole::Origin);
    assert_eq!(classify_job(&running, false), JobDisplayState::Running);

    let offline_running = classify_job(&running, true);
    assert_eq!(
        offline_running,
        JobDisplayState::MachineOffline {
            last_state: "running".to_owned()
        }
    );
    assert!(
        !offline_running.is_finished(),
        "an offline machine's running job must never read as finished"
    );

    let mut stop_pending = sample_job(JobStatus::Running, JobRole::Local);
    stop_pending.stop_requested = Some(JobStopBy::User);
    assert_eq!(
        classify_job(&stop_pending, false),
        JobDisplayState::StopPending
    );

    let mut passed = sample_job(JobStatus::Ended, JobRole::Local);
    passed.outcome = Some(JobOutcome::Exited { code: 0 });
    assert_eq!(classify_job(&passed, false), JobDisplayState::Passed);
    assert!(!can_stop(&passed));
    assert!(local_output_notice(&passed).is_some());

    let mut failed = sample_job(JobStatus::Ended, JobRole::Origin);
    failed.outcome = Some(JobOutcome::Exited { code: 101 });
    assert_eq!(
        classify_job(&failed, false),
        JobDisplayState::Failed { code: 101 }
    );
    assert!(local_output_notice(&failed).is_none());

    let mut stopped = sample_job(JobStatus::Ended, JobRole::Origin);
    stopped.outcome = Some(JobOutcome::Stopped {
        by: JobStopBy::Battery,
    });
    assert_eq!(
        classify_job(&stopped, false),
        JobDisplayState::Stopped {
            by: "battery".to_owned()
        }
    );

    let mut lost = sample_job(JobStatus::Ended, JobRole::Origin);
    lost.outcome = Some(JobOutcome::Lost {
        message: "runner vanished".to_owned(),
    });
    assert_eq!(
        classify_job(&lost, false),
        JobDisplayState::Lost {
            message: "runner vanished".to_owned()
        }
    );
}

#[test]
fn log_buffer_enforces_four_mib_byte_budget() {
    let mut buf = LogBuffer::default();
    let chunk = vec![b'a'; 1024 * 1024];
    let mut offset = 0_u64;
    for _ in 0..6 {
        buf.append_chunk(offset, 0, &chunk);
        offset += chunk.len() as u64;
    }
    assert_eq!(buf.bytes_len(), LOG_VIEW_MAX_BYTES);
    assert_eq!(buf.dropped_bytes(), (2 * 1024 * 1024) as u64);
    assert_eq!(buf.text().len(), LOG_VIEW_MAX_BYTES);
}

#[gpui::test]
fn jobs_view_renders_and_sends_stop_without_confirmation(cx: &mut gpui::TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.stop_job("synthetic-job-1".to_owned(), cx);
    });
    crate::settings::flow_tests::until(cx, "jobs.stop reaches wire", |_| {
        !fixture.calls("jobs.stop").is_empty()
    });
    assert_eq!(
        fixture.calls("jobs.stop")[0]["params"]["jobId"],
        "synthetic-job-1"
    );
}
