use std::ffi::OsString;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use minicode_kernel::GuardConfig;
use minicode_platform::process::command::{CommandError, RunOptions, run_command};
use tokio_util::sync::CancellationToken;

use crate::support::sandbox::Sandbox;
use crate::support::{assert_tree_gone, fake_exe, parse_pids};

const OUTPUT_BYTES: usize = 16 * 1024 * 1024;

fn options(sandbox: &Sandbox, guarded: bool) -> RunOptions {
    RunOptions {
        input: None,
        max_bytes: OUTPUT_BYTES,
        env: sandbox.env(),
        cancel: CancellationToken::new(),
        guard: guarded.then(crate::support::guard),
        user_umask: 0o022,
        on_chunk: None,
    }
}

fn args(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

#[tokio::test]
async fn target_enoent_is_missing_but_missing_guard_and_cwd_are_io() {
    let sandbox = Sandbox::new();
    for guarded in [false, true] {
        let mut o = options(&sandbox, guarded);
        let callbacks = Arc::new(Mutex::new(0));
        let seen = callbacks.clone();
        o.input = Some(b"unused input".to_vec());
        o.on_chunk = Some(Box::new(move |_| {
            *seen.lock().unwrap() += 1;
            ControlFlow::Continue(())
        }));
        let target = sandbox.root().join("absent");
        let error = match run_command(target.as_os_str(), sandbox.root(), &[], &mut o).await {
            Err(error) => error,
            Ok(output) => {
                panic!("guarded={guarded}, target={target:?}: expected Missing, got Ok({output:?})")
            }
        };
        assert!(
            matches!(error, CommandError::Missing(_)),
            "guarded={guarded}, target={target:?}: {error:?}"
        );
        assert_eq!(o.input.as_deref(), Some(b"unused input".as_slice()));
        assert_eq!(*callbacks.lock().unwrap(), 0);
        let error = run_command(
            fake_exe().as_os_str(),
            &sandbox.root().join("absent-cwd"),
            &[],
            &mut o,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, CommandError::Io(_)));
    }
    let mut o = options(&sandbox, true);
    o.guard = Some(GuardConfig {
        guard_exe: sandbox.root().join("absent-guard"),
        admission: None,
    });
    assert!(matches!(
        run_command(fake_exe().as_os_str(), sandbox.root(), &[], &mut o).await,
        Err(CommandError::Io(_))
    ));
}

#[tokio::test]
async fn target_exiting_127_is_an_ordinary_exit_in_both_modes() {
    let sandbox = Sandbox::new();
    let tool = sandbox.root().join("runner-tool");
    std::os::unix::fs::symlink(fake_exe(), &tool).unwrap();
    for guarded in [false, true] {
        let mut o = options(&sandbox, guarded);
        o.env
            .0
            .insert("MINICODE_FAKE_COMMAND_EXIT".into(), "127".into());
        let result = run_command(tool.as_os_str(), sandbox.root(), &[], &mut o).await;
        assert!(
            matches!(&result, Ok(output) if output.code == Some(127)),
            "guarded={guarded}: {result:?}"
        );
    }
}

#[tokio::test]
async fn guard_without_startup_receipt_is_io_never_missing() {
    let sandbox = Sandbox::new();
    let mut o = options(&sandbox, true);
    o.guard = Some(GuardConfig {
        guard_exe: fake_exe(),
        admission: None,
    });
    assert!(matches!(
        run_command(fake_exe().as_os_str(), sandbox.root(), &[], &mut o).await,
        Err(CommandError::Io(_))
    ));
}

#[tokio::test]
async fn stdin_and_both_output_pipes_make_progress_concurrently() {
    let sandbox = Sandbox::new();
    for guarded in [false, true] {
        let mut o = options(&sandbox, guarded);
        o.input = Some(vec![b'i'; 1024 * 1024]);
        let got = run_command(
            fake_exe().as_os_str(),
            sandbox.root(),
            &args(&["proc", "output", "1048576", "1048576"]),
            &mut o,
        )
        .await
        .unwrap();
        assert_eq!(got.code, Some(0));
        assert_eq!(&got.stdout[..1024 * 1024], vec![b'x'; 1024 * 1024]);
        assert_eq!(&got.stdout[1024 * 1024..], b"input=1048576\n");
        assert_eq!(got.stderr, "e".repeat(1024 * 1024));
    }
}

