use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use minicode_protocol::jobs::{
    DeviceActionKind, DeviceActionParams, DeviceActiveParams, DeviceCloseParams, DeviceOpenParams,
    DevicesAction, DevicesActive, DevicesClose, DevicesOpen, JobProjectSetParams, JobsProjectSet,
};
use minicode_protocol::sessions::SessionsUpdate;
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use super::two_daemon::{allow_project, bridged_flow, enable_runner, link_cli, start_held_session};
use crate::flow::agents::{HELD_TURNS, release};
use crate::flow::{Flow, command};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=";

pub(super) struct FakeDeviceTools {
    _sandbox: Sandbox,
    simctl: PathBuf,
    agent_device: PathBuf,
    log_file: PathBuf,
    slow_shutdown_flag: PathBuf,
    shutdown_started_flag: PathBuf,
}

impl FakeDeviceTools {
    pub(super) fn create() -> Self {
        let sandbox = Sandbox::new();
        let log_file = sandbox.root().join("device-tool.log");
        let simctl = sandbox.root().join("fake-simctl");
        let agent_device = sandbox.root().join("fake-agent-device");
        let slow_shutdown_flag = sandbox.root().join("slow-shutdown-flag");
        let shutdown_started_flag = sandbox.root().join("shutdown-started-flag");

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
if [ \"$1\" = \"io\" ] && [ \"$3\" = \"screenshot\" ]; then\n\
  printf '{png}' | /usr/bin/base64 -d > \"$5\"\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"shutdown\" ] && [ -f '{slow_shutdown}' ]; then\n\
  : > '{shutdown_started}'\n\
  sleep 3\n\
  exit 0\n\
fi\n\
if [ \"$1\" = \"install\" ]; then\n\
  if [ -f \"$3/version.txt\" ]; then\n\
    printf 'install-version %s\\n' \"$(cat \"$3/version.txt\")\" >> '{log}'\n\
  fi\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display(),
            png = TINY_PNG_B64,
            slow_shutdown = slow_shutdown_flag.display(),
            shutdown_started = shutdown_started_flag.display(),
        );
        fs::write(&simctl, simctl_script).unwrap();
        fs::set_permissions(&simctl, fs::Permissions::from_mode(0o755)).unwrap();

        let agent_script = format!(
            "#!/bin/sh\n\
sub=\"$1\"\n\
shift || exit 1\n\
case \"$sub\" in\n\
  open|press|type|fill|swipe|gesture|snapshot|close) ;;\n\
  *) echo \"unknown subcommand: $sub\" >&2; exit 1 ;;\n\
esac\n\
joined=\"$sub\"\n\
for a in \"$@\"; do joined=\"$joined|$a\"; done\n\
printf 'agent-device notifier=%s state_dir=%s args=%s\\n' \"$AGENT_DEVICE_NO_UPDATE_NOTIFIER\" \"$AGENT_DEVICE_STATE_DIR\" \"$joined\" >> '{log}'\n\
has_session=0\n\
after_dd=0\n\
expect_val=0\n\
for a in \"$@\"; do\n\
  if [ \"$after_dd\" = \"1\" ]; then\n\
    continue\n\
  fi\n\
  if [ \"$expect_val\" = \"1\" ]; then\n\
    expect_val=0\n\
    continue\n\
  fi\n\
  if [ \"$a\" = \"--\" ]; then\n\
    after_dd=1\n\
    continue\n\
  fi\n\
  case \"$a\" in\n\
    --platform|--udid) expect_val=1 ;;\n\
    --session) has_session=1; expect_val=1 ;;\n\
    --relaunch) [ \"$sub\" = \"open\" ] || {{ echo \"unexpected --relaunch\" >&2; exit 1; }} ;;\n\
    --timeout) [ \"$sub\" = \"open\" ] || {{ echo \"unexpected --timeout\" >&2; exit 1; }}; expect_val=1 ;;\n\
    --settle) [ \"$sub\" = \"press\" ] || [ \"$sub\" = \"fill\" ] || {{ echo \"unexpected --settle\" >&2; exit 1; }} ;;\n\
    --hold-ms) [ \"$sub\" = \"press\" ] || {{ echo \"unexpected --hold-ms\" >&2; exit 1; }}; expect_val=1 ;;\n\
    -i) [ \"$sub\" = \"snapshot\" ] || {{ echo \"unexpected -i\" >&2; exit 1; }} ;;\n\
    -*) \n\
      if [ \"$sub\" = \"gesture\" ]; then\n\
        case \"$a\" in\n\
          -[0-9]*) ;;\n\
          *) echo \"unknown flag before --: $a\" >&2; exit 1 ;;\n\
        esac\n\
      else\n\
        echo \"dash-led arg or unknown flag before --: $a\" >&2\n\
        exit 1\n\
      fi ;;\n\
  esac\n\
done\n\
if [ \"$has_session\" != \"1\" ]; then\n\
  echo \"missing --session\" >&2\n\
  exit 1\n\
fi\n\
if [ \"$sub\" = \"snapshot\" ]; then\n\
  printf '@e1 Button \"Undo\"\\n@e2 TextField \"Message\"\\n'\n\
  exit 0\n\
fi\n\
if [ \"$sub\" = \"open\" ] && [ \"$1\" = \"com.example.crash\" ]; then\n\
  printf 'Opened: com.example.crash\\n'\n\
  printf 'Warning: The session is open, but the initial interactive snapshot failed (COMMAND_FAILED: app com.example.crash is not running)\\n' >&2\n\
  exit 0\n\
fi\n\
exit 0\n",
            log = log_file.display(),
        );
        fs::write(&agent_device, agent_script).unwrap();
        fs::set_permissions(&agent_device, fs::Permissions::from_mode(0o755)).unwrap();

        Self {
            _sandbox: sandbox,
            simctl,
            agent_device,
            log_file,
            slow_shutdown_flag,
            shutdown_started_flag,
        }
    }

