use std::path::PathBuf;

use minicode_harness::api::{OpenRequest, TurnConfig};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_protocol::HarnessId;
use minicode_runtime::settings::KnownIds;
pub use minicode_testkit::pause;
pub use minicode_testkit::support::{WAIT, scenarios_dir};

pub mod daemon {
    pub use minicode_testkit::support::{WAIT as DAEMON_WAIT, wait_for_file};
}

pub mod logs {
    pub use minicode_testkit::trace_capture::Captured;
}

pub fn fake_exe() -> PathBuf {
    minicode_testkit::support::example_bin("agents-test-fake", "minicode-agents")
}

pub fn guard_exe() -> PathBuf {
    minicode_testkit::support::example_bin("agents-test-guard", "minicode-agents")
}

pub fn guard() -> GuardConfig {
    minicode_testkit::support::guard_for("agents-test-guard", "minicode-agents")
}

pub fn known_ids() -> KnownIds {
    KnownIds {
        harnesses: ["claude", "codex", "opencode", "pi", "antigravity"]
            .into_iter()
            .map(HarnessId::new)
            .collect(),
    }
}

pub mod requests {
    use super::*;

    pub fn open_request(
        session_id: &str,
        cwd: PathBuf,
        binary: PathBuf,
        env: EnvMap,
        config: TurnConfig,
        state_dir: PathBuf,
    ) -> OpenRequest {
        minicode_testkit::support::open_request(
            session_id,
            cwd,
            binary,
            env,
            config,
            state_dir,
            super::guard(),
        )
    }
}
