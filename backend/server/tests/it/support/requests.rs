use std::path::PathBuf;
use std::time::Duration;

use minicode_harness::api::{OpenRequest, TextRunRequest, TurnConfig};
use minicode_kernel::EnvMap;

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
