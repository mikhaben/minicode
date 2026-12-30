use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_protocol::jobs::{
    DeviceActionKind, DeviceActionParams, DeviceCloseParams, DeviceOpenParams, DevicesAction,
    DevicesClose, DevicesOpen, JobGetParams, JobsGet, JobsList, JobsListParams,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use super::devices::{FakeDeviceTools, runner_options_with_tools, set_remote_simulators};
use super::two_daemon::{allow_project, bridged_flow, enable_runner, link_cli, start_held_session};
use crate::flow::Flow;
use crate::flow::agents::{HELD_TURNS, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=";

struct HardeningTools {
    _sandbox: Sandbox,
    simctl: PathBuf,
    agent_device: PathBuf,
    log_file: PathBuf,
    boot_mode_file: PathBuf,
    shutdown_mode_file: PathBuf,
    shutdown_started_file: PathBuf,
    slow_action_flag: PathBuf,
    action_started_file: PathBuf,
    huge_tree_flag: PathBuf,
}

impl HardeningTools {
    fn create() -> Self {
        let sandbox = Sandbox::new();
        let log_file = sandbox.root().join("tool.log");
        let simctl = sandbox.root().join("fake-simctl");
        let agent_device = sandbox.root().join("fake-agent-device");
        let boot_mode_file = sandbox.root().join("boot-mode");
        let shutdown_mode_file = sandbox.root().join("shutdown-mode");
        let shutdown_started_file = sandbox.root().join("shutdown-started");
        let slow_action_flag = sandbox.root().join("slow-action");
        let action_started_file = sandbox.root().join("action-started");
        let huge_tree_flag = sandbox.root().join("huge-tree");

        let simctl_script = format!(
            "#!/bin/sh\n\
printf 'simctl %s\\n' \"$*\" >> '{log}'\n\
if [ \"$1\" = \"list\" ]; then\n\
  cat <<'EOF'\n\
{{\"devices\":{{\"com.apple.CoreSimulator.SimRuntime.iOS-18-0\":[\
{{\"udid\":\"SIM-SHUTDOWN\",\"name\":\"iPhone 16\",\"state\":\"Shutdown\",\"isAvailable\":true}},\
{{\"udid\":\"SIM-BOOTING\",\"name\":\"iPhone 16 Transition\",\"state\":\"Booting\",\"isAvailable\":true}},\
{{\"udid\":\"SIM-BOOTED\",\"name\":\"iPhone 16 Pro\",\"state\":\"Booted\",\"isAvailable\":true}}\
]}}}}\n\
EOF\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"boot\" ]; then\n\
  mode=\"$(cat '{boot_mode}' 2>/dev/null || true)\"\n\
  if [ \"$mode\" = \"already_booted\" ]; then\n\
    echo 'Unable to boot device in current state: Booted (already booted)' >&2\n\
    exit 149\n\
  fi\n\
  if [ \"$mode\" = \"fail\" ]; then\n\
    echo 'simulated boot failure' >&2\n\
    exit 1\n\
  fi\n\
  if [ \"$mode\" = \"slow\" ]; then\n\
    sleep 2\n\
    exit 0\n\
  fi\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"shutdown\" ]; then\n\
  mode=\"$(cat '{shutdown_mode}' 2>/dev/null || true)\"\n\
  if [ \"$mode\" = \"fail\" ]; then\n\
    echo 'simulated shutdown failure' >&2\n\
    exit 1\n\
  fi\n\
  if [ \"$mode\" = \"slow\" ]; then\n\
    : > '{shutdown_started}'\n\
    sleep 1.2\n\
    exit 0\n\
  fi\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"io\" ] && [ \"$3\" = \"screenshot\" ]; then\n\
  printf '{png}' | /usr/bin/base64 -d > \"$5\"\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display(),
            boot_mode = boot_mode_file.display(),
            shutdown_mode = shutdown_mode_file.display(),
            shutdown_started = shutdown_started_file.display(),
            png = TINY_PNG_B64,
        );
        fs::write(&simctl, simctl_script).unwrap();
        fs::set_permissions(&simctl, fs::Permissions::from_mode(0o755)).unwrap();

        let agent_script = format!(
            "#!/bin/sh\n\
printf 'agent-device %s\\n' \"$*\" >> '{log}'\n\
if [ \"$1\" = \"snapshot\" ] && [ -f '{huge_tree}' ]; then\n\
  /usr/bin/head -c 2200000 /dev/zero | /usr/bin/tr '\\0' 'a'\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"press\" ] && [ -f '{slow_action}' ]; then\n\
  : > '{action_started}'\n\
  sleep 5\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display(),
            huge_tree = huge_tree_flag.display(),
            slow_action = slow_action_flag.display(),
            action_started = action_started_file.display(),
        );
        fs::write(&agent_device, agent_script).unwrap();
        fs::set_permissions(&agent_device, fs::Permissions::from_mode(0o755)).unwrap();

        Self {
            _sandbox: sandbox,
            simctl,
            agent_device,
            log_file,
            boot_mode_file,
            shutdown_mode_file,
            shutdown_started_file,
            slow_action_flag,
            action_started_file,
            huge_tree_flag,
        }
    }

    fn read_log(&self) -> String {
        fs::read_to_string(&self.log_file).unwrap_or_default()
    }
}

fn daemon_opts(tools: &HardeningTools) -> DaemonOptions {
    let mut opts = DaemonOptions::default();
    opts.env.push((
        "MINICODE_TEST_SIMCTL_BIN".to_owned(),
        tools.simctl.display().to_string(),
    ));
    opts.env.push((
        "MINICODE_TEST_AGENT_DEVICE_BIN".to_owned(),
        tools.agent_device.display().to_string(),
    ));
    opts
}

fn run_cli_args(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    args: &[&str],
) -> (bool, String, String) {
    let cli = link_cli(flow.daemon.sandbox().root());
    let out = flow
        .daemon
        .sandbox()
        .command(&cli)
        .current_dir(&flow.project_dir)
        .env("MINICODE_CLI_ENDPOINT", &env["MINICODE_CLI_ENDPOINT"])
        .env("MINICODE_CLI_TOKEN", &env["MINICODE_CLI_TOKEN"])
        .env("MINICODE_NAMESPACE", "dev")
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_cli_json(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    args: &[&str],
) -> (bool, Value, String) {
    let (ok, stdout, stderr) = run_cli_args(flow, env, args);
    let parsed = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| json!({ "raw": stdout }));
    (ok, parsed, stderr)
}

#[tokio::test(flavor = "multi_thread")]
async fn h8_ui_screenshot_skips_while_action_runs_and_close_cancels_in_flight_action() {
    let tools = HardeningTools::create();
    let simctl_str = tools.simctl.display().to_string();
    let agent_str = tools.agent_device.display().to_string();
    let flow = Flow::with_fake(
        Fake::claude(&["jobs/held-full.jsonl"]),
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_SIMCTL_BIN", &simctl_str),
            ("MINICODE_TEST_AGENT_DEVICE_BIN", &agent_str),
        ],
    );
    let cli = flow.daemon.connect().await;
    let project = flow.open_project(&cli).await;
    let (_s1, env1) = start_held_session(&flow, &cli, &project, "full-access", "dev-h8", 0).await;

    let (ok_open, open_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "open", "--id", "SIM-BOOTED"]);
    assert!(ok_open, "{stderr} {open_json}");
    let handle = open_json["device"].as_str().unwrap().to_owned();

    fs::write(&tools.slow_action_flag, b"1").unwrap();
    let cli_bin = link_cli(flow.daemon.sandbox().root());
    let mut tap_cmd = flow.daemon.sandbox().command(&cli_bin);
    tap_cmd
        .current_dir(&flow.project_dir)
        .env("MINICODE_CLI_ENDPOINT", &env1["MINICODE_CLI_ENDPOINT"])
        .env("MINICODE_CLI_TOKEN", &env1["MINICODE_CLI_TOKEN"])
        .env("MINICODE_NAMESPACE", "dev")
        .args(["devices", "tap", "--device", &handle, "--target", "@e1"]);
    let tap_task = tokio::task::spawn_blocking(move || tap_cmd.output().unwrap());

    crate::support::pause::wait_for(&tools.action_started_file, true).await;

    let shot_err = cli
        .call::<DevicesAction>(DeviceActionParams {
            app: None,
            device: handle.clone(),
            action: DeviceActionKind::Screenshot,
        })
        .await
        .expect_err("UI client screenshot must be skipped with device_busy while action runs");
    assert!(
        shot_err.to_string().contains("device_busy") || shot_err.to_string().contains("busy"),
        "expected device_busy error, got: {shot_err}"
    );

    let close_start = tokio::time::Instant::now();
    let closed = cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: handle,
        })
        .await
        .unwrap();
    assert!(closed.closed);
    assert!(
        close_start.elapsed() < Duration::from_secs(3),
        "close must cancel the 5s action instead of waiting for it (took {:?})",
        close_start.elapsed()
    );
    let tap_out = tap_task.await.unwrap();
    assert!(
        !tap_out.status.success(),
        "cancelled action must fail cleanly"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h9_boot_ownership_handles_transitional_already_booted_failed_boot_and_failed_shutdown() {
    let tools = HardeningTools::create();
    let mut daemon = Daemon::start(daemon_opts(&tools));
    let cli = daemon.connect().await;

    let trans_err = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-BOOTING".to_owned(),
        })
        .await
        .expect_err("transitional Booting state must be refused");
    assert!(
        trans_err.to_string().contains("Booting") || trans_err.to_string().contains("transitional"),
        "{trans_err}"
    );

    fs::write(&tools.boot_mode_file, b"fail").unwrap();
    let boot_err = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-SHUTDOWN".to_owned(),
        })
        .await
        .expect_err("failed simctl boot must return error");
    assert!(boot_err.to_string().contains("boot"), "{boot_err}");
    assert!(
        !tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"),
        "a refused boot must not shut the simulator down: {}",
        tools.read_log()
    );

    fs::write(&tools.boot_mode_file, b"already_booted").unwrap();
    let borrowed = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-SHUTDOWN".to_owned(),
        })
        .await
        .unwrap();
    assert!(
        !borrowed.info.booted_by_us,
        "already-booted reply must mark the simulator as borrowed"
    );
    let closed_borrowed = cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: borrowed.device,
        })
        .await
        .unwrap();
    assert!(!closed_borrowed.shut_down);
    assert!(
        !tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"),
        "closing a borrowed simulator must never shut it down"
    );

    fs::write(&tools.boot_mode_file, b"ok").unwrap();
    fs::write(&tools.shutdown_mode_file, b"fail").unwrap();
    let owned = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-SHUTDOWN".to_owned(),
        })
        .await
        .unwrap();
    assert!(owned.info.booted_by_us);
    let closed_fail = cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: owned.device,
        })
        .await
        .unwrap();
    assert!(!closed_fail.shut_down);
    assert!(closed_fail.message.is_some());
    let persisted = daemon.data_dir().join("jobs/active_device.json");
    assert!(
        persisted.exists(),
        "failed shutdown must keep active_device.json for next startup recovery"
    );

    let open_blocked = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-BOOTED".to_owned(),
        })
        .await
        .expect_err("opening another simulator while prior shutdown still fails must be refused");
    assert!(
        open_blocked.to_string().contains("SIM-SHUTDOWN"),
        "error should name the simulator still needing shutdown: {open_blocked}"
    );
    assert!(
        persisted.exists(),
        "active_device.json must not be overwritten while shutdown still fails"
    );

    fs::write(
        &persisted,
        json!({
            "handle": "dev-deleted",
            "udid": "SIM-DELETED",
            "name": "Deleted Simulator",
            "runtime": "com.apple.CoreSimulator.SimRuntime.iOS-18-0",
            "agent_session": "mc-dev-deleted",
            "booted_by_us": true,
            "boot_state": "confirmed"
        })
        .to_string(),
    )
    .unwrap();
    let opened_after_deleted = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-BOOTED".to_owned(),
        })
        .await
        .expect("a kept record for a deleted simulator must be dropped instead of blocking open");
    let _ = cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: opened_after_deleted.device,
        })
        .await
        .unwrap();

    fs::write(
        &persisted,
        json!({
            "handle": "dev-retry",
            "udid": "SIM-SHUTDOWN",
            "name": "iPhone 16",
            "runtime": "com.apple.CoreSimulator.SimRuntime.iOS-18-0",
            "agent_session": "mc-dev-retry",
            "booted_by_us": true,
            "boot_state": "confirmed"
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&tools.shutdown_mode_file, b"ok").unwrap();
    daemon.stop();
    daemon.restart();
    let _ = daemon.connect().await;
    crate::support::pause::wait_for(&persisted, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn m4_device_tree_and_input_limits_fail_with_house_limit_error() {
    let tools = HardeningTools::create();
    let simctl_str = tools.simctl.display().to_string();
    let agent_str = tools.agent_device.display().to_string();
    let flow = Flow::with_fake(
        Fake::claude(&["jobs/held-full.jsonl"]),
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_SIMCTL_BIN", &simctl_str),
            ("MINICODE_TEST_AGENT_DEVICE_BIN", &agent_str),
        ],
    );
    let cli = flow.daemon.connect().await;
    let project = flow.open_project(&cli).await;
    let (_s1, env1) = start_held_session(&flow, &cli, &project, "full-access", "dev-m4", 0).await;

    let (ok_open, open_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "open", "--id", "SIM-BOOTED"]);
    assert!(ok_open, "{stderr} {open_json}");
    let handle = open_json["device"].as_str().unwrap().to_owned();

    fs::write(&tools.huge_tree_flag, b"1").unwrap();
    let (ok_tree, tree_json, _) =
        run_cli_json(&flow, &env1, &["devices", "tree", "--device", &handle]);
    assert!(!ok_tree, "tree above 2 MiB must fail, never truncate");
    assert_eq!(tree_json["code"], "limit_exceeded");
    let tree_msg = tree_json["error"].as_str().unwrap_or("");
    assert!(
        tree_msg.contains("device_tree_bytes=2097152") && tree_msg.contains("asked for 2200000"),
        "expected house limit format, got: {tree_msg}"
    );

    let (ok_press, press_json, _) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "press",
            "--device",
            &handle,
            "--target",
            "@e1",
            "--hold-ms",
            "999999",
        ],
    );
    assert!(!ok_press);
    assert_eq!(press_json["code"], "limit_exceeded");
    assert!(
        press_json["error"]
            .as_str()
            .unwrap_or("")
            .contains("device_press_hold_ms="),
        "{press_json}"
    );

    let _ = run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle]);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn point_a_boot_recovery_holds_runner_lock_before_early_open_can_race() {
    let tools = HardeningTools::create();
    let mut daemon = Daemon::start(daemon_opts(&tools));
    let _ = daemon.connect().await;

    let persisted = daemon.data_dir().join("jobs/active_device.json");
    fs::create_dir_all(persisted.parent().unwrap()).unwrap();
    fs::write(
        &persisted,
        json!({
            "handle": "dev-stale",
            "udid": "SIM-SHUTDOWN",
            "name": "iPhone 16",
            "runtime": "iOS-18",
            "agent_session": "mc-dev-stale",
            "booted_by_us": true,
            "boot_state": "confirmed"
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&tools.shutdown_mode_file, b"slow").unwrap();

    daemon.stop();
    daemon.restart();
    let cli = daemon.connect().await;

    let opened = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-SHUTDOWN".to_owned(),
        })
        .await
        .unwrap();
    assert!(
        tools.shutdown_started_file.exists(),
        "boot recovery must have started and held runner_lock before early open proceeded"
    );
    let log = tools.read_log();
    let shutdown_pos = log
        .find("simctl shutdown SIM-SHUTDOWN")
        .expect("boot recovery shutdown logged");
    let boot_pos = log
        .find("simctl boot SIM-SHUTDOWN")
        .expect("early open boot logged");
    assert!(
        shutdown_pos < boot_pos,
        "boot recovery shutdown must complete before early open boots the simulator:\n{log}"
    );
    let _ = cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: opened.device,
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn point_c_and_m11_keep_remote_caps_file_lines_and_jobs_status_prints_battery_floors() {
    let tools = HardeningTools::create();
    let runner = Daemon::start(daemon_opts(&tools));
    let runner_cli: TestClient = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-c-m11", 0).await;

    origin_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsBattery,
            value: json!({ "start": 35, "stop": 20 }),
        })
        .await
        .unwrap();
    let (ok_status, status_out, status_err) = run_cli_args(&flow, &env1, &["jobs", "status"]);
    assert!(ok_status, "{status_out} {status_err}");
    assert!(
        status_out.contains("battery floors: start 35%, stop 20%"),
        "jobs status must print both battery floors: {status_out}"
    );

    let (ok_run, run_out, run_err) = run_cli_args(
        &flow,
        &env1,
        &[
            "jobs",
            "run",
            "--on",
            "box",
            "--collect",
            "many/**",
            "--keep-remote",
            "--",
            "/bin/sh",
            "-c",
            "mkdir -p many && i=1; while [ $i -le 25 ]; do printf 'x' > many/f$i.txt; i=$((i+1)); done",
        ],
    );
    assert!(ok_run, "{run_out} {run_err}");
    let kept_lines = run_err
        .lines()
        .filter(|line| line.starts_with("minicode: kept on box:"))
        .count();
    assert_eq!(kept_lines, 20, "must cap kept lines at 20:\n{run_err}");
    assert!(
        run_err.contains("minicode: and 5 more"),
        "must summarize remaining kept files:\n{run_err}"
    );
    let job_id_lines = run_err
        .lines()
        .filter(|line| line.starts_with("minicode: job "))
        .count();
    assert_eq!(
        job_id_lines, 1,
        "must print the job id exactly once:\n{run_err}"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_remote_collect_installs_specific_job_build_and_rejects_path_escape() {
    let tools = FakeDeviceTools::create();
    let runner = Daemon::start(runner_options_with_tools(&tools, &[]));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;
    set_remote_simulators(&runner_cli, true).await;

    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-inst-1", 0).await;

    let (ok1, out1, err1) = run_cli_args(
        &flow,
        &env1,
        &[
            "jobs",
            "run",
            "--on",
            "box",
            "--collect",
            "build/MyApp.app/**",
            "--keep-remote",
            "--",
            "/bin/sh",
            "-c",
            "mkdir -p build/MyApp.app && printf 'v1' > build/MyApp.app/version.txt",
        ],
    );
    assert!(ok1, "{out1} {err1}");

    let (ok2, out2, err2) = run_cli_args(
        &flow,
        &env1,
        &[
            "jobs",
            "run",
            "--on",
            "box",
            "--collect",
            "build/MyApp.app/**",
            "--keep-remote",
            "--",
            "/bin/sh",
            "-c",
            "mkdir -p build/MyApp.app && printf 'v2' > build/MyApp.app/version.txt",
        ],
    );
    assert!(ok2, "{out2} {err2}");

    let listed = origin_cli
        .call::<JobsList>(JobsListParams {
            app: None,
            session_id: None,
            include_ended: Some(true),
            limit: Some(10),
        })
        .await
        .unwrap();
    let mut job_ids: Vec<(u64, String)> =
        listed.jobs.iter().map(|j| (j.seq, j.id.clone())).collect();
    job_ids.sort_by_key(|(seq, _)| *seq);
    assert_eq!(job_ids.len(), 2);
    let first_job_id = &job_ids[0].1;

    assert!(
        err1.contains("kept on box:") && err1.contains(first_job_id),
        "--keep-remote CLI must name the runner and job id for devices install: {err1}"
    );
    let got = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: first_job_id.clone(),
        })
        .await
        .unwrap();
    assert!(
        got.files_dir.is_none(),
        "--keep-remote job must not return a local files_dir: {:?}",
        got.files_dir
    );

    assert!(
        !Path::new(&flow.daemon.data_dir().join("jobs/files").join(first_job_id)).exists(),
        "--keep-remote must not copy collected app bundle back to origin"
    );

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-BOOTED"],
    );
    assert!(ok_open, "{stderr} {open_json}");
    let handle = open_json["device"].as_str().unwrap().to_owned();

    let (ok_escape, escape_json, _) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "install",
            "--device",
            &handle,
            "--job",
            first_job_id,
            "--path",
            "../../outside",
        ],
    );
    assert!(
        !ok_escape,
        "path outside job files must be rejected: {escape_json}"
    );

    let (ok_app_flag, _, app_flag_err) = run_cli_args(
        &flow,
        &env1,
        &[
            "devices",
            "install",
            "--device",
            &handle,
            "--job",
            first_job_id,
            "--path",
            "build/MyApp.app",
            "--app",
            "com.example.demo",
        ],
    );
    assert!(
        !ok_app_flag && app_flag_err.contains("--app"),
        "devices install must reject removed --app flag: {app_flag_err}"
    );

    let (ok_install, install_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "install",
            "--device",
            &handle,
            "--job",
            first_job_id,
            "--path",
            "build/MyApp.app",
        ],
    );
    assert!(ok_install, "{stderr} {install_json}");

    let log = tools.read_log();
    assert!(
        log.contains("install-version v1"),
        "must install build from first job, never later job's build: {log}"
    );
    assert!(!log.contains("install-version v2"));
    assert!(
        !log.contains("args=install|"),
        "install must use simctl install, never agent-device install: {log}"
    );

    let _ = run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle]);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h8_boot_recovery_does_not_shut_down_unconfirmed_booting_lease() {
    let tools = HardeningTools::create();
    let mut daemon = Daemon::start(daemon_opts(&tools));
    let _client = daemon.connect().await;
    daemon.stop();

    let lease_path = daemon.data_dir().join("jobs").join("active_device.json");
    fs::create_dir_all(lease_path.parent().unwrap()).unwrap();
    fs::write(
        &lease_path,
        serde_json::to_vec(&json!({
            "handle": "dev-crashed-boot",
            "udid": "SIM-BOOTED",
            "name": "iPhone 16 Pro",
            "runtime": "com.apple.CoreSimulator.SimRuntime.iOS-18-0",
            "agent_session": "mc-dev-crashed-boot",
            "booted_by_us": false,
            "boot_state": "booting"
        }))
        .unwrap(),
    )
    .unwrap();

    daemon.restart();
    let _client2 = daemon.connect().await;
    crate::support::pause::wait_for(&lease_path, false).await;

    let log = tools.read_log();
    assert!(
        !log.contains("simctl shutdown SIM-BOOTED"),
        "boot recovery must not shut down a simulator whose boot was never confirmed: {log}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h8_boot_timeout_does_not_shut_down_or_promote_to_confirmed() {
    let tools = HardeningTools::create();
    fs::write(&tools.boot_mode_file, b"slow").unwrap();
    let simctl_str = tools.simctl.display().to_string();
    let agent_str = tools.agent_device.display().to_string();
    let flow = Flow::with_fake(
        Fake::claude(&["jobs/held-full.jsonl"]),
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_SIMCTL_BIN", &simctl_str),
            ("MINICODE_TEST_AGENT_DEVICE_BIN", &agent_str),
            ("MINICODE_TEST_DEVICE_ACTION_MS", "300"),
        ],
    );
    let cli = flow.daemon.connect().await;
    let project = flow.open_project(&cli).await;
    let (_s1, env1) =
        start_held_session(&flow, &cli, &project, "full-access", "dev-h8-timeout", 0).await;

    let (ok_open, open_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "open", "--id", "SIM-SHUTDOWN"]);
    assert!(
        !ok_open,
        "timed-out simctl boot must fail instead of succeeding: {open_json} {stderr}"
    );

    let log = tools.read_log();
    assert!(
        !log.contains("simctl shutdown SIM-SHUTDOWN"),
        "timed-out boot must not shut down a simulator with uncertain ownership: {log}"
    );
    let lease_path = flow
        .daemon
        .data_dir()
        .join("jobs")
        .join("active_device.json");
    assert!(
        !lease_path.exists(),
        "timed-out boot must release its persisted lease instead of keeping Confirmed ownership"
    );
    release(&flow, HELD_TURNS[0]);
}
