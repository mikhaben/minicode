use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use minicode_harness::api::{OpenRequest, TextRunRequest, TurnConfig};
use minicode_kernel::{EnvMap, SessionId};
use tokio_util::sync::CancellationToken;

pub fn open_request(
    session_id: &str,
    cwd: PathBuf,
    binary: PathBuf,
    env: EnvMap,
    config: TurnConfig,
    state_dir: PathBuf,
) -> OpenRequest {
    OpenRequest {
        cwd,
        binary,
        env,
        config,
        instructions: None,
        objectives_delivered: None,
        account: None,
        grant: None,
        resume: None,
        fork_from: None,
        resume_empty: false,
        new_session_id: None,
        resume_required: false,
        restore: None,
        media: None,
        edits: None,
        user_hooks: false,
        disable_builtin_subagents: false,
        session_id: SessionId(session_id.to_owned()),
        terminate: CancellationToken::new(),
        guard: super::guard(),
        state_dir,
        reconnect_delay: None,
    }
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
        cwd,
        binary,
        env,
        prompt: prompt.to_owned(),
        model: model.map(str::to_owned),
        settings: BTreeMap::new(),
        thread: None,
        ephemeral: true,
        timeout,
        cancel: CancellationToken::new(),
        guard: super::guard(),
        state_dir,
        account: None,
    }
}
