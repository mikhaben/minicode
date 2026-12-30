use minicode_jobs::JobResultNotice;
use minicode_protocol::AppId;
use minicode_protocol::jobs::{JobOutcome, JobStopBy};

use super::user_stop_body;

const USER_STOP: JobOutcome = JobOutcome::Stopped {
    by: JobStopBy::User,
};

fn body(outcome: &JobOutcome, duration_ms: Option<i64>) -> String {
    let notice = JobResultNotice {
        app: AppId::MINICODE,
        session_id: "sess",
        job_id: "job-1",
        title: "pnpm check",
        machine: Some("box"),
        outcome,
        commit: Some("abc123"),
        duration_ms,
        missing_files: &[],
        user_stopped: true,
    };
    user_stop_body(&notice, "box")
}

#[test]
fn a_user_stop_says_whether_the_job_had_started_and_what_became_of_it() {
    assert_eq!(
        body(&USER_STOP, None),
        "The user cancelled job `pnpm check` on box before it started."
    );
    assert_eq!(
        body(&USER_STOP, Some(12_900)),
        "The user stopped job `pnpm check` on box after 12s."
    );
    assert_eq!(
        body(
            &JobOutcome::Lost {
                message: "Minicode restarted".to_owned()
            },
            Some(12_900)
        ),
        "The user asked to stop job `pnpm check` on box. Its result was lost: Minicode restarted"
    );
}
