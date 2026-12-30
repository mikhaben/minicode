mod changes;
mod durable_stop_send;
mod edge_cases;
mod faults;
mod follow;
mod tree_stop;

use std::fs;
use std::time::Duration;

use minicode_protocol::remote_agents::{
    RemoteAgentLink, RemoteAgentListParams, RemoteAgentStatusParams, RemoteAgentsList,
    RemoteAgentsStatus, RemoteChildState,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use crate::flow::agents::{HELD_TURNS, release};
use crate::jobs::two_daemon::{
    agent_cli_cmd, allow_project, bridged_flow, link_cli, start_held_session,
};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::Fake;

pub(super) fn release_daemon(daemon: &Daemon, point: &str) {
    let pause = daemon.sandbox().root().join("pause");
    let _ = fs::create_dir_all(&pause);
    fs::write(pause.join(format!("{point}.release")), b"").unwrap();
}

pub(super) fn rearm_daemon(daemon: &Daemon, point: &str) {
    let pause = daemon.sandbox().root().join("pause");
    let _ = fs::remove_file(pause.join(format!("{point}.reached")));
    let _ = fs::remove_file(pause.join(format!("{point}.release")));
}

pub(super) async fn reached_daemon(daemon: &Daemon, point: &str) {
    let reached = daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{point}.reached"));
    crate::support::pause::wait_for(&reached, true).await;
}

pub(super) fn find_remote_checkout(runner: &Daemon) -> std::path::PathBuf {
    let root = runner.data_dir().join("agents").join("checkouts");
    for key_entry in fs::read_dir(&root).unwrap().flatten() {
        if key_entry.path().is_dir() {
            for slot_entry in fs::read_dir(key_entry.path()).unwrap().flatten() {
                if slot_entry.path().is_dir() {
                    return slot_entry.path();
                }
            }
        }
    }
    panic!("no remote agent checkout found under {}", root.display());
}

pub(super) async fn enable_remote_agents(runner_cli: &TestClient, limit: u32) {
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::AgentsAcceptRemote,
            value: json!(true),
        })
        .await
        .unwrap();
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::AgentsRemoteLimit,
            value: json!(limit),
        })
        .await
        .unwrap();
}

pub(super) fn run_agent_cli_json(
    flow: &crate::flow::Flow,
    env: &std::collections::BTreeMap<String, String>,
    args: &[&str],
) -> (bool, Value, String) {
    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(flow, env, &cli).args(args).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let parsed = serde_json::from_str::<Value>(&stdout).unwrap_or(Value::Null);
    let payload = parsed
        .get("result")
        .cloned()
        .unwrap_or_else(|| parsed.clone());
    let err_text = if stderr.is_empty() {
        parsed
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned()
    } else {
        stderr
    };
    (out.status.success(), payload, err_text)
}

