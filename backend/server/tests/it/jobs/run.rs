use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use crate::support::HOST;
use crate::support::daemon::{Daemon, DaemonOptions};

fn link_cli(dir: &Path) -> PathBuf {
    let cli = dir.join("minicode-cli");
    if !cli.exists() {
        std::os::unix::fs::symlink(HOST, &cli).unwrap();
    }
    cli
}

fn cli_cmd(daemon: &Daemon, cli: &Path) -> Command {
    let mut cmd = Command::new(cli);
    cmd.env("HOME", daemon.sandbox().home())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev");
    cmd
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_run_covers_exit_codes_missing_program_timeout_nested_and_detach_refusal() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let cli = link_cli(daemon.sandbox().root());
    let data_dir = daemon.data_dir();

    let ok = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_eq!(ok.status.code(), Some(0));

    let code3 = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            "exit 3",
        ])
        .output()
        .unwrap();
    assert_eq!(code3.status.code(), Some(3));

    let missing = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/nonexistent/minicode-missing-program",
        ])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(127));

    let non_exec = daemon.sandbox().root().join("not-exec.sh");
    std::fs::write(&non_exec, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
    let denied = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            &non_exec.display().to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(126));

    let timed_out = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--timeout",
            "1s",
            "--",
            "/bin/sh",
            "-c",
            "sleep 30",
        ])
        .output()
        .unwrap();
    assert_eq!(timed_out.status.code(), Some(124));

    let nested_ok = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            cli.to_str().unwrap(),
            "jobs",
            "run",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_eq!(nested_ok.status.code(), Some(0));

    let nested_lock = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            cli.to_str().unwrap(),
            "jobs",
            "run",
            "--lock",
            "inner",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(nested_lock.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&nested_lock.stderr).contains("nested_lock"),
        "{}",
        String::from_utf8_lossy(&nested_lock.stderr)
    );

    let detach_refused = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--detach",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_eq!(detach_refused.status.code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn term_while_queued_withdraws_job_and_command_never_runs() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(0),
        })
        .await
        .unwrap();

    let cli = link_cli(daemon.sandbox().root());
    let data_dir = daemon.data_dir();
    let marker = daemon.sandbox().root().join("should-not-exist");

    let mut active = client
        .subscribe::<minicode_protocol::jobs::JobsActiveTopic>(
            minicode_protocol::jobs::JobsActiveParams { app: None },
        )
        .await
        .unwrap();
    let _ = active.next().await;

    let mut child = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            &format!("touch {}", marker.display()),
        ])
        .spawn()
        .unwrap();

    loop {
        if let minicode_client::Step::Event { data, .. } = active.next().await
            && !data.queued.is_empty()
        {
            break;
        }
    }

    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(child.id()).unwrap(),
        libc::SIGTERM,
    );
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(128 + libc::SIGTERM));
    assert!(!marker.exists(), "queued command ran after SIGTERM");
}
