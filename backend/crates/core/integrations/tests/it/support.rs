use std::path::PathBuf;
use std::time::Duration;

use minicode_harness::api::{OpenRequest, TextRunRequest, TurnConfig};
use minicode_kernel::{EnvMap, GuardConfig};
pub use minicode_testkit::pause;
pub use minicode_testkit::sandbox;
pub use minicode_testkit::support::{backend_root, scenarios_dir};

pub mod fake {
    pub use minicode_testkit::harness_helpers::stdin;
}

pub mod daemon {
    pub use minicode_testkit::support::wait_for_file;
}

pub fn fake_exe() -> PathBuf {
    minicode_testkit::support::example_bin("integrations-test-fake", "minicode-integrations")
}

pub fn guard() -> GuardConfig {
    minicode_testkit::support::guard_for("integrations-test-guard", "minicode-integrations")
}

pub fn native_place() -> Vec<&'static str> {
    use minicode_integrations::{antigravity, claude, codex, opencode, pi};
    let harnesses = [
        claude::harness(),
        codex::harness(),
        opencode::harness(),
        pi::harness(),
        antigravity::harness(),
    ];
    minicode_harness::binaries::native_place_variables(
        harnesses.iter().map(|harness| harness.descriptor()),
    )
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

    pub fn text_request(
        cwd: PathBuf,
        binary: PathBuf,
        env: EnvMap,
        prompt: &str,
        model: Option<&str>,
        timeout: Duration,
        state_dir: PathBuf,
    ) -> TextRunRequest {
        TextRunRequest {
            model: model.map(str::to_owned),
            ..minicode_testkit::support::text_request(
                cwd,
                binary,
                env,
                prompt,
                timeout,
                state_dir,
                super::guard(),
            )
        }
    }
}
