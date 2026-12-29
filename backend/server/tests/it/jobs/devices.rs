use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use minicode_protocol::jobs::{DeviceActiveParams, DevicesActive, JobsList, JobsListParams};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use super::two_daemon::{allow_project, bridged_flow, enable_runner, link_cli, start_held_session};
use crate::flow::Flow;
use crate::flow::agents::{HELD_TURNS, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::sandbox::Sandbox;

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=";

struct FakeDeviceTools {
    _sandbox: Sandbox,
    simctl: PathBuf,
    agent_device: PathBuf,
    log_file: PathBuf,
}

impl FakeDeviceTools {
    fn create() -> Self {
        let sandbox = Sandbox::new();
        let log_file = sandbox.root().join("device-tool.log");
        let simctl = sandbox.root().join("fake-simctl");
        let agent_device = sandbox.root().join("fake-agent-device");

        let simctl_script = format!(
            "#!/bin/sh\n\
printf 'simctl %s\\n' \"$*\" >> '{log}'\n\
if [ \"$1\" = \"list\" ]; then\n\
  cat <<'EOF'\n\
{{\"devices\":{{\"com.apple.CoreSimulator.SimRuntime.iOS-18-0\":[\
{{\"udid\":\"SIM-SHUTDOWN\",\"name\":\"iPhone 16\",\"state\":\"Shutdown\",\"isAvailable\":true}},\
{{\"udid\":\"SIM-BOOTED\",\"name\":\"iPhone 16 Pro\",\"state\":\"Booted\",\"isAvailable\":true}}\
]}}}}\n\
EOF\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"install\" ]; then\n\
  if [ -f \"$3/version.txt\" ]; then\n\
    printf 'install-version %s\\n' \"$(cat \"$3/version.txt\")\" >> '{log}'\n\
  fi\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display()
        );
        fs::write(&simctl, simctl_script).unwrap();
        fs::set_permissions(&simctl, fs::Permissions::from_mode(0o755)).unwrap();

        let agent_script = format!(
            "#!/bin/sh\n\
printf 'agent-device %s\\n' \"$*\" >> '{log}'\n\
if [ \"$1\" = \"screenshot\" ]; then\n\
  printf '{png}' | /usr/bin/base64 -d > \"$2\"\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"snapshot\" ]; then\n\
  printf '@e1 Button \"Undo\"\\n@e2 TextField \"Message\"\\n'\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display(),
            png = TINY_PNG_B64
        );
        fs::write(&agent_device, agent_script).unwrap();
        fs::set_permissions(&agent_device, fs::Permissions::from_mode(0o755)).unwrap();

        Self {
            _sandbox: sandbox,
            simctl,
            agent_device,
            log_file,
        }
    }

    fn read_log(&self) -> String {
        fs::read_to_string(&self.log_file).unwrap_or_default()
    }
}

async fn enable_remote_simulators(runner_cli: &TestClient) {
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SimulatorsAcceptRemote,
            value: json!(true),
        })
        .await
        .unwrap();
}

