use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use minicode_client::Step;
use minicode_protocol::jobs::{
    JobFinishedParams, JobOutcome, JobStatus, JobsActiveParams, JobsActiveTopic, JobsFinished,
};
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
async fn jobs_run_covers_exit_codes_missing_program_timeout_nested_help_and_detach_refusal() {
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

    let help = cli_cmd(&daemon, &cli)
        .args(["jobs", "run", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("minicode-cli jobs"),
        "help should print to stdout"
    );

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

    let grandchild_pid_file = daemon.sandbox().root().join("grandchild.pid");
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
            &format!(
                "sleep 30 & echo $! > {}; wait",
                grandchild_pid_file.display()
            ),
        ])
        .output()
        .unwrap();
    assert_eq!(timed_out.status.code(), Some(124));
    if let Ok(pid_text) = std::fs::read_to_string(&grandchild_pid_file)
        && let Ok(pid) = pid_text.trim().parse::<u32>()
    {
        assert!(
            minicode_platform::process::started_at(pid).is_none(),
            "timeout must stop grandchild {pid} too"
        );
    }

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
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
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
        if let Step::Event { data, .. } = active.next().await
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

#[tokio::test(flavor = "multi_thread")]
async fn running_signals_cover_term_delayed_int_and_ignored_hup() {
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
    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = active.next().await;

    let mut term_child = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            "sleep 30",
        ])
        .spawn()
        .unwrap();
    loop {
        if let Step::Event { data, .. } = active.next().await
            && data
                .running
                .iter()
                .any(|job| job.status == JobStatus::Running)
        {
            break;
        }
    }
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(term_child.id()).unwrap(),
        libc::SIGTERM,
    );
    let term_status = term_child.wait().unwrap();
    assert_eq!(term_status.code(), Some(128 + libc::SIGTERM));

    let started = std::time::Instant::now();
    let mut int_child = cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            "sleep 30",
        ])
        .spawn()
        .unwrap();
    loop {
        if let Step::Event { data, .. } = active.next().await
            && data
                .running
                .iter()
                .any(|job| job.status == JobStatus::Running)
        {
            break;
        }
    }
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(int_child.id()).unwrap(),
        libc::SIGINT,
    );
    let int_status = int_child.wait().unwrap();
    assert_eq!(int_status.code(), Some(128 + libc::SIGINT));
    assert!(started.elapsed() >= Duration::from_millis(900));

    let hup_marker = daemon.sandbox().root().join("hup-survived");
    let mut hup_child = Command::new("/bin/sh")
        .env("HOME", daemon.sandbox().home())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev")
        .args([
            "-c",
            "trap \"\" HUP; exec \"$@\"",
            "--",
            cli.to_str().unwrap(),
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            &format!(
                "while [ ! -f {} ]; do sleep 0.05; done; exit 0",
                hup_marker.display()
            ),
        ])
        .spawn()
        .unwrap();
    loop {
        if let Step::Event { data, .. } = active.next().await
            && data
                .running
                .iter()
                .any(|job| job.status == JobStatus::Running)
        {
            break;
        }
    }
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(hup_child.id()).unwrap(),
        libc::SIGHUP,
    );
    std::fs::write(&hup_marker, "go").unwrap();
    let hup_status = hup_child.wait().unwrap();
    assert_eq!(hup_status.code(), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_reported_twice_records_only_first_outcome() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let cwd = daemon.sandbox().home().display().to_string();
    let self_ref = minicode_protocol::jobs::ProcessRef {
        pid: std::process::id(),
        started_at: minicode_platform::process::started_at(std::process::id())
            .unwrap_or_else(|| "self".to_owned()),
    };
    client
        .call::<minicode_protocol::jobs::JobsSubmit>(minicode_protocol::jobs::JobSubmitParams {
            app: None,
            job_id: "double-finish".to_owned(),
            cwd,
            title: "double".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: self_ref,
            on: None,
            remote: None,
        })
        .await
        .unwrap();

    let first = client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "double-finish".to_owned(),
            outcome: JobOutcome::Exited { code: 0 },
        })
        .await
        .unwrap();
    assert!(first.recorded);

    let second = client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "double-finish".to_owned(),
            outcome: JobOutcome::Exited { code: 9 },
        })
        .await
        .unwrap();
    assert!(!second.recorded);

    let row = client
        .call::<minicode_protocol::jobs::JobsGet>(minicode_protocol::jobs::JobGetParams {
            app: None,
            job_id: "double-finish".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(row.job.outcome, Some(JobOutcome::Exited { code: 0 }));
}
