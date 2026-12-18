use std::io::Read;
use std::process::Stdio;

use minicode_client::Endpoint;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
use tokio::process::{ChildStdin, ChildStdout};

use super::{assert_exit, json_line};
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, TestClient, wait_exit};
use crate::support::gone_within;

fn first_line(child_stdout: &mut std::process::ChildStdout) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.last() != Some(&b'\n') {
        let read = child_stdout.read(&mut byte).unwrap();
        assert_eq!(read, 1, "stdout ended after {line:?}");
        line.push(byte[0]);
    }
    String::from_utf8(line).unwrap()
}

#[tokio::test]
async fn bridge_prints_the_ready_line_then_carries_the_protocol() {
    let daemon = Daemon::new(DaemonOptions::default());
    let mut bridge = daemon
        .command()
        .args(["bridge", "--namespace", "dev", "--port", "0", "--data-dir"])
        .arg(daemon.data_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdout = bridge.stdout.take().unwrap();
    assert_eq!(first_line(&mut child_stdout), "minicode-bridge-ready:1\n");

    let pipe = tokio::io::join(
        ChildStdout::from_std(child_stdout).unwrap(),
        ChildStdin::from_std(bridge.stdin.take().unwrap()).unwrap(),
    );
    let client = TestClient::connect(
        Endpoint::Io(Box::new(pipe)),
        minicode_client::ClientOptions {
            id: "bridge-test".to_owned(),
            kind: minicode_protocol::ClientKind::Bridge,
            name: "bridge test".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(client.welcome().boot_id, daemon.endpoint().boot_id);
    client
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    drop(client);

    let status = tokio::task::spawn_blocking(move || wait_exit(&mut bridge, DAEMON_WAIT))
        .await
        .unwrap()
        .expect("the bridge outlived its stdin");
    assert!(status.success(), "{status}");

    let pid = daemon.endpoint().pid;
    assert_eq!(json_line(&daemon.cli(&["status"]))["running"], true);
    assert_exit(&daemon.cli(&["stop"]), 0);
    assert!(gone_within(pid, DAEMON_WAIT));
}

fn writer_once_read(
    path: &std::path::Path,
    bridge: &mut std::process::Child,
) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;

    let deadline = std::time::Instant::now() + DAEMON_WAIT;
    loop {
        if let Ok(file) = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(path)
        {
            return Some(file);
        }
        if bridge.try_wait().unwrap().is_some() {
            return None;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "nothing read {}",
            path.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[tokio::test]
async fn bridge_waits_for_a_daemon_that_is_still_starting() {
    const BEFORE_BIND: &str = "serve.before_bind";
    let daemon = Daemon::new(DaemonOptions {
        env: vec![("MINICODE_TEST_PAUSE".into(), BEFORE_BIND.into())],
    });
    let pause = daemon.sandbox().root().join("pause");
    let mut serve = daemon
        .cli_command(&["serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    crate::support::daemon::wait_for_file(&pause.join(format!("{BEFORE_BIND}.reached")));
    let endpoint = daemon.data("server/endpoint.json");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&endpoint)
        .status()
        .unwrap();
    assert!(made.success());
    let mut bridge = daemon
        .cli_command(&["bridge"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(writer_once_read(&endpoint, &mut bridge).expect("the bridge never read the endpoint"));
    let Some(held) = writer_once_read(&endpoint, &mut bridge) else {
        let output = bridge.wait_with_output().unwrap();
        let _ = serve.kill();
        let _ = serve.wait();
        panic!(
            "the bridge didn't wait for the starting daemon: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    std::fs::remove_file(&endpoint).unwrap();
    std::fs::write(pause.join(format!("{BEFORE_BIND}.release")), b"").unwrap();
    while daemon.endpoint_record().is_none() {
        assert!(serve.try_wait().unwrap().is_none(), "the daemon exited");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    drop(held);
    let mut child_stdout = bridge.stdout.take().unwrap();
    assert_eq!(first_line(&mut child_stdout), "minicode-bridge-ready:1\n");
    drop(bridge.stdin.take());
    let status = tokio::task::spawn_blocking(move || wait_exit(&mut bridge, DAEMON_WAIT))
        .await
        .unwrap()
        .expect("the bridge outlived its stdin");
    assert!(status.success(), "{status}");
    assert_exit(&daemon.cli(&["stop"]), 0);
    let _ = serve.wait();
}

#[tokio::test]
async fn a_bridge_on_a_stopped_data_folder_refuses_and_starts_nothing() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    assert_exit(&daemon.cli(&["stop", "--hold"]), 0);
    assert!(daemon.wait_exited().success());

    let bridge = daemon.cli(&["bridge"]);
    assert_exit(&bridge, 1);
    let typed: serde_json::Value = serde_json::from_str(
        super::stderr(&bridge)
            .lines()
            .next()
            .expect("a typed refusal"),
    )
    .unwrap();
    assert_eq!(typed["reason"], "stopped", "{typed}");
    assert!(
        !minicode_platform::fs::FileLock::is_held(&daemon.data("server/lock")).unwrap(),
        "the bridge started a daemon"
    );
    assert!(daemon.endpoint_record().is_none());
}
