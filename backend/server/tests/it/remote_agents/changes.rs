use std::fs;
use std::process::Command;

use minicode_protocol::remote_agents::RemoteChildState;

use super::{
    enable_remote_agents, find_remote_checkout, release_daemon, run_agent_cli_json,
    wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::jobs::two_daemon::{allow_project, bridged_flow, run_git, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn remote_child_changes_return_without_touching_dirty_origin_and_refuse_deleted_secret() {
    let runner_fake = Fake::claude(&["agents/operator.jsonl", "agents/operator.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!("{},{}", HELD_TURNS[0], HELD_TURNS[1]),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;

    fs::write(flow.project_dir.join("caller.txt"), "dirty-caller-1\n").unwrap();
    let head_before = run_git(&flow.project_dir, &["rev-parse", "HEAD"]);

    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-changes",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "edit file"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    fs::write(flow.project_dir.join("caller.txt"), "dirty-caller-edited\n").unwrap();

    let child_cwd = find_remote_checkout(&runner);
    fs::write(child_cwd.join("from-remote.txt"), "remote-change-1\n").unwrap();
    release_daemon(&runner, HELD_TURNS[0]);

    let done = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    let branch = done
        .return_branch
        .clone()
        .expect("changed turn must return a branch on origin");
    assert_eq!(
        run_git(&flow.project_dir, &["rev-parse", "HEAD"]),
        head_before,
        "fetching returned branch must not touch caller HEAD"
    );
    assert_eq!(
        fs::read_to_string(flow.project_dir.join("caller.txt")).unwrap(),
        "dirty-caller-edited\n",
        "fetching returned branch must not touch caller working files"
    );
    assert!(!flow.project_dir.join("from-remote.txt").exists());

    let diff_out = Command::new("git")
        .current_dir(&flow.project_dir)
        .args([
            "diff",
            "--binary",
            &format!("{}..{}", done.start_commit, branch),
        ])
        .output()
        .unwrap();
    assert!(diff_out.status.success());
    let mut apply = Command::new("git")
        .current_dir(&flow.project_dir)
        .args(["apply"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    apply
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&diff_out.stdout)
        .unwrap();
    assert!(apply.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(flow.project_dir.join("from-remote.txt")).unwrap(),
        "remote-change-1\n"
    );
    assert_eq!(
        fs::read_to_string(flow.project_dir.join("caller.txt")).unwrap(),
        "dirty-caller-edited\n"
    );

    let (ok_send, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--prompt",
            "second turn with secret commit then delete",
        ],
    );
    assert!(ok_send, "{stderr}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    fs::write(child_cwd.join(".env"), "API_KEY=secret\n").unwrap();
    run_git(&child_cwd, &["add", "-A"]);
    run_git(&child_cwd, &["commit", "-q", "-m", "add secret"]);
    fs::remove_file(child_cwd.join(".env")).unwrap();
    run_git(&child_cwd, &["add", "-A"]);
    run_git(&child_cwd, &["commit", "-q", "-m", "delete secret"]);
    release_daemon(&runner, HELD_TURNS[1]);

    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    let (ok_get, got_secret, stderr_get) =
        run_agent_cli_json(&flow, &env, &["sessions", "get", "--sessionId", &child_id]);
    assert!(ok_get, "{stderr_get}");
    assert!(
        got_secret["lastError"]
            .as_str()
            .is_some_and(|e| e.contains("secret") || e.contains(".env")),
        "a secret committed and deleted in turn history must be refused: {:?}",
        got_secret["lastError"]
    );

    release(&flow, HELD_TURNS[0]);
}
