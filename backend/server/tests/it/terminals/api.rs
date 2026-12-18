use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::mpsc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

use super::{FEATURES, Shell, attach, create};
use crate::support::daemon::{DAEMON_WAIT, Daemon, wait_exit};

fn output_until(lines: &mpsc::Receiver<Value>, text: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    while !output.windows(text.len()).any(|window| window == text) {
        let line = lines
            .recv_timeout(DAEMON_WAIT)
            .expect("api sub printed the output within the wait");
        if let Some(bytes) = line["bytes"].as_str()
            && line.get("offset").is_some()
        {
            output.extend(STANDARD.decode(bytes).unwrap());
        }
    }
    output
}

#[tokio::test(flavor = "multi_thread")]
async fn api_sub_types_stdin_into_the_terminal_and_prints_on_after_its_end() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let params = json!({ "terminalId": terminal }).to_string();
    let mut sub = daemon
        .cli_command(&["api", "sub", "terminal", &params, "--input-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = sub.stdout.take().unwrap();
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            if sender
                .send(serde_json::from_str::<Value>(&line).unwrap())
                .is_err()
            {
                return;
            }
        }
    });
    let snapshot = lines.recv_timeout(DAEMON_WAIT).unwrap();
    assert_eq!(snapshot["t"], "snap");

    let mut stdin = sub.stdin.take().unwrap();
    stdin.write_all(b"echo one\necho two\n").unwrap();
    stdin.flush().unwrap();
    assert_eq!(output_until(&lines, b"two\n"), b"one\ntwo\n");
    drop(stdin);

    let (_, _, watcher) = attach(&control, &terminal, None).await;
    watcher.input(b"echo after\nexit 4\n", false).await.unwrap();
    assert_eq!(output_until(&lines, b"after\n"), b"after\n");
    loop {
        let line = lines.recv_timeout(DAEMON_WAIT).unwrap();
        if line["t"] == "evt" {
            assert_eq!(line["data"]["exit"]["code"], 4);
            break;
        }
    }

    kill_process(Pid::from_child(&sub), Signal::INT).unwrap();
    let status = wait_exit(&mut sub, DAEMON_WAIT).expect("api sub ends on SIGINT");
    assert!(status.success(), "{status}");
}

fn idle_sub(daemon: &Daemon, params: &str) -> std::process::Child {
    daemon
        .cli_command(&["api", "sub", "terminal", params, "--input-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn stderr_of(child: &mut std::process::Child) -> String {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut text).unwrap();
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn api_sub_with_an_open_silent_stdin_still_ends() {
    let shell = Shell::new();
    let mut daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    let params = json!({ "terminalId": terminal }).to_string();

    let mut interrupted = idle_sub(&daemon, &params);
    let mut stdout = BufReader::new(interrupted.stdout.take().unwrap());
    let mut snapshot = String::new();
    stdout.read_line(&mut snapshot).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&snapshot).unwrap()["t"],
        "snap"
    );
    kill_process(Pid::from_child(&interrupted), Signal::INT).unwrap();
    let status = wait_exit(&mut interrupted, DAEMON_WAIT).expect("api sub ends on SIGINT");
    assert!(status.success(), "{status}");

    let mut refused = idle_sub(&daemon, &json!({ "terminalId": "missing" }).to_string());
    let status = wait_exit(&mut refused, DAEMON_WAIT).expect("api sub ends with its subscription");
    assert_eq!(status.code(), Some(1));
    let end: Value = serde_json::from_str(stderr_of(&mut refused).trim()).unwrap();
    assert_eq!(
        end,
        json!({
            "reason": "not_found",
            "error": {
                "code": "not_found",
                "message": "no terminal missing",
                "retryable": false,
                "uncertain": false,
            },
        })
    );

    drop(control);
    daemon.stop();
    let mut unreachable = idle_sub(&daemon, &params);
    let status = wait_exit(&mut unreachable, DAEMON_WAIT).expect("api sub ends without a daemon");
    assert_eq!(status.code(), Some(69));
    assert!(stderr_of(&mut unreachable).contains("not running"));
}

#[tokio::test(flavor = "multi_thread")]
async fn api_sub_fails_when_stdin_cannot_be_read() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    let params = json!({ "terminalId": terminal }).to_string();
    let folder = std::fs::File::open(daemon.sandbox().home()).unwrap();
    let mut sub = daemon
        .cli_command(&["api", "sub", "terminal", &params, "--input-stdin"])
        .stdin(Stdio::from(folder))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let status = wait_exit(&mut sub, DAEMON_WAIT).expect("api sub ends on the read error");
    assert_eq!(status.code(), Some(1));
    let stderr = stderr_of(&mut sub);
    assert!(stderr.contains("cannot read stdin"), "{stderr}");
}
