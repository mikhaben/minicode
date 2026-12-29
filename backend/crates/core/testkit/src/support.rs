use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use minicode_harness::api::{OpenRequest, TextRunRequest, TurnConfig};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig, SessionId};
use tokio_util::sync::CancellationToken;

pub const WAIT: Duration = Duration::from_secs(10);
pub const GONE_WITHIN: Duration = Duration::from_secs(3);

const POLL: Duration = Duration::from_millis(20);

pub fn backend_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("backend workspace root")
}

pub fn scenarios_dir() -> PathBuf {
    backend_root().join("server/tests/scenarios")
}

pub fn example_bin(name: &str, package: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("current test executable");
    let mut dir = exe.parent().expect("test executable directory");
    if dir.file_name().is_some_and(|part| part == "deps") {
        dir = dir.parent().expect("target profile directory");
    }
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = dir.join("examples").join(file);
    assert!(
        path.is_file(),
        "missing helper example {} — run `cargo nextest run -p {package}` (without a target filter like `--test it` or `--lib`) so Cargo builds examples",
        path.display()
    );
    path
}

pub fn guard_for(example: &str, package: &str) -> GuardConfig {
    GuardConfig {
        guard_exe: example_bin(example, package),
        admission: None,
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

pub fn strict_agy_tools(home: &Path) {
    let settings = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&settings).expect("create strict antigravity settings dir");
    std::fs::write(
        settings.join("settings.json"),
        r#"{"toolPermission":"strict"}"#,
    )
    .expect("write strict antigravity settings");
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

pub fn wait_for_file(path: &Path) {
    wait_for_file_within(path, WAIT);
}

pub fn wait_for_file_within(path: &Path, within: Duration) {
    let deadline = Instant::now() + within;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} did not appear within {} s",
            path.display(),
            within.as_secs()
        );
        std::thread::sleep(POLL);
    }
}

pub async fn timed_out_tree<T: Send + 'static>(
    probe: impl Future<Output = T> + Send + 'static,
    pids: &Path,
) -> (T, u32, u32) {
    tokio::time::pause();
    let probing = tokio::spawn(probe);
    let written = pids.to_owned();
    tokio::task::spawn_blocking(move || {
        wait_for_file(&written);
        while !std::fs::read_to_string(&written)
            .expect("read probe pids")
            .ends_with('\n')
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    })
    .await
    .expect("join pid reader");
    let returned = probing.await.expect("join probe");
    let (tree, grandchild) = parse_pids(&std::fs::read_to_string(pids).expect("read pids file"));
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
        .map(|pid| pid.parse().expect("parse pid"))
        .collect();
    (pids[0], pids[1])
}

pub fn open_request(
    session_id: &str,
    cwd: PathBuf,
    binary: PathBuf,
    env: EnvMap,
    config: TurnConfig,
    state_dir: PathBuf,
    guard: GuardConfig,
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
        guard,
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
    guard: GuardConfig,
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
        guard,
        state_dir,
        account: None,
    }
}