#[tokio::test]
async fn callback_sees_only_retained_prefix_and_stderr_has_a_typed_cap() {
    let sandbox = Sandbox::new();
    for guarded in [false, true] {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let callback = seen.clone();
        let mut o = options(&sandbox, guarded);
        o.max_bytes = 1024;
        o.on_chunk = Some(Box::new(move |chunk| {
            callback.lock().unwrap().extend_from_slice(chunk);
            ControlFlow::Continue(())
        }));
        let got = run_command(
            fake_exe().as_os_str(),
            sandbox.root(),
            &args(&["proc", "output", "1048576", "0"]),
            &mut o,
        )
        .await
        .unwrap();
        assert!(got.truncated);
        assert_eq!(got.stdout, vec![b'x'; 1024]);
        assert_eq!(*seen.lock().unwrap(), got.stdout);
        let mut o = options(&sandbox, guarded);
        let error = run_command(
            fake_exe().as_os_str(),
            sandbox.root(),
            &args(&["proc", "output", "0", "8388609"]),
            &mut o,
        )
        .await
        .unwrap_err();
        let CommandError::Limit(limit) = error else {
            panic!("guarded={guarded}: {error}")
        };
        assert_eq!(limit.name, "command_stderr_bytes");
        assert_eq!(limit.limit, 8 * 1024 * 1024);
        assert!(limit.actual > limit.limit);
    }
}

async fn active_tree(guarded: bool, cancel: bool) {
    let sandbox = Sandbox::new();
    let (ready, started) = tokio::sync::oneshot::channel();
    let mut ready = Some(ready);
    let mut pending = Vec::new();
    let mut o = options(&sandbox, guarded);
    let token = o.cancel.clone();
    o.input = Some(vec![b'i'; 1024 * 1024]);
    o.on_chunk = Some(Box::new(move |chunk| {
        pending.extend_from_slice(chunk);
        if pending.ends_with(b"\n")
            && let Some(ready) = ready.take()
        {
            let _ = ready.send(parse_pids(std::str::from_utf8(&pending).unwrap()));
        }
        ControlFlow::Continue(())
    }));
    let root = sandbox.root().to_owned();
    let task = tokio::spawn(async move {
        run_command(
            fake_exe().as_os_str(),
            &root,
            &args(&["proc", "tree"]),
            &mut o,
        )
        .await
    });
    let (parent, child) = started.await.unwrap();
    assert!(crate::support::alive(parent));
    assert!(crate::support::alive(child));
    if cancel {
        token.cancel();
        assert!(matches!(task.await.unwrap(), Err(CommandError::Cancelled)));
    } else {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
    tokio::task::spawn_blocking(move || assert_tree_gone(parent, child))
        .await
        .unwrap();
}

#[tokio::test]
async fn cancellation_during_blocked_input_cleans_direct_and_guarded_trees() {
    active_tree(false, true).await;
    active_tree(true, true).await;
}

#[tokio::test]
async fn dropping_active_command_cleans_direct_and_guarded_trees() {
    active_tree(false, false).await;
    active_tree(true, false).await;
}

#[tokio::test]
async fn callback_cancellation_wins_over_simultaneous_stdout_overflow() {
    let sandbox = Sandbox::new();
    let mut o = options(&sandbox, false);
    o.max_bytes = 1;
    let token = o.cancel.clone();
    o.on_chunk = Some(Box::new(move |_| {
        token.cancel();
        ControlFlow::Continue(())
    }));
    assert!(matches!(
        run_command(
            fake_exe().as_os_str(),
            sandbox.root(),
            &args(&["proc", "output", "1048576", "0"]),
            &mut o
        )
        .await,
        Err(CommandError::Cancelled)
    ));
}

#[tokio::test]
async fn supplied_mask_is_child_only_for_direct_and_guarded_commands() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    for guarded in [false, true] {
        for mask in [0o022, 0o077] {
            let path = sandbox.root().join(format!("mask-{guarded}-{mask}"));
            let mut o = options(&sandbox, guarded);
            o.user_umask = mask;
            let words = vec!["proc".into(), "mask".into(), path.clone().into_os_string()];
            assert_eq!(
                run_command(fake_exe().as_os_str(), sandbox.root(), &words, &mut o)
                    .await
                    .unwrap()
                    .code,
                Some(0)
            );
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o666 & !mask
            );
        }
    }
    let mut o = options(&sandbox, false);
    o.user_umask = 0o1000;
    assert!(matches!(
        run_command(fake_exe().as_os_str(), sandbox.root(), &[], &mut o).await,
        Err(CommandError::Io(_))
    ));
}

