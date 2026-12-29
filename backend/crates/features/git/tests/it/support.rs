use minicode_kernel::GuardConfig;
pub use minicode_testkit::pause;
pub use minicode_testkit::support::{WAIT, reason, refusal};

pub mod logs {
    pub use minicode_testkit::trace_capture::Captured;
}

pub fn guard() -> GuardConfig {
    minicode_testkit::support::guard_for("git-test-guard", "minicode-git")
}
