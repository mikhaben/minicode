use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use minicode_kernel::GuardConfig;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::GitRunner;
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST, assert_tree_gone, parse_pids};

fn fake_runner(
    sandbox: &Sandbox,
    login_shell: bool,
    executable: &std::path::Path,
) -> (GitRunner, Option<tokio::net::UnixListener>) {
    let mut env = sandbox.env();
    env.0.insert(
        "MINICODE_GIT_BINARY".into(),
        executable.as_os_str().to_owned(),
    );
    env.0.insert("PATH".into(), "/injected/only".into());
    let (shell, listener) = if login_shell {
        let shell = sandbox.root().join("login-shell");
        std::os::unix::fs::symlink(FAKE, &shell).unwrap();
        let socket = sandbox.root().join("login.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        env.0
            .insert("MINICODE_FAKE_LOGIN_SOCKET".into(), socket.into_os_string());
        env.0.insert(
            "MINICODE_FAKE_LOGIN_COUNT".into(),
            sandbox.root().join("count").into_os_string(),
        );
        env.0.insert(
            "MINICODE_FAKE_LOGIN_INSTALL".into(),
            executable.as_os_str().to_owned(),
        );
        (Some(shell), Some(listener))
    } else {
        (None, None)
    };
    (
        GitRunner::with_user_umask(
            std::sync::Arc::new(LoginEnvironment::new(shell, true).with_inherited(env)),
            crate::support::guard(),
            0o022,
        )
        .unwrap(),
        listener,
    )
}

struct Pids(u32, u32);
impl Drop for Pids {
    fn drop(&mut self) {
        crate::support::kill(&[self.0, self.1]);
    }
}

async fn ready(listener: &tokio::net::UnixListener) -> (tokio::net::UnixStream, Pids) {
    use tokio::io::AsyncBufReadExt;
    let (stream, _) = listener.accept().await.unwrap();
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let (parent, child) = parse_pids(&line);
    let pids = Pids(parent, child);
    assert!(crate::support::alive(parent));
    assert!(crate::support::alive(child));
    (reader.into_inner(), pids)
}

#[tokio::test]
async fn git_flags_environment_and_test_path_are_preserved_without_shell_capture() {
    let sandbox = Sandbox::new();
    let exe = sandbox.root().join("git");
    std::os::unix::fs::symlink(FAKE, &exe).unwrap();
    let (runner, _) = fake_runner(&sandbox, false, &exe);
    for action in [
        "status", "commit", "push", "pull", "fetch", "clone", "checkout", "stash", "worktree",
        "grep",
    ] {
        let mut options = runner.options();
        options
            .env
            .0
            .insert("LANGUAGE".into(), "caller-language".into());
        let output = runner
            .output(sandbox.root(), &[action], options)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["args"], serde_json::json!(["--no-pager", action]));
        assert_eq!(report["env"]["PATH"], "/injected/only");
        assert_eq!(report["env"]["GIT_OPTIONAL_LOCKS"], "0");
        assert_eq!(report["env"]["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(report["env"]["LANGUAGE"], "caller-language");
        assert_eq!(report["env"]["LC_ALL"], "en_US.UTF-8");
        assert!(report["env"].get("MINICODE_COMMAND_STATUS_FD").is_none());
    }
}

#[tokio::test]
async fn missing_git_forces_one_refresh_and_preserves_input_and_callback() {
    use tokio::io::AsyncWriteExt;
    let sandbox = Sandbox::new();
    let executable = sandbox.root().join("git");
    let (runner, listener) = fake_runner(&sandbox, true, &executable);
    let listener = listener.unwrap();
    let mut o = runner.options();
    o.input = Some(b"retry-input".to_vec());
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let callback = chunks.clone();
    o.on_chunk = Some(Box::new(move |chunk| {
        callback.lock().unwrap().extend_from_slice(chunk);
        std::ops::ControlFlow::Continue(())
    }));
    let root = sandbox.root().to_owned();
    let run = tokio::spawn(async move { runner.output(&root, &["push"], o).await });
    for _ in 0..2 {
        let (mut gate, _pids) = ready(&listener).await;
        gate.write_all(b"x").await.unwrap();
        use tokio::io::AsyncReadExt;
        gate.read_to_end(&mut Vec::new()).await.unwrap();
    }
    let output = run.await.unwrap().unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["input"], serde_json::json!(b"retry-input"));
    assert_eq!(*chunks.lock().unwrap(), output.stdout);
    assert_eq!(
        std::fs::read_to_string(sandbox.root().join("count")).unwrap(),
        "2"
    );
}

#[tokio::test]
async fn cancelling_forced_refresh_cleans_capture_and_never_retries_target() {
    use tokio::io::AsyncWriteExt;
    let sandbox = Sandbox::new();
    let executable = sandbox.root().join("git");
    let (runner, listener) = fake_runner(&sandbox, true, &executable);
    let listener = listener.unwrap();
    let mut o = runner.options();
    let token = CancellationToken::new();
    o.cancel = token.clone();
    let root = sandbox.root().to_owned();
    let run = tokio::spawn(async move { runner.output(&root, &["push"], o).await });
    let (mut gate, _first) = ready(&listener).await;
    gate.write_all(b"x").await.unwrap();
    let (_gate, pids) = ready(&listener).await;
    token.cancel();
    assert!(matches!(run.await.unwrap(), Err(CommandError::Cancelled)));
    let (parent, child) = (pids.0, pids.1);
    tokio::task::spawn_blocking(move || assert_tree_gone(parent, child))
        .await
        .unwrap();
    assert!(
        !executable.exists(),
        "cancelled refresh installed/retried the tool"
    );
    assert_eq!(
        std::fs::read_to_string(sandbox.root().join("count")).unwrap(),
        "1"
    );
}

#[tokio::test]
async fn read_only_git_missing_forces_capture_but_guard_failure_does_not_refresh() {
    use tokio::io::AsyncWriteExt;
    let sandbox = Sandbox::new();
    let executable = sandbox.root().join("git");
    let (runner, listener) = fake_runner(&sandbox, true, &executable);
    let listener = listener.unwrap();
    let root = sandbox.root().to_owned();
    let options = runner.options();
    let run = tokio::spawn(async move { runner.output(&root, &["status"], options).await });
    let (mut gate, _pids) = ready(&listener).await;
    gate.write_all(b"x").await.unwrap();
    assert!(matches!(run.await.unwrap(), Err(CommandError::Missing(_))));
    assert_eq!(
        std::fs::read_to_string(sandbox.root().join("count")).unwrap(),
        "1"
    );
    std::os::unix::fs::symlink(FAKE, &executable).unwrap();
    let mut env = sandbox.env();
    env.0
        .insert("MINICODE_GIT_BINARY".into(), executable.into_os_string());
    let runner = GitRunner::with_user_umask(
        std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        GuardConfig {
            guard_exe: sandbox.root().join("missing-guard"),
            admission: None,
        },
        0o022,
    )
    .unwrap();
    assert!(matches!(
        runner
            .output(sandbox.root(), &["checkout"], runner.options())
            .await,
        Err(CommandError::Io(_))
    ));
}

#[tokio::test]
async fn absent_tool_injection_never_falls_back_to_path_and_nonzero_is_not_retried() {
    let sandbox = Sandbox::new();
    let fake = sandbox.root().join("git");
    std::os::unix::fs::symlink(FAKE, &fake).unwrap();
    let mut env = sandbox.env();
    env.0
        .insert("PATH".into(), sandbox.root().as_os_str().to_owned());
    let runner = GitRunner::with_user_umask(
        std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        crate::support::guard(),
        0o022,
    )
    .unwrap();
    let error = runner
        .output(sandbox.root(), &["status"], runner.options())
        .await
        .unwrap_err();
    assert!(matches!(error, CommandError::Io(_)));
    assert!(error.to_string().contains("MINICODE_GIT_BINARY"));
    let (runner, _) = fake_runner(&sandbox, false, &fake);
    let mut options = runner.options();
    options
        .env
        .0
        .insert("MINICODE_FAKE_COMMAND_EXIT".into(), "7".into());
    assert_eq!(
        runner
            .output(sandbox.root(), &["status"], options)
            .await
            .unwrap()
            .code,
        Some(7)
    );
    let mut options = runner.options();
    options.max_bytes = 1;
    assert!(
        runner
            .checked(sandbox.root(), &["status"], options)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn isolated_real_git_preserves_ordered_prefix_and_refuses_network_or_remote_helpers() {
    let fixture = Repository::new().await;
    let content = (0..12000)
        .map(|line| format!("line {line}\n"))
        .collect::<String>();
    fixture.commit_file(content.as_bytes()).await;
    let mut options = fixture.runner.options();
    options.max_bytes = 24576;
    let output = fixture
        .runner
        .output(&fixture.root, &["show", "HEAD:file.txt"], options)
        .await
        .unwrap();
    assert!(output.truncated);
    assert_eq!(output.stdout, content.as_bytes()[..24576]);
    assert!(
        fixture
            .runner
            .text(&fixture.root, &["rev-parse", "HEAD"])
            .await
            .is_some()
    );
    for remote in [
        "https://example.invalid/no-network",
        "ext::not-an-authorized-helper",
    ] {
        let result = fixture
            .runner
            .output(
                &fixture.root,
                &["ls-remote", remote],
                fixture.runner.options(),
            )
            .await
            .unwrap();
        assert_ne!(result.code, Some(0));
        assert!(result.stderr.contains("not allowed"), "{}", result.stderr);
    }
    assert_eq!(
        fixture.git(&["config", "--get", "credential.helper"]).await,
        "\n"
    );
    assert!(fixture.bare.starts_with(fixture.sandbox.root()));
}

#[tokio::test]
async fn checkout_files_keep_the_user_umask_when_daemon_mask_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Repository::new().await;
    let revision = fixture.commit_file(b"checkout\n").await;
    std::fs::remove_file(fixture.root.join("file.txt")).unwrap();
    let env = fixture.env.clone();
    let cwd = fixture.root.clone();
    let output = tokio::task::spawn_blocking(move || {
        let mut command = std::process::Command::new(FAKE);
        command
            .env_clear()
            .envs(env.0)
            .current_dir(&cwd)
            .args([
                "proc",
                "checkout-mask",
                HOST,
                cwd.to_str().unwrap(),
                &revision,
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::metadata(fixture.root.join(".daemon-private"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(fixture.root.join("file.txt"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    assert_eq!(
        fixture.env.0.get(OsStr::new("MINICODE_GIT_BINARY")),
        Some(&PathBuf::from("/usr/bin/git").into_os_string())
    );
}

#[test]
fn production_constructor_refuses_absent_capture_instead_of_defaulting_to_022() {
    assert!(
        minicode_platform::process::user_umask().is_none(),
        "test process must not change its global umask"
    );
    let sandbox = Sandbox::new();
    let result = GitRunner::new(
        std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(sandbox.env())),
        crate::support::guard(),
    );
    let Err(error) = result else {
        panic!("missing capture was accepted")
    };
    assert!(error.to_string().contains("not captured"));
}