pub(super) async fn wait_for_link(
    origin_cli: &TestClient,
    child_id: &str,
    want: impl Fn(&RemoteAgentLink) -> bool,
) -> RemoteAgentLink {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let listed = origin_cli
            .call::<RemoteAgentsList>(RemoteAgentListParams {
                app: None,
                parent_session_id: None,
                include_archived: true,
            })
            .await
            .unwrap();
        let mut last = None;
        if let Some(link) = listed.children.into_iter().find(|c| c.child_id == child_id) {
            if want(&link) {
                return link;
            }
            last = Some(link);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for remote child {child_id}; last={last:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(super) async fn wait_for_link_state(
    origin_cli: &TestClient,
    child_id: &str,
    want: impl Fn(RemoteChildState) -> bool,
) -> RemoteAgentLink {
    wait_for_link(origin_cli, child_id, |link| want(link.state)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_start_refuses_disallowed_fields_consents_and_access_modes() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl", "jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-refuse",
        0,
    )
    .await;

    let (ok, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "work",
            "--workspaceMode",
            "worktree",
        ],
    );
    assert!(!ok);
    assert!(
        stderr.contains("workspaceMode"),
        "disallowed field must be named: {stderr}"
    );

    let (ok, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "work"],
    );
    assert!(!ok);
    assert!(
        stderr.contains("project") || stderr.contains("allow"),
        "missing project consent must refuse: {stderr}"
    );

    allow_project(&origin_cli, &project.id, &runner_env).await;
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsAcceptRemote,
            value: json!(true),
        })
        .await
        .unwrap();

    let (ok, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "work"],
    );
    assert!(!ok);
    assert!(
        stderr.contains("Accept agents") || stderr.contains("accept remote agents"),
        "jobs on with agents off must still refuse agents: {stderr}"
    );

    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsAcceptRemote,
            value: json!(false),
        })
        .await
        .unwrap();
    enable_remote_agents(&runner_cli, 1).await;

    let (ok, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "work",
            "--harness",
            "codex",
        ],
    );
    assert!(!ok);
    assert!(
        stderr.contains("claude") || stderr.contains("unavailable"),
        "unavailable harness must name ready harnesses: {stderr}"
    );

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "say hello",
            "--request-id",
            "remote-start-once-1",
        ],
    );
    assert!(ok, "agents on with jobs off must allow agents: {stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(started["machine"].as_str(), Some("box"));

    let (ok_replay, replayed, _) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "say hello",
            "--request-id",
            "remote-start-once-1",
        ],
    );
    assert!(ok_replay);
    assert_eq!(replayed["sessionId"].as_str(), Some(child_id.as_str()));

    let done = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    assert!(done.remote_session_id.is_some());
    assert_eq!(
        runner_fake.starts().len(),
        1,
        "replayed start must create exactly one remote session"
    );

    let status = runner_cli
        .call::<RemoteAgentsStatus>(RemoteAgentStatusParams { app: None })
        .await
        .unwrap();
    assert!(status.accept_remote);
    assert_eq!(status.limit, 1);

    let (ok_status, mstatus, stderr) =
        run_agent_cli_json(&flow, &env, &["machines", "status", "--name", "box"]);
    assert!(ok_status, "{stderr}");
    assert_eq!(mstatus["remoteAgents"]["acceptRemote"], json!(true));
    assert_eq!(mstatus["remoteAgents"]["limit"], json!(1));
    assert!(mstatus["readyHarnesses"].is_array());

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_child_sees_uncommitted_change_and_enforces_limit_one() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/turn-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;

    fs::write(flow.project_dir.join("dirty.txt"), "uncommitted-work\n").unwrap();

    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "create-lim", 0).await;

    let (ok, first, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "first task"],
    );
    assert!(ok, "{stderr}");
    let first_id = first["sessionId"].as_str().unwrap().to_owned();

    let running =
        wait_for_link_state(&origin_cli, &first_id, |s| s == RemoteChildState::Running).await;
    assert!(running.remote_session_id.is_some());

    let child_cwd = find_remote_checkout(&runner);
    assert_eq!(
        fs::read_to_string(child_cwd.join("dirty.txt")).unwrap(),
        "uncommitted-work\n",
        "remote child worktree must receive caller's uncommitted change"
    );

    let (ok_second, _, stderr_second) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "second task",
        ],
    );
    assert!(!ok_second);
    assert!(
        stderr_second.contains("limit") || stderr_second.contains(&first_id),
        "second start at limit 1 must refuse and name running child: {stderr_second}"
    );

    release_daemon(&runner, HELD_TURNS[0]);
    let _ = wait_for_link_state(&origin_cli, &first_id, |s| s == RemoteChildState::Idle).await;
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_starts_at_limit_one_allow_at_most_one_running_child() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-race",
        0,
    )
    .await;

    let cli_a = link_cli(flow.daemon.sandbox().root());
    let cli_b = cli_a.clone();
    let mut cmd_a = agent_cli_cmd(&flow, &env, &cli_a);
    cmd_a.args([
        "sessions",
        "start",
        "--on",
        "box",
        "--prompt",
        "race A",
        "--request-id",
        "race-a",
    ]);
    let mut cmd_b = agent_cli_cmd(&flow, &env, &cli_b);
    cmd_b.args([
        "sessions",
        "start",
        "--on",
        "box",
        "--prompt",
        "race B",
        "--request-id",
        "race-b",
    ]);

    let (res_a, res_b) = tokio::join!(
        tokio::task::spawn_blocking(move || cmd_a.output().unwrap()),
        tokio::task::spawn_blocking(move || cmd_b.output().unwrap()),
    );
    let out_a = res_a.unwrap();
    let out_b = res_b.unwrap();
    let mut ids = Vec::new();
    for out in [out_a, out_b] {
        if out.status.success() {
            let v: Value = serde_json::from_slice(&out.stdout).unwrap();
            let payload = v.get("result").unwrap_or(&v);
            ids.push(payload["sessionId"].as_str().unwrap().to_owned());
        }
    }
    assert!(
        !ids.is_empty(),
        "at least one concurrent start must succeed"
    );

    if ids.len() == 2 {
        let mut running = 0;
        let mut failed = 0;
        for id in &ids {
            let link = wait_for_link_state(&origin_cli, id, |s| {
                matches!(s, RemoteChildState::Running | RemoteChildState::Failed)
            })
            .await;
            if link.state == RemoteChildState::Running {
                running += 1;
            } else if link.state == RemoteChildState::Failed {
                failed += 1;
                assert!(
                    link.last_error
                        .as_deref()
                        .is_some_and(|e| e.contains("limit")),
                    "rejected racer must report limit error: {:?}",
                    link.last_error
                );
            }
        }
        assert_eq!(running, 1, "at limit 1 only one racer may run");
        assert_eq!(failed, 1, "second racer must fail with limit error");
    }

    release_daemon(&runner, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[0]);
}
