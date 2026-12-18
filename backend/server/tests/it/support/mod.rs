pub mod catalogs;
pub mod daemon;
pub mod fake;
pub mod golden;
pub mod logs;
pub mod pause;
pub mod provider;
pub mod requests;
pub mod sandbox;
pub mod schema;
pub mod service;
pub mod test_module;

use std::path::Path;
use std::time::{Duration, Instant};

use minicode_client::CallError;
use minicode_kernel::GuardConfig;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::history::SessionFolder;
use minicode_protocol::sessions::{Block, HostProject, HostSession};
use minicode_protocol::{ClientKind, EDITOR_PREFLIGHT_FEATURE, HarnessId, SSH_PROMPT_FEATURE};
use minicode_runtime::settings::KnownIds;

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

pub fn umask_022() {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
}

pub fn refusal(error: impl Into<BackendError>) -> (ErrorCode, Option<String>) {
    let error: BackendError = error.into();
    (error.code, error.reason)
}

pub fn reason(code: ErrorCode, reason: &str) -> (ErrorCode, Option<String>) {
    (code, Some(reason.to_owned()))
}

pub const HOST: &str = env!("CARGO_BIN_EXE_minicode-host");
pub const FAKE: &str = env!("CARGO_BIN_EXE_fake-harness");

pub fn strict_agy_tools(home: &Path) {
    let settings = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"toolPermission":"strict"}"#,
    )
    .unwrap();
}

pub fn guard() -> GuardConfig {
    GuardConfig {
        guard_exe: HOST.into(),
        admission: None,
    }
}

pub const GONE_WITHIN: Duration = Duration::from_secs(3);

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

pub fn alive(pid: u32) -> bool {
    minicode_platform::process::started_at(pid).is_some()
}

pub fn gone_within(pid: u32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if !alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn kill(pids: &[u32]) {
    let live: Vec<String> = pids
        .iter()
        .filter(|pid| alive(**pid))
        .map(u32::to_string)
        .collect();
    if !live.is_empty() {
        let _ = std::process::Command::new("/bin/kill")
            .arg("-KILL")
            .args(live)
            .status();
    }
}

pub async fn timed_out_tree<T: Send + 'static>(
    probe: impl Future<Output = T> + Send + 'static,
    pids: &std::path::Path,
) -> (T, u32, u32) {
    tokio::time::pause();
    let probing = tokio::spawn(probe);
    let written = pids.to_owned();
    tokio::task::spawn_blocking(move || {
        daemon::wait_for_file(&written);
        while !std::fs::read_to_string(&written).unwrap().ends_with('\n') {
            std::thread::sleep(Duration::from_millis(10));
        }
    })
    .await
    .unwrap();
    let returned = probing.await.unwrap();
    let (tree, grandchild) = parse_pids(&std::fs::read_to_string(pids).unwrap());
    (returned, tree, grandchild)
}

#[track_caller]
pub fn assert_tree_gone(tree: u32, grandchild: u32) {
    let gone = gone_within(tree, GONE_WITHIN) && gone_within(grandchild, GONE_WITHIN);
    kill(&[tree, grandchild]);
    assert!(gone, "the probe's tree outlived it");
}

pub fn parse_pids(line: &str) -> (u32, u32) {
    let pids: Vec<u32> = line
        .trim()
        .strip_prefix("pids ")
        .unwrap_or_else(|| panic!("expected a pids line, got {line:?}"))
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    (pids[0], pids[1])
}
