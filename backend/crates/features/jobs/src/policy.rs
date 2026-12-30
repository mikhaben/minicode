use std::time::Duration;

use minicode_protocol::jobs::JobOutcome;

pub const REMOTE_DISK_MIN_FREE_BYTES: u64 = 25 * 1024 * 1024 * 1024;
pub const REMOTE_DEFAULT_SLOTS: u32 = 1;
pub const JOB_BUNDLE_BYTES: u64 = 1024 * 1024 * 1024;
pub const UPLOAD_CHUNK_BYTES: usize = 1024 * 1024;
pub const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const MIRROR_KEEP_COMMITS: usize = 20;
pub const SOURCE_HAVE_LIMIT: usize = 200;
pub const LOG_SEGMENT_BYTES: u64 = 32 * 1024 * 1024;
pub const LOG_APPEND_BYTES: usize = 256 * 1024;
pub const LOG_TAIL_CAP_BYTES: usize = 16 * 1024;
pub const JOB_FILES_BYTES: u64 = 256 * 1024 * 1024;
pub const JOB_FILES_COUNT: usize = 20_000;
pub const CLI_VANISH_STOP_GRACE: Duration = Duration::from_secs(60);

pub fn cli_vanish_stop_grace() -> Duration {
    if minicode_kernel::testing::test_mode()
        && let Ok(raw) = std::env::var("MINICODE_TEST_CLI_VANISH_MS")
        && let Ok(ms) = raw.parse::<u64>()
    {
        return Duration::from_millis(ms);
    }
    CLI_VANISH_STOP_GRACE
}
pub const RUNNER_REAP_GRACE: Duration = Duration::from_secs(10);
pub const REMOTE_FILE_CHUNK_BYTES: usize = 512 * 1024;
pub const MAX_REPORTED_FILE_WARNINGS: usize = 20;
pub const DEVICE_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const DEVICE_SCREENSHOT_REFRESH_MS: u64 = 2_000;
pub const DEVICE_ACTION_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEVICE_LAUNCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const DEVICE_LAUNCH_TOOL_TIMEOUT: Duration =
    DEVICE_LAUNCH_TIMEOUT.saturating_sub(Duration::from_secs(15));
pub const DEVICE_MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;
pub const DEVICE_MAX_TREE_BYTES: usize = 2 * 1024 * 1024;
pub const DEVICE_MAX_TYPE_CHARS: usize = 4_096;
pub const DEVICE_MAX_PRESS_HOLD_MS: u64 = 30_000;
pub const DEVICE_MAX_SWIPE_DURATION_MS: u64 = 10_000;

pub fn device_idle_timeout() -> Duration {
    if minicode_kernel::testing::test_mode()
        && let Ok(raw) = std::env::var("MINICODE_TEST_DEVICE_IDLE_MS")
        && let Ok(ms) = raw.parse::<u64>()
    {
        return Duration::from_millis(ms);
    }
    DEVICE_IDLE_TIMEOUT
}

pub fn device_action_timeout() -> Duration {
    if minicode_kernel::testing::test_mode()
        && let Ok(raw) = std::env::var("MINICODE_TEST_DEVICE_ACTION_MS")
        && let Ok(ms) = raw.parse::<u64>()
    {
        return Duration::from_millis(ms);
    }
    DEVICE_ACTION_TIMEOUT
}

pub(crate) fn failed_on_its_machine(outcome: &JobOutcome) -> bool {
    match outcome {
        JobOutcome::Exited { code } => *code != 0,
        JobOutcome::Signaled { .. } | JobOutcome::NotStarted { .. } => true,
        JobOutcome::Stopped { .. } | JobOutcome::Lost { .. } | JobOutcome::Unknown => false,
    }
}

pub fn cap_file_warnings(warnings: &[String]) -> Vec<String> {
    if warnings.len() <= MAX_REPORTED_FILE_WARNINGS {
        return warnings.to_vec();
    }
    if warnings.len() == MAX_REPORTED_FILE_WARNINGS + 1
        && warnings
            .last()
            .is_some_and(|tail| is_more_summary_line(tail))
    {
        return warnings.to_vec();
    }
    let mut out: Vec<String> = warnings
        .iter()
        .take(MAX_REPORTED_FILE_WARNINGS)
        .cloned()
        .collect();
    out.push(format!(
        "and {} more",
        warnings.len() - MAX_REPORTED_FILE_WARNINGS
    ));
    out
}

fn is_more_summary_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("and ") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(" more") else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_file_warnings_limits_to_twenty_and_summarizes_rest() {
        let many: Vec<String> = (1..=25).map(|i| format!("file-{i}: missing")).collect();
        let capped = cap_file_warnings(&many);
        assert_eq!(capped.len(), MAX_REPORTED_FILE_WARNINGS + 1);
        assert_eq!(capped[0], "file-1: missing");
        assert_eq!(capped[19], "file-20: missing");
        assert_eq!(capped[20], "and 5 more");
        assert_eq!(cap_file_warnings(&capped), capped);

        let exact: Vec<String> = (1..=20).map(|i| format!("file-{i}: missing")).collect();
        assert_eq!(cap_file_warnings(&exact), exact);
    }
}
