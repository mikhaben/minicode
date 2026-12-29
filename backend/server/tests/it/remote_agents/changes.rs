use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use minicode_client::RawRequest;
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{RemoteChildState, RemoteSnapshotStatus};
use minicode_protocol::sessions::{SessionsDelete, SessionsUpdate};
use minicode_remote_agents::changes::snapshot_and_validate_turn;
use minicode_remote_agents::checkouts::CheckoutManager;
use serde_json::json;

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
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/held-full-second.jsonl"]);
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
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;

    fs::write(flow.project_dir.join("caller.txt"), "dirty-caller-1\n").unwrap();
    let head_before = run_git(&flow.project_dir, &["rev-parse", "HEAD"]);

    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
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

#[tokio::test(flavor = "multi_thread")]
async fn no_changes_creates_no_branch_and_checked_out_return_branch_gets_numbered_branch() {
    let runner_fake = Fake::claude(&[
        "jobs/turn-full.jsonl",
        "jobs/held-full.jsonl",
        "jobs/held-full-second.jsonl",
    ]);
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
        "create-branch-cas",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "no edits"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let done0 = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    assert!(
        done0.return_branch.is_none(),
        "no-changes turn must not create a return branch"
    );

    let (ok_send1, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions", "send", "--to", &child_id, "--prompt", "edit one",
        ],
    );
    assert!(ok_send1, "{stderr}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;
    let child_cwd = find_remote_checkout(&runner);
    fs::write(child_cwd.join("first.txt"), "one\n").unwrap();
    release_daemon(&runner, HELD_TURNS[0]);

    let done1 = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    let branch1 = done1
        .return_branch
        .clone()
        .expect("turn with changes must create return branch");
    run_git(&flow.project_dir, &["checkout", "-q", &branch1]);

    let (ok_send2, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions", "send", "--to", &child_id, "--prompt", "edit two",
        ],
    );
    assert!(ok_send2, "{stderr}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;
    fs::write(child_cwd.join("second.txt"), "two\n").unwrap();
    release_daemon(&runner, HELD_TURNS[1]);

    let done2 = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    let branch2 = done2
        .return_branch
        .clone()
        .expect("second turn must allocate a numbered branch when first is checked out");
    assert_ne!(branch2, branch1);
    assert!(
        branch2.ends_with("-2"),
        "checked-out return branch must fall back to -2: {branch2}"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_archived_and_deleted_while_child_works_return_branches_and_free_slots() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/held-full-second.jsonl"]);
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
        &["jobs/held-full.jsonl", "jobs/held-full-second.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},{}", HELD_TURNS[0], HELD_TURNS[1]),
        )],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;

    let (parent_a, env_a) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-arch-p",
        0,
    )
    .await;
    let (ok_a, started_a, stderr) = run_agent_cli_json(
        &flow,
        &env_a,
        &["sessions", "start", "--on", "box", "--prompt", "work a"],
    );
    assert!(ok_a, "{stderr}");
    let child_a = started_a["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_a, |s| s == RemoteChildState::Running).await;
    let wt_a = find_remote_checkout(&runner);
    fs::write(wt_a.join("from-archived-parent.txt"), "kept-a\n").unwrap();

    origin_cli
        .request(RawRequest {
            method: SessionsUpdate::NAME.to_owned(),
            params: json!({
                "projectId": project.id,
                "sessionId": parent_a,
                "archived": true,
                "stopWorking": true
            }),
            command_id: Some(minicode_kernel::CommandId("archive-parent-a".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    release_daemon(&runner, HELD_TURNS[0]);
    let archived_a =
        wait_for_link_state(&origin_cli, &child_a, |s| s == RemoteChildState::Archived).await;
    assert!(
        archived_a.return_branch.is_some(),
        "archiving parent while child works must return child's branch before releasing"
    );

    let (parent_b, env_b) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-del-p",
        1,
    )
    .await;
    let (ok_b, started_b, stderr) = run_agent_cli_json(
        &flow,
        &env_b,
        &["sessions", "start", "--on", "box", "--prompt", "work b"],
    );
    assert!(ok_b, "{stderr}");
    let child_b = started_b["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_b, |s| s == RemoteChildState::Running).await;
    let wt_b = find_remote_checkout(&runner);
    fs::write(wt_b.join("from-deleted-parent.txt"), "kept-b\n").unwrap();

    origin_cli
        .request(RawRequest {
            method: SessionsDelete::NAME.to_owned(),
            params: json!({
                "projectId": project.id,
                "sessionId": parent_b
            }),
            command_id: Some(minicode_kernel::CommandId("delete-parent-b".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    release_daemon(&runner, HELD_TURNS[1]);
    let archived_b =
        wait_for_link_state(&origin_cli, &child_b, |s| s == RemoteChildState::Archived).await;
    assert!(
        archived_b.return_branch.is_some(),
        "deleting parent while child works must still return child's branch and release slot"
    );

    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}

fn guarded_test_git() -> GitRunner {
    let mut env = EnvMap::default();
    if let Some(path) = std::env::var_os("PATH") {
        env.0.insert("PATH".into(), path);
    }
    let login = Arc::new(LoginEnvironment::inherited_only(env));
    let guard = GuardConfig {
        guard_exe: PathBuf::from(crate::support::HOST),
        admission: None,
    };
    GitRunner::with_user_umask(login, guard, 0o022)
        .unwrap()
        .without_path_refresh()
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_refuses_secret_introduced_in_merge_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let git = guarded_test_git();
    let mgr = CheckoutManager::new(tmp.path().to_path_buf(), git.clone());
    let repo = mgr.ensure_repo("ws-merge", None).await.unwrap();
    fs::write(repo.join("a.txt"), "base\n").unwrap();
    run_git(&repo, &["add", "a.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "base"]);
    let start = run_git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();

    let (_repo, wt) = mgr
        .prepare_worktree("ws-merge", None, 0, "mc/merge-test", &start)
        .await
        .unwrap();
    run_git(&wt, &["checkout", "-q", "-b", "side"]);
    fs::write(wt.join("side.txt"), "side\n").unwrap();
    run_git(&wt, &["add", "side.txt"]);
    run_git(&wt, &["commit", "-q", "-m", "side"]);

    run_git(&wt, &["checkout", "-q", "mc/merge-test"]);
    fs::write(wt.join("main.txt"), "main\n").unwrap();
    run_git(&wt, &["add", "main.txt"]);
    run_git(&wt, &["commit", "-q", "-m", "main"]);

    run_git(&wt, &["merge", "--no-ff", "--no-commit", "side"]);
    fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    run_git(&wt, &["add", ".env"]);
    run_git(&wt, &["commit", "-q", "-m", "merge with secret"]);

    let res = snapshot_and_validate_turn(
        &git,
        &mgr,
        "ws-merge",
        &wt,
        "child-merge",
        "t1",
        &start,
        std::slice::from_ref(&start),
    )
    .await
    .unwrap();
    assert_eq!(res.status, RemoteSnapshotStatus::Refused);
    assert_eq!(res.reason.as_deref(), Some("secret_file_refused"));
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_worktree_excludes_machine_local_env_file_during_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let git = guarded_test_git();
    let mgr = CheckoutManager::new(tmp.path().to_path_buf(), git.clone());
    let ws_key = "ws-local-exclude";
    let repo = mgr.ensure_repo(ws_key, None).await.unwrap();
    fs::write(repo.join("app.txt"), "v1\n").unwrap();
    run_git(&repo, &["add", "app.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "init"]);
    let start = run_git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();

    let local_dir = mgr.local_files_dir(ws_key);
    fs::create_dir_all(&local_dir).unwrap();
    fs::write(local_dir.join(".env"), "TOKEN=machine-local\n").unwrap();

    let (_repo, wt) = mgr
        .prepare_worktree(ws_key, None, 0, "mc/child-env", &start)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(wt.join(".env")).unwrap(),
        "TOKEN=machine-local\n"
    );
    let status = run_git(&wt, &["status", "--porcelain"]);
    assert!(
        status.trim().is_empty(),
        ".env must be excluded from git status in linked worktree: {status}"
    );

    fs::write(wt.join("app.txt"), "v2\n").unwrap();
    let snap = snapshot_and_validate_turn(
        &git,
        &mgr,
        ws_key,
        &wt,
        "child-env",
        "turn-1",
        &start,
        std::slice::from_ref(&start),
    )
    .await
    .unwrap();
    assert_eq!(snap.status, RemoteSnapshotStatus::Ready);
    assert_eq!(snap.changed_files, 1);
}
