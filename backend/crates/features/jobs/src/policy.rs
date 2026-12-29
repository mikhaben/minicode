use std::time::Duration;

pub const REMOTE_DISK_MIN_FREE_BYTES: u64 = 25 * 1024 * 1024 * 1024;
pub const REMOTE_DEFAULT_SLOTS: u32 = 1;
pub const JOB_BUNDLE_BYTES: u64 = 1024 * 1024 * 1024;
pub const UPLOAD_CHUNK_BYTES: usize = 1024 * 1024;
pub const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const MIRROR_KEEP_COMMITS: usize = 20;
pub const SOURCE_HAVE_LIMIT: usize = 200;
pub const LOG_SEGMENT_BYTES: u64 = 32 * 1024 * 1024;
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
