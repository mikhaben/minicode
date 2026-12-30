pub mod catalogs;
pub mod daemon;
pub mod fake;
pub mod golden;
pub mod logs;
pub use minicode_testkit::pause;
pub mod provider;
pub mod requests;
pub use minicode_testkit::sandbox;
pub mod schema;
pub mod service;
pub mod test_module;

use std::path::Path;

use minicode_client::CallError;
use minicode_kernel::GuardConfig;
use minicode_kernel::error::BackendError;
use minicode_protocol::history::SessionFolder;
use minicode_protocol::sessions::{Block, HostProject, HostSession};
use minicode_protocol::{ClientKind, EDITOR_PREFLIGHT_FEATURE, HarnessId, SSH_PROMPT_FEATURE};
use minicode_runtime::settings::KnownIds;

pub use minicode_testkit::support::{
    GONE_WITHIN, alive, assert_tree_gone, gone_within, kill, parse_pids, reason, refusal,
    strict_agy_tools, timed_out_tree, umask_022,
};

pub fn duties(kind: ClientKind) -> Vec<String> {
    let duties: &[&str] = match kind {
        ClientKind::Desktop | ClientKind::Web => &[EDITOR_PREFLIGHT_FEATURE, SSH_PROMPT_FEATURE],
        ClientKind::Bridge => &[EDITOR_PREFLIGHT_FEATURE],
        _ => &[],
    };
    duties.iter().map(|duty| (*duty).to_owned()).collect()
}

pub fn alias_root(root: &Path, recorder: &golden::Recorder) {
    recorder.alias(&root.display().to_string(), "<root>");
    let real = root.canonicalize().unwrap();
    recorder.alias(&real.display().to_string(), "<root>");
}

pub fn server_error(result: Result<impl std::fmt::Debug, CallError>) -> BackendError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a server error, got {other:?}"),
    }
}

pub fn pending_approval(value: &HostSession) -> Option<String> {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Tool(tool) => tool
                .approval
                .as_ref()
                .filter(|approval| approval.decided.is_none())
                .map(|approval| approval.request_id.0.clone()),
            Block::Approval(approval) if approval.decided.is_none() => {
                Some(approval.request_id.0.clone())
            }
            _ => None,
        })
}

pub fn folder(id: &str, project: &HostProject, sort: i64, members: &[&str]) -> SessionFolder {
    SessionFolder {
        id: id.to_owned(),
        project_id: project.id.clone(),
        name: id.to_owned(),
        collapsed: false,
        sort,
        color_index: None,
        custom_color: None,
        session_ids: members.iter().map(|member| (*member).to_owned()).collect(),
    }
}

pub const HOST: &str = env!("CARGO_BIN_EXE_minicode-host");
pub const FAKE: &str = env!("CARGO_BIN_EXE_fake-harness");

pub fn guard() -> GuardConfig {
    GuardConfig {
        guard_exe: HOST.into(),
        admission: None,
    }
}

pub fn known_ids() -> KnownIds {
    KnownIds {
        harnesses: ["claude", "codex", "opencode", "pi", "antigravity"]
            .into_iter()
            .map(HarnessId::new)
            .collect(),
    }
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
