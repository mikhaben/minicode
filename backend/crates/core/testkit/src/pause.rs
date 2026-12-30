use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::sandbox::Sandbox;
use crate::support::WAIT;

pub fn run_alone(module: &str, probe: &str, test: &str, points: &str) {
    run_alone_with(module, probe, test, &[("MINICODE_TEST_PAUSE", points)]);
}

pub fn run_alone_with(module: &str, probe: &str, test: &str, env: &[(&str, &str)]) {
    let sandbox = Sandbox::new();
    let (_, module) = module
        .split_once("::")
        .expect("module path with crate prefix");
    let output = sandbox
        .command(std::env::current_exe().expect("current test executable"))
        .args([&format!("{module}::{test}"), "--exact", "--test-threads=1"])
        .env(probe, "1")
        .envs(env.iter().copied())
        .output()
        .expect("run child test process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test} failed in its child process\n{stdout}\n{stderr}"
    );
}

pub fn pause_file(point: &str, kind: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").expect("MINICODE_TEST_ROOT"));
    root.join("pause").join(format!("{point}.{kind}"))
}

pub async fn wait_for(path: &Path, present: bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while path.exists() != present {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} never {}",
            path.display(),
            if present { "appeared" } else { "went" }
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn reached(point: &str) {
    wait_for(&pause_file(point, "reached"), true).await;
}

pub fn release(point: &str) {
    std::fs::write(pause_file(point, "release"), b"").expect("write pause release file");
}

pub async fn release_each(point: &str) {
    release(point);
    wait_for(&pause_file(point, "release"), false).await;
}
