use std::path::PathBuf;

use minicode_kernel::GuardConfig;
pub use minicode_testkit::sandbox;
pub use minicode_testkit::support::{
    GONE_WITHIN, WAIT, alive, assert_tree_gone, gone_within, kill, parse_pids, wait_for_file,
};

pub fn guard_exe() -> PathBuf {
    minicode_testkit::support::example_bin("platform-test-guard", "minicode-platform")
}

pub fn fake_exe() -> PathBuf {
    minicode_testkit::support::example_bin("platform-test-fake", "minicode-platform")
}

pub fn guard() -> GuardConfig {
    minicode_testkit::support::guard_for("platform-test-guard", "minicode-platform")
}