fn run_cli_args(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    args: &[&str],
) -> (bool, String, String) {
    let cli = link_cli(flow.daemon.sandbox().root());
    let out = Command::new(&cli)
        .current_dir(&flow.project_dir)
        .env("HOME", flow.daemon.sandbox().home())
        .env("MINICODE_CLI_ENDPOINT", &env["MINICODE_CLI_ENDPOINT"])
        .env("MINICODE_CLI_TOKEN", &env["MINICODE_CLI_TOKEN"])
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", flow.daemon.sandbox().root())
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

fn runner_options_with_tools(tools: &FakeDeviceTools) -> DaemonOptions {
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

#[tokio::test(flavor = "multi_thread")]
async fn remote_device_lifecycle_enforces_consent_owner_exclusivity_and_slot_independence() {
    let tools = FakeDeviceTools::create();
    let runner = Daemon::start(runner_options_with_tools(&tools));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let pause_both = format!("{},{}", HELD_TURNS[0], HELD_TURNS[1]);
    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", pause_both.as_str())],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "dev-sess-1", 0).await;
    let (_s2, env2) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "dev-sess-2", 1).await;

    let (ok_off, off_json, _) = run_cli_json(&flow, &env1, &["devices", "list", "--on", "box"]);
    assert!(!ok_off, "remote simulators must be off by default");
    assert_eq!(off_json["code"], "simulators_remote_disabled");

    enable_remote_simulators(&runner_cli).await;

    let (ok_list, list_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "list", "--on", "box"]);
    assert!(ok_list, "{stderr} {list_json}");
    assert_eq!(list_json["result"]["devices"].as_array().unwrap().len(), 2);

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_open, "{stderr} {open_json}");
    let handle = open_json["device"].as_str().unwrap().to_owned();
    assert_eq!(open_json["result"]["info"]["bootedByUs"], true);

    let (ok_held, held_json, _) = run_cli_json(
        &flow,
        &env2,
        &["devices", "open", "--on", "box", "--id", "SIM-BOOTED"],
    );
    assert!(!ok_held, "second open must fail while simulator is held");
    assert_eq!(held_json["code"], "device_held");

    let (ok_hijack, hijack_json, _) = run_cli_json(
        &flow,
        &env2,
        &["devices", "tap", "--device", &handle, "--target", "@e1"],
    );
    assert!(
        !ok_hijack,
        "a second session must not use another session's handle"
    );
    assert_eq!(hijack_json["code"], "device_owner");

    let (ok_tap, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "tap", "--device", &handle, "--target", "@e1"],
    );
    assert!(ok_tap, "{stderr}");

    let (ok_press, _, stderr) = run_cli_json(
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
            "750",
        ],
    );
    assert!(ok_press, "{stderr}");

    let (ok_type, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices", "type", "--device", &handle, "--target", "@e2", "--text", "hello",
        ],
    );
    assert!(ok_type, "{stderr}");

    let (ok_swipe, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "swipe",
            "--device",
            &handle,
            "--from-x",
            "100",
            "--from-y",
            "400",
            "--to-x",
            "100",
            "--to-y",
            "120",
            "--duration-ms",
            "250",
        ],
    );
    assert!(ok_swipe, "{stderr}");

    let (ok_tree, tree_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "tree", "--device", &handle]);
    assert!(ok_tree, "{stderr} {tree_json}");
    assert!(
        tree_json["result"]["tree"]
            .as_str()
            .unwrap()
            .contains("Undo")
    );

    let shot_out = flow.daemon.sandbox().root().join("shot.png");
    let shot_out_str = shot_out.display().to_string();
    let (ok_shot, shot_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "screenshot",
            "--device",
            &handle,
            "--out",
            &shot_out_str,
        ],
    );
    assert!(ok_shot, "{stderr} {shot_json}");
    assert!(shot_out.exists());
    assert!(fs::read(&shot_out).unwrap().starts_with(b"\x89PNG"));

    let (ok_build, build_out, build_err) = run_cli_args(
        &flow,
        &env1,
        &[
            "jobs",
            "run",
            "--on",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "echo build-while-sim-open",
        ],
    );
    assert!(
        ok_build,
        "holder's build must not wait for its own simulator: {build_out} {build_err}"
    );
    assert!(build_out.contains("build-while-sim-open"));

    let (ok_close, close_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle]);
    assert!(ok_close, "{stderr} {close_json}");
    assert_eq!(close_json["result"]["shutDown"], true);

    let (ok_open2, open2_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-BOOTED"],
    );
    assert!(ok_open2, "{stderr} {open2_json}");
    let handle2 = open2_json["device"].as_str().unwrap().to_owned();
    assert_eq!(open2_json["result"]["info"]["bootedByUs"], false);
    let (ok_close2, close2_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle2]);
    assert!(ok_close2, "{stderr} {close2_json}");
    assert_eq!(
        close2_json["result"]["shutDown"], false,
        "closing a simulator that was already booted must not shut it down"
    );

    let log = tools.read_log();
    assert!(log.contains("simctl boot SIM-SHUTDOWN"));
    assert!(log.contains("simctl shutdown SIM-SHUTDOWN"));
    assert!(!log.contains("simctl shutdown SIM-BOOTED"));
    assert!(log.contains("agent-device press @e1 --hold-ms 750 --settle"));
    assert!(log.contains("agent-device fill @e2 hello --settle"));

    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn ended_session_releases_simulator_and_runner_restart_clears_lease() {
    let tools = FakeDeviceTools::create();
    let mut runner = Daemon::start(runner_options_with_tools(&tools));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;
    enable_remote_simulators(&runner_cli).await;

    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "dev-end-1", 0).await;

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_open, "{stderr} {open_json}");

    release(&flow, HELD_TURNS[0]);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let active = origin_cli
            .call::<DevicesActive>(DeviceActiveParams { app: None })
            .await
            .unwrap();
        if active.devices.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "ended session must release its open simulator"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"));

    let persisted = runner.data_dir().join("jobs/active_device.json");
    fs::create_dir_all(persisted.parent().unwrap()).unwrap();
    fs::write(
        &persisted,
        json!({
            "handle": "dev-stale",
            "udid": "SIM-BOOTED",
            "name": "iPhone 16 Pro",
            "runtime": "iOS-18",
            "agent_session": "mc-dev-stale",
            "booted_by_us": true
        })
        .to_string(),
    )
    .unwrap();
    runner.stop();
    runner.restart();
    let _ = runner.connect().await;
    assert!(!persisted.exists());
    assert!(tools.read_log().contains("simctl shutdown SIM-BOOTED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_remote_collect_installs_specific_job_build_and_rejects_path_escape() {
    let tools = FakeDeviceTools::create();
    let runner = Daemon::start(runner_options_with_tools(&tools));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;
    enable_remote_simulators(&runner_cli).await;

    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "dev-inst-1", 0).await;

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

    let _ = run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle]);
    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}