#[tokio::test]
async fn target_permission_failure_is_io_and_early_stdin_close_is_ignored() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let invalid = sandbox.root().join("not-an-executable");
    std::fs::write(&invalid, b"non-executable fixture").unwrap();
    std::fs::set_permissions(&invalid, std::fs::Permissions::from_mode(0o600)).unwrap();
    for guarded in [false, true] {
        let mut o = options(&sandbox, guarded);
        let result = run_command(invalid.as_os_str(), sandbox.root(), &[], &mut o).await;
        assert!(
            matches!(result, Err(CommandError::Io(_))),
            "guarded={guarded}, target={invalid:?}: {result:?}"
        );
        let mut o = options(&sandbox, guarded);
        o.input = Some(vec![0; 1024 * 1024]);
        let path = sandbox.root().join(format!("early-{guarded}"));
        let output = run_command(
            fake_exe().as_os_str(),
            sandbox.root(),
            &["proc".into(), "mask".into(), path.into_os_string()],
            &mut o,
        )
        .await
        .unwrap();
        assert_eq!(output.code, Some(0));
    }
}

#[test]
fn exited_unreaped_direct_group_preserves_the_typed_stderr_limit() {
    use std::process::{Child, Stdio};
    struct Holder {
        child: Option<Child>,
        release: PathBuf,
    }
    impl Drop for Holder {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.release, b"");
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let sandbox = Sandbox::new();
    let point = "command.direct.before_cleanup_signal";
    let dir = sandbox.root().join("pause");
    let child = sandbox
        .command(fake_exe())
        .args(["proc", "capped-stderr-runner"])
        .env("MINICODE_TEST_FAULT", "command.direct.exit_before_cleanup")
        .env("MINICODE_TEST_PAUSE", point)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut holder = Holder {
        child: Some(child),
        release: dir.join(format!("{point}.release")),
    };
    crate::support::wait_for_file(&dir.join(format!("{point}.reached")));
    let observation = std::fs::read_to_string(sandbox.root().join("command-owned-exit")).unwrap();
    let mut fields = observation.split_whitespace();
    let target: u32 = fields.next().unwrap().parse().unwrap();
    assert!(target > 1);
    assert_eq!(
        fields.next(),
        Some("0"),
        "WNOWAIT did not observe normal child exit"
    );
    assert!(
        !crate::support::alive(target),
        "observed exited child still runs"
    );
    assert!(
        holder.child.as_mut().unwrap().try_wait().unwrap().is_none(),
        "process owner exited before cleanup release"
    );
    std::fs::write(&holder.release, b"").unwrap();
    let output = holder.child.take().unwrap().wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "exited-but-unreaped direct cleanup lost the stderr limit: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

struct PausedOwner {
    child: Option<std::process::Child>,
    release: PathBuf,
    victims: Vec<u32>,
}

impl Drop for PausedOwner {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.release, b"");
        crate::support::kill(&self.victims);
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn already_exited_leader_still_cleans_its_live_same_group_child() {
    use std::process::Stdio;
    let sandbox = Sandbox::new();
    let point = "command.direct.before_cleanup_signal";
    let group_file = sandbox.root().join("sleeper-group");
    let child = sandbox
        .command(fake_exe())
        .args(["proc", "exited-leader-runner"])
        .env("MINICODE_TEST_FAULT", "command.direct.exit_before_cleanup")
        .env("MINICODE_TEST_PAUSE", point)
        .env("MINICODE_FAKE_GROUP_FILE", &group_file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = PausedOwner {
        child: Some(child),
        release: sandbox
            .root()
            .join("pause")
            .join(format!("{point}.release")),
        victims: Vec::new(),
    };
    crate::support::wait_for_file(
        &sandbox
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    let (leader, child) =
        parse_pids(&std::fs::read_to_string(sandbox.root().join("command-tree-pids")).unwrap());
    owner.victims = vec![leader, child];
    assert_eq!(
        std::fs::read_to_string(sandbox.root().join("command-owned-exit")).unwrap(),
        format!("{leader} 0\n")
    );
    assert!(!crate::support::alive(leader));
    assert!(crate::support::alive(child));
    assert_eq!(
        std::fs::read_to_string(group_file).unwrap(),
        format!("{child} {leader}\n")
    );
    assert!(owner.child.as_mut().unwrap().try_wait().unwrap().is_none());
    std::fs::write(&owner.release, b"").unwrap();
    let output = owner.child.take().unwrap().wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    crate::support::assert_tree_gone(leader, child);
    owner.victims.clear();
}

#[test]
fn cancellation_while_awaiting_owned_child_exit_cleans_and_reaps() {
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixListener;
    use std::process::Stdio;
    let sandbox = Sandbox::new();
    let socket = sandbox.root().join("cancel.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let point = "command.wait.before_notification";
    let child = sandbox
        .command(fake_exe())
        .args(["proc", "cancel-exit-wait-runner"])
        .env("MINICODE_TEST_FAULT", "command.wait.observe_pending")
        .env("MINICODE_TEST_PAUSE", point)
        .env("MINICODE_FAKE_CANCEL_SOCKET", &socket)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = PausedOwner {
        child: Some(child),
        release: sandbox
            .root()
            .join("pause")
            .join(format!("{point}.release")),
        victims: Vec::new(),
    };
    let (mut control, _) = listener.accept().unwrap();
    let mut ready = String::new();
    std::io::BufReader::new(&mut control)
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");
    crate::support::wait_for_file(
        &sandbox
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    let target: u32 = std::fs::read_to_string(sandbox.root().join("command-wait-pending"))
        .unwrap()
        .parse()
        .unwrap();
    owner.victims = vec![target];
    assert!(crate::support::alive(target));
    assert!(owner.child.as_mut().unwrap().try_wait().unwrap().is_none());
    control.write_all(b"x").unwrap();
    std::fs::write(&owner.release, b"").unwrap();
    let output = owner.child.take().unwrap().wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(crate::support::gone_within(
        target,
        crate::support::GONE_WITHIN
    ));
    owner.victims.clear();
}

#[tokio::test]
async fn a_descendant_holding_stdout_never_hangs_a_direct_command() {
    let sandbox = Sandbox::new();
    let pid_file = sandbox.root().join("background.pid");
    let script = format!(
        "/bin/sleep 3600 & echo $! > {}; echo started",
        pid_file.display()
    );
    let mut o = options(&sandbox, false);
    let words = args(&["-c", &script]);
    let run = run_command("/bin/sh".as_ref(), sandbox.root(), &words, &mut o);
    let result = tokio::time::timeout(std::time::Duration::from_secs(20), run).await;
    let background: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let left = !crate::support::gone_within(background, crate::support::GONE_WITHIN);
    crate::support::kill(&[background]);
    let output = result
        .expect("the command hung on its descendant's stdout")
        .unwrap();
    assert_eq!(output.code, Some(0));
    assert_eq!(output.stdout, b"started\n");
    assert!(!left, "the background job outlived its command");
}

#[tokio::test]
async fn a_drain_kill_is_not_repeated_while_another_group_member_is_unreaped() {
    use std::os::unix::process::CommandExt;

    struct Member(std::process::Child);
    impl Drop for Member {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let sandbox = Sandbox::new();
    let release = sandbox.root().join("release");
    assert!(
        sandbox
            .command("/usr/bin/mkfifo")
            .args(["-m", "600"])
            .arg(&release)
            .status()
            .unwrap()
            .success()
    );
    let mut release_pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&release)
        .unwrap();
    let (send_pid, receive_pid) = tokio::sync::oneshot::channel();
    let mut send_pid = Some(send_pid);
    let mut prefix = Vec::new();
    let mut o = options(&sandbox, false);
    o.on_chunk = Some(Box::new(move |chunk| {
        prefix.extend_from_slice(chunk);
        if let Some(end) = prefix.iter().position(|byte| *byte == b'\n')
            && let Some(sender) = send_pid.take()
        {
            let pid: i32 = std::str::from_utf8(&prefix[..end])
                .unwrap()
                .parse()
                .unwrap();
            sender.send(pid).unwrap();
        }
        ControlFlow::Continue(())
    }));
    let words = args(&[
        "-c",
        "echo $$; read release < \"$1\"; /bin/sleep 3600 & echo started",
        "direct-drain",
        release.to_str().unwrap(),
    ]);
    let run = run_command("/bin/sh".as_ref(), sandbox.root(), &words, &mut o);
    let hold_member = async {
        let raw = receive_pid.await.unwrap();
        let member = Member(
            sandbox
                .command("/bin/sleep")
                .arg("3600")
                .process_group(raw)
                .spawn()
                .unwrap(),
        );
        std::io::Write::write_all(&mut release_pipe, b"go\n").unwrap();
        (raw, member)
    };
    let (result, (pid, member)) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(run, hold_member)
    })
    .await
    .expect("the direct command did not drain and reap");
    let output = result.expect("the drain's successful group kill was repeated");
    assert_eq!(output.code, Some(0));
    assert_eq!(output.stdout, format!("{pid}\nstarted\n").as_bytes());
    assert!(crate::support::gone_within(
        member.0.id(),
        crate::support::GONE_WITHIN
    ));
}