    pub(super) fn read_log(&self) -> String {
        fs::read_to_string(&self.log_file).unwrap_or_default()
    }
}

async fn wait_no_active_devices(cli: &TestClient, msg: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let active = cli
            .call::<DevicesActive>(DeviceActiveParams { app: None })
            .await
            .unwrap();
        if active.devices.is_empty() {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "{msg}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(super) async fn set_remote_simulators(runner_cli: &TestClient, enabled: bool) {
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SimulatorsAcceptRemote,
            value: json!(enabled),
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

pub(super) fn runner_options_with_tools(
    tools: &FakeDeviceTools,
    extra: &[(&str, &str)],
) -> DaemonOptions {
    let mut opts = DaemonOptions::default();
    opts.env.push((
        "MINICODE_TEST_SIMCTL_BIN".to_owned(),
        tools.simctl.display().to_string(),
    ));
    opts.env.push((
        "MINICODE_TEST_AGENT_DEVICE_BIN".to_owned(),
        tools.agent_device.display().to_string(),
    ));
    for (k, v) in extra {
        opts.env.push(((*k).to_owned(), (*v).to_owned()));
    }
    opts
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_device_lifecycle_enforces_consent_owner_exclusivity_and_slot_independence() {
    let tools = FakeDeviceTools::create();
    let runner = Daemon::start(runner_options_with_tools(&tools, &[]));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let pause_both = format!("{},{}", HELD_TURNS[0], HELD_TURNS[1]);
    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl", "jobs/held-full-second.jsonl"],
        &[("MINICODE_TEST_PAUSE", pause_both.as_str())],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-sess-1", 0).await;
    let (_s2, env2) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-sess-2", 1).await;

    let (ok_off, off_json, _) = run_cli_json(&flow, &env1, &["devices", "list", "--on", "box"]);
    assert!(!ok_off, "remote simulators must be off by default");
    assert_eq!(off_json["code"], "simulators_remote_disabled");

    set_remote_simulators(&runner_cli, true).await;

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

    let (ok_reopen, reopen_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_reopen, "{stderr} {reopen_json}");
    assert_eq!(
        reopen_json["device"].as_str().unwrap(),
        handle,
        "reopening the same udid by the same session must return the existing lease"
    );

    let (ok_other_udid, other_udid_json, _) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-BOOTED"],
    );
    assert!(!ok_other_udid, "opening another udid must fail device_held");
    assert_eq!(other_udid_json["code"], "device_held");
    assert!(
        other_udid_json["error"]
            .as_str()
            .unwrap_or("")
            .contains("SIM-SHUTDOWN"),
        "device_held must name the held udid: {other_udid_json}"
    );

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

    let (ok_launch, launch_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "launch",
            "--device",
            &handle,
            "--app",
            "com.example.demo",
            "--relaunch",
        ],
    );
    assert!(ok_launch, "{stderr} {launch_json}");

    let (ok_launch_warn, warn_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "launch",
            "--device",
            &handle,
            "--app",
            "com.example.crash",
        ],
    );
    assert!(ok_launch_warn, "{stderr} {warn_json}");
    let warn_msg = warn_json["result"]["message"].as_str().unwrap_or("");
    let opened_pos = warn_msg
        .find("Opened: com.example.crash")
        .expect("stdout must be in launch message");
    let warning_pos = warn_msg
        .find("Warning: The session is open, but the initial interactive snapshot failed")
        .expect("stderr launch warning must be in launch message");
    assert!(
        opened_pos < warning_pos,
        "stderr warning must come after stdout in message: {warn_msg}"
    );

    let (ok_tap, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "tap", "--device", &handle, "--target", "@e1"],
    );
    assert!(ok_tap, "{stderr}");

    let (ok_tap_xy, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices", "tap", "--device", &handle, "--x", "140", "--y", "242",
        ],
    );
    assert!(ok_tap_xy, "{stderr}");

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

    let (ok_press_xy, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "press",
            "--device",
            &handle,
            "--x",
            "140",
            "--y",
            "242",
            "--hold-ms",
            "1200",
        ],
    );
    assert!(ok_press_xy, "{stderr}");

    for sample in ["-dash one", "--platform", "héllo 日本 ✓"] {
        let (ok_type, type_json, stderr) = run_cli_json(
            &flow,
            &env1,
            &["devices", "type", "--device", &handle, "--text", sample],
        );
        assert!(ok_type, "type {sample:?} failed: {stderr} {type_json}");
    }

    for sample in ["-lead fill", "hello"] {
        let (ok_fill, fill_json, stderr) = run_cli_json(
            &flow,
            &env1,
            &[
                "devices", "type", "--device", &handle, "--target", "@e2", "--text", sample,
            ],
        );
        assert!(ok_fill, "fill {sample:?} failed: {stderr} {fill_json}");
    }

    let (ok_swipe_plain, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices", "swipe", "--device", &handle, "--from-x", "100", "--from-y", "400",
            "--to-x", "100", "--to-y", "120",
        ],
    );
    assert!(ok_swipe_plain, "{stderr}");

    let (ok_swipe_pan, _, stderr) = run_cli_json(
        &flow,
        &env1,
        &[
            "devices",
            "swipe",
            "--device",
            &handle,
            "--from-x",
            "300.5",
            "--from-y",
            "700",
            "--to-x",
            "300.5",
            "--to-y",
            "599.5",
            "--duration-ms",
            "250",
        ],
    );
    assert!(ok_swipe_pan, "{stderr}");

    let (ok_tree, tree_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "tree", "--device", &handle]);
    assert!(ok_tree, "{stderr} {tree_json}");
    assert!(
        tree_json["result"]["tree"]
            .as_str()
            .unwrap()
            .contains("Undo")
    );

    let (ok_shot_default, shot_default_stdout, shot_default_err) = run_cli_args(
        &flow,
        &env1,
        &["devices", "screenshot", "--device", &handle],
    );
    assert!(ok_shot_default, "{shot_default_err} {shot_default_stdout}");
    assert!(
        !shot_default_stdout.contains("pngBase64"),
        "screenshot without --out must write a file, never print base64"
    );
    let shot_default_json: Value = serde_json::from_str(shot_default_stdout.trim()).unwrap();
    let default_path = PathBuf::from(shot_default_json["path"].as_str().unwrap());
    assert!(default_path.exists());
    assert!(fs::read(&default_path).unwrap().starts_with(b"\x89PNG"));
    let _ = fs::remove_file(&default_path);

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

    origin_cli
        .call::<JobsProjectSet>(JobProjectSetParams {
            app: None,
            project_id: project.id.clone(),
            machines: Vec::new(),
        })
        .await
        .unwrap();
    let (ok_revoked, revoked_json, _) = run_cli_json(
        &flow,
        &env1,
        &["devices", "tap", "--device", &handle2, "--target", "@e1"],
    );
    assert!(
        !ok_revoked,
        "revoking project machine consent must refuse subsequent actions"
    );
    assert_eq!(revoked_json["code"], "project_not_allowed");

    let (ok_close2, close2_json, stderr) =
        run_cli_json(&flow, &env1, &["devices", "close", "--device", &handle2]);
    assert!(
        ok_close2,
        "closing an open simulator must stay allowed after consent revocation: {stderr} {close2_json}"
    );
    assert_eq!(
        close2_json["result"]["shutDown"], false,
        "closing a simulator that was already booted must not shut it down"
    );

    let expected_state_dir =
        fs::canonicalize(runner.data_dir().join("jobs/agent-device-state")).unwrap();
    let state_mode = fs::metadata(&expected_state_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        state_mode, 0o700,
        "agent-device state dir must be 0700, got {:o}",
        state_mode
    );
    let log = tools.read_log();
    let prefix = format!(
        "agent-device notifier=1 state_dir={} args=",
        expected_state_dir.display()
    );
    let agent_lines: Vec<&str> = log
        .lines()
        .filter_map(|line| line.strip_prefix(&prefix))
        .collect();
    let session = agent_lines
        .first()
        .and_then(|line| {
            let parts: Vec<&str> = line.split('|').collect();
            parts
                .windows(2)
                .find(|w| w[0] == "--session")
                .map(|w| w[1].to_owned())
        })
        .expect("agent-device calls must pass --session");
    let flags = format!("--platform|ios|--udid|SIM-SHUTDOWN|--session|{session}");
    assert!(log.contains("simctl boot SIM-SHUTDOWN"));
    assert!(log.contains("simctl shutdown SIM-SHUTDOWN"));
    assert!(!log.contains("simctl shutdown SIM-BOOTED"));
    assert!(log.contains("simctl io SIM-SHUTDOWN screenshot --type=png "));
    let expected_calls = [
        format!("open|com.example.demo|--relaunch|--timeout|285000|{flags}"),
        format!("open|com.example.crash|--timeout|285000|{flags}"),
        format!("press|@e1|--settle|{flags}"),
        format!("press|140|242|{flags}"),
        format!("press|@e1|--hold-ms|750|--settle|{flags}"),
        format!("press|140|242|--hold-ms|1200|{flags}"),
        format!("type|{flags}|--|-dash one"),
        format!("type|{flags}|--|--platform"),
        format!("type|{flags}|--|héllo 日本 ✓"),
        format!("fill|{flags}|--settle|--|@e2|-lead fill"),
        format!("fill|{flags}|--settle|--|@e2|hello"),
        format!("swipe|100|400|100|120|{flags}"),
        format!("gesture|pan|300.5|700|0|-100.5|250|{flags}"),
        format!("snapshot|-i|{flags}"),
        format!("close|{flags}"),
    ];
    for expected in &expected_calls {
        assert!(
            agent_lines.iter().any(|line| line == expected),
            "missing exact agent-device call {expected:?} in:\n{}",
            agent_lines.join("\n")
        );
    }

    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_session_keeps_simulator_until_archived_and_runner_restart_clears_lease() {
    let tools = FakeDeviceTools::create();
    let mut runner = Daemon::start(runner_options_with_tools(&tools, &[]));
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
    let (s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-end-1", 0).await;

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_open, "{stderr} {open_json}");

    release(&flow, HELD_TURNS[0]);
    tokio::time::sleep(Duration::from_secs(3)).await;

    let still_active = origin_cli
        .call::<DevicesActive>(DeviceActiveParams { app: None })
        .await
        .unwrap();
    assert_eq!(
        still_active.devices.len(),
        1,
        "an idle session between turns must keep its open simulator"
    );
    assert!(!tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"));

    command::<SessionsUpdate>(
        &origin_cli,
        "archive-dev-1",
        json!({ "projectId": project.id, "sessionId": s1, "archived": true }),
    )
    .await
    .unwrap();

    wait_no_active_devices(
        &origin_cli,
        "archiving the holding session must release its open simulator",
    )
    .await;
    assert!(
        tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"),
        "expected simctl shutdown SIM-SHUTDOWN in log:\n{}\n--- origin ---\n{}\n--- runner ---\n{}",
        tools.read_log(),
        flow.daemon.output(),
        runner.output()
    );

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
    crate::support::pause::wait_for(&persisted, false).await;
    assert!(
        tools.read_log().contains("simctl shutdown SIM-BOOTED"),
        "background boot recovery must shut down persisted device lease"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ui_screenshots_do_not_extend_idle_timeout() {
    let tools = FakeDeviceTools::create();
    let runner = Daemon::start(runner_options_with_tools(
        &tools,
        &[("MINICODE_TEST_DEVICE_IDLE_MS", "500")],
    ));
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;
    set_remote_simulators(&runner_cli, true).await;

    let (_bridge_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_DEVICE_IDLE_MS", "500"),
        ],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_s1, env1) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-idle-1", 0).await;

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_open, "{stderr} {open_json}");
    let handle = open_json["device"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut shots_captured = 0u32;
    loop {
        if origin_cli
            .call::<DevicesAction>(DeviceActionParams {
                app: None,
                device: handle.clone(),
                action: DeviceActionKind::Screenshot,
            })
            .await
            .is_ok()
        {
            shots_captured += 1;
        }
        let active = origin_cli
            .call::<DevicesActive>(DeviceActiveParams { app: None })
            .await
            .unwrap();
        if active.devices.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "idle timeout must fire even while UI captures screenshots continuously"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        shots_captured >= 1,
        "test must actually capture UI screenshots while waiting for idle release"
    );
    assert!(
        tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"),
        "expected simctl shutdown SIM-SHUTDOWN in log:\n{}\n--- origin ---\n{}\n--- runner ---\n{}",
        tools.read_log(),
        flow.daemon.output(),
        runner.output()
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_remote_simulators_off_releases_remote_lease_and_keeps_local_lease() {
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
        start_held_session(&flow, &origin_cli, &project, "full-access", "dev-sw-1", 0).await;

    let (ok_open, open_json, stderr) = run_cli_json(
        &flow,
        &env1,
        &["devices", "open", "--on", "box", "--id", "SIM-SHUTDOWN"],
    );
    assert!(ok_open, "{stderr} {open_json}");

    set_remote_simulators(&runner_cli, false).await;

    wait_no_active_devices(
        &runner_cli,
        "turning remote simulators off must release a remote lease",
    )
    .await;
    assert!(
        tools.read_log().contains("simctl shutdown SIM-SHUTDOWN"),
        "expected simctl shutdown SIM-SHUTDOWN in log:\n{}\n--- origin ---\n{}\n--- runner ---\n{}",
        tools.read_log(),
        flow.daemon.output(),
        runner.output()
    );

    set_remote_simulators(&runner_cli, true).await;
    let local_open = runner_cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-BOOTED".to_owned(),
        })
        .await
        .unwrap();

    set_remote_simulators(&runner_cli, false).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let local_active = runner_cli
        .call::<DevicesActive>(DeviceActiveParams { app: None })
        .await
        .unwrap();
    assert_eq!(
        local_active.devices.len(),
        1,
        "turning remote simulators off must leave a local lease intact"
    );
    assert_eq!(local_active.devices[0].handle, local_open.device);

    let _ = runner_cli
        .call::<DevicesClose>(DeviceCloseParams {
            app: None,
            device: local_open.device,
        })
        .await
        .unwrap();
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_device_tool_does_not_block_local_job_scheduling() {
    let tools = FakeDeviceTools::create();
    let simctl_str = tools.simctl.display().to_string();
    let agent_str = tools.agent_device.display().to_string();
    let flow = Flow::with_fake(
        Fake::claude(&["jobs/held-full.jsonl"]),
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_SIMCTL_BIN", &simctl_str),
            ("MINICODE_TEST_AGENT_DEVICE_BIN", &agent_str),
            ("MINICODE_TEST_DEVICE_IDLE_MS", "300"),
        ],
    );
    let cli = flow.daemon.connect().await;
    let project = flow.open_project(&cli).await;
    let (_s1, env1) =
        start_held_session(&flow, &cli, &project, "full-access", "dev-slow-1", 0).await;

    let _opened = cli
        .call::<DevicesOpen>(DeviceOpenParams {
            app: None,
            on: None,
            cwd: None,
            udid: "SIM-SHUTDOWN".to_owned(),
        })
        .await
        .unwrap();

    fs::write(&tools.slow_shutdown_flag, b"1").unwrap();
    crate::support::pause::wait_for(&tools.shutdown_started_flag, true).await;

    let job_start = tokio::time::Instant::now();
    let (ok_job, job_out, job_err) = run_cli_args(
        &flow,
        &env1,
        &["jobs", "run", "--", "/bin/sh", "-c", "echo fast-local-job"],
    );
    assert!(ok_job, "{job_out} {job_err}");
    assert!(job_out.contains("fast-local-job"));
    assert!(
        job_start.elapsed() < Duration::from_secs(2),
        "local job should start without waiting for a 3s device shutdown (took {:?})",
        job_start.elapsed()
    );
    release(&flow, HELD_TURNS[0]);
}
