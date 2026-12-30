use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_kernel::EnvMap;
use minicode_kernel::ManualClock;
use minicode_kernel::ProcessIdentity;
use minicode_platform::process::binaries::resolve_named;
use minicode_platform::process::{CommandSpec, ExitInfo, LoginEnvironment, SupervisedChild};

use crate::support::guard;
use crate::support::sandbox::Sandbox;
use crate::support::{GONE_WITHIN, fake_exe, gone_within, guard_exe, parse_pids};

fn guarded(sandbox: &Sandbox, program: impl AsRef<Path>, args: &[&str]) -> SupervisedChild {
    let spec = CommandSpec {
        program: program.as_ref().to_owned(),
        args: args.iter().map(OsString::from).collect(),
        cwd: sandbox.root().to_owned(),
        env: sandbox.env(),
    };
    minicode_platform::process::spawn(spec, &guard()).unwrap()
}

async fn guarded_tree(sandbox: &Sandbox, flags: &[&str]) -> (SupervisedChild, u32, u32) {
    use tokio::io::AsyncBufReadExt;

    let mut args = vec!["proc", "tree"];
    args.extend(flags);
    let mut child = guarded(sandbox, fake_exe(), &args);
    let mut line = String::new();
    tokio::io::BufReader::new(&mut child.stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    let (target, grandchild) = parse_pids(&line);
    (child, target, grandchild)
}

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[tokio::test]
async fn stdio_and_exit_code_pass_through_the_guard() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let sandbox = Sandbox::new();
    let mut child = guarded(
        &sandbox,
        "/bin/sh",
        &["-c", "read line; echo \"got $line\"; exit 7"],
    );
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"ping\n").await.unwrap();
    drop(stdin);
    let mut output = String::new();
    child.stdout.read_to_string(&mut output).await.unwrap();
    assert_eq!(output, "got ping\n");
    let exit = child.wait().await;
    assert_eq!(
        exit,
        ExitInfo {
            code: Some(7),
            signal: None
        }
    );
}

#[tokio::test]
async fn death_by_signal_passes_through_the_guard() {
    let sandbox = Sandbox::new();
    let mut child = guarded(&sandbox, "/bin/sh", &["-c", "kill -TERM $$"]);
    let exit = child.wait().await;
    assert_eq!(exit.signal, Some(libc::SIGTERM));
    assert_eq!(exit.code, None);
}

#[tokio::test]
async fn terminate_kills_a_grandchild_that_ignores_sigterm() {
    let sandbox = Sandbox::new();
    let (mut child, target, grandchild) = guarded_tree(&sandbox, &["--ignore-term"]).await;
    child.terminate().await;
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    assert!(
        gone_within(grandchild, GONE_WITHIN),
        "grandchild {grandchild} survived"
    );
}

#[tokio::test]
async fn terminate_kills_a_setsid_grandchild_that_ignores_sigterm() {
    let sandbox = Sandbox::new();
    let (mut child, target, grandchild) =
        guarded_tree(&sandbox, &["--setsid", "--ignore-term"]).await;
    child.terminate().await;
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    assert!(
        gone_within(grandchild, GONE_WITHIN),
        "grandchild {grandchild} survived"
    );
}

#[tokio::test]
async fn dropping_the_child_stops_its_tree() {
    let sandbox = Sandbox::new();
    let (child, target, grandchild) = guarded_tree(&sandbox, &["--setsid", "--ignore-term"]).await;
    drop(child);
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    assert!(
        gone_within(grandchild, GONE_WITHIN),
        "grandchild {grandchild} survived"
    );
}

fn sigkilled_parent(flags: &[&str]) -> (u32, u32) {
    use std::os::unix::process::ExitStatusExt;

    let sandbox = Sandbox::new();
    let output = sandbox
        .command(fake_exe())
        .args(["proc", "parent"])
        .arg(guard_exe())
        .args(flags)
        .output()
        .unwrap();
    assert_eq!(output.status.signal(), Some(9), "{output:?}");
    parse_pids(&String::from_utf8(output.stdout).unwrap())
}

#[test]
fn guard_stops_the_tree_when_its_parent_is_sigkilled() {
    let (target, grandchild) = sigkilled_parent(&[]);
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    assert!(
        gone_within(grandchild, GONE_WITHIN),
        "grandchild {grandchild} survived"
    );
}

#[test]
fn guard_stops_the_setsid_grandchild_of_a_harness_that_exits_on_eof() {
    let (target, grandchild) = sigkilled_parent(&["--exit-on-eof"]);
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    if !gone_within(grandchild, GONE_WITHIN) {
        crate::support::kill(&[grandchild]);
        panic!("grandchild {grandchild} survived");
    }
}

#[test]
fn unguarded_tree_outlives_its_sigkilled_parent() {
    let (target, grandchild) = sigkilled_parent(&["--unguarded"]);
    let survived = !gone_within(grandchild, GONE_WITHIN);
    crate::support::kill(&[target, grandchild]);
    assert!(survived, "the unguarded grandchild died on its own");
}

#[tokio::test]
async fn kill_if_same_needs_the_recorded_start_time() {
    let sandbox = Sandbox::new();
    let (mut child, target, grandchild) =
        guarded_tree(&sandbox, &["--setsid", "--ignore-term"]).await;
    let identity = child.identity().clone();
    assert_eq!(identity.pgid, identity.pid);
    assert_eq!(
        minicode_platform::process::started_at(identity.pid).as_deref(),
        Some(identity.started_at.as_str())
    );

    let reused = ProcessIdentity {
        started_at: format!("{}-other", identity.started_at),
        ..identity.clone()
    };
    assert!(!minicode_platform::process::kill_if_same(&reused).unwrap());
    assert!(
        !gone_within(grandchild, Duration::from_millis(200)),
        "a mismatched start time still killed the tree"
    );

    assert!(minicode_platform::process::kill_if_same(&identity).unwrap());
    assert!(gone_within(target, GONE_WITHIN), "tree {target} survived");
    assert!(
        gone_within(grandchild, GONE_WITHIN),
        "grandchild {grandchild} survived"
    );
    assert_eq!(child.wait().await.signal, Some(9));
}

#[tokio::test(start_paused = true)]
async fn login_environment_takes_the_shells_path_and_refreshes_after_five_seconds() {
    async fn read(login: &LoginEnvironment, count: &Path, expected: &str) -> EnvMap {
        let wait = crate::support::WAIT;
        let cancel = tokio_util::sync::CancellationToken::new();
        let stop = cancel.clone();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (entered, ready) = tokio::sync::oneshot::channel();
        let holding = tokio::task::spawn_blocking(move || {
            let _ = entered.send(());
            let expired =
                held.recv_timeout(wait) == Err(std::sync::mpsc::RecvTimeoutError::Timeout);
            if expired {
                stop.cancel();
            }
            expired
        });
        ready.await.unwrap();
        let result = login.get_cancellable(&cancel).await;
        drop(release);
        let expired = holding.await.unwrap();
        let timed_out = login.login_path_timed_out().await;
        let starts = std::fs::read_to_string(count);
        assert!(
            !expired,
            "login capture exceeded {wait:?} wall time: result={result:?}, login_shell_timed_out={timed_out}, shell_starts={starts:?}"
        );
        let env = result.unwrap();
        let path = env
            .0
            .get(&OsString::from("PATH"))
            .unwrap()
            .to_string_lossy();
        assert!(
            !timed_out && path.starts_with(expected),
            "login capture reason={}, expected prefix={expected:?}, PATH={path:?}, shell_starts={starts:?}",
            if timed_out {
                "login_shell_timeout"
            } else {
                "missing_or_unexpected_login_path"
            }
        );
        env
    }

    let sandbox = Sandbox::new();
    let count = sandbox.root().join("count");
    let shell = write_script(
        sandbox.root(),
        "fake-shell",
        &format!(
            "n=0\n[ -f '{count}' ] && read n < '{count}'\nn=$((n + 1))\necho \"$n\" > '{count}'\n\
             echo __MINICODE_LOGIN_ENV_BEGIN__\n\
             echo \"PATH=/fake/$n\"\necho \"XAI_API_KEY=key-$n\"\necho NOT_A_LOGIN_KEY=leaked\n\
             echo GROK_CODE_XAI_API_KEY=\necho __MINICODE_LOGIN_ENV_END__\n",
            count = count.display()
        ),
    );
    let time = ManualClock::new(1_000_000);
    let inherited = EnvMap(
        [
            ("PATH", "/parent/bin"),
            ("HOME", "/fixture"),
            ("XAI_API_KEY", "own-key"),
        ]
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect(),
    );
    let login =
        LoginEnvironment::with_clock(Some(shell), true, time.clock()).with_inherited(inherited);
    let first = read(&login, &count, "/fake/1:/parent/bin:/fixture/.local/bin:").await;
    let value = |key: &str| first.0.get(&OsString::from(key)).cloned();
    assert_eq!(value("XAI_API_KEY"), Some("own-key".into()));
    assert_eq!(value("NOT_A_LOGIN_KEY"), None);
    assert_eq!(value("LANG"), Some("en_US.UTF-8".into()));

    time.set_ms(1_004_999);
    read(&login, &count, "/fake/1:").await;
    assert_eq!(std::fs::read_to_string(&count).unwrap().trim(), "1");

    time.set_ms(1_005_000);
    read(&login, &count, "/fake/2:").await;

    time.set_ms(1_004_000);
    read(&login, &count, "/fake/3:").await;
}

#[tokio::test(start_paused = true)]
async fn login_shell_that_hangs_is_killed_after_five_seconds() {
    let sandbox = Sandbox::new();
    let background = sandbox.root().join("background");
    let shell = write_script(
        sandbox.root(),
        "hanging-shell",
        &format!(
            "/bin/sleep 30 &\necho $! > '{}'\necho PATH=/never\nwait\n",
            background.display()
        ),
    );
    let inherited = EnvMap(
        [(OsString::from("PATH"), OsString::from("/parent/bin"))]
            .into_iter()
            .collect(),
    );
    let login = LoginEnvironment::new(Some(shell), true).with_inherited(inherited);
    let started = tokio::time::Instant::now();
    let reading = tokio::spawn(async move { login.get().await });
    let written = background.clone();
    tokio::task::spawn_blocking(move || {
        crate::support::wait_for_file(&written);
        while !std::fs::read_to_string(&written).unwrap().ends_with('\n') {
            std::thread::sleep(Duration::from_millis(10));
        }
    })
    .await
    .unwrap();
    let env = reading.await.unwrap();
    let elapsed = started.elapsed();
    assert!(
        (Duration::from_secs(5)..Duration::from_secs(6)).contains(&elapsed),
        "the login shell read ended after {elapsed:?}"
    );
    let path = env.0.get(&OsString::from("PATH")).unwrap();
    assert!(
        path.to_string_lossy().starts_with("/parent/bin:"),
        "the hanging shell's PATH was taken: {path:?}"
    );
    let sleeper: u32 = std::fs::read_to_string(&background)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        gone_within(sleeper, GONE_WITHIN),
        "the login shell's background job {sleeper} survived"
    );
}

fn login_shell_outcome(test_mode: bool) -> (bool, bool) {
    let sandbox = Sandbox::new();
    let marker = sandbox.root().join("ran");
    let shell = write_script(
        sandbox.root(),
        "marking-shell",
        &format!(": > '{}'\n", marker.display()),
    );
    let mut command = sandbox.command(fake_exe());
    command.args(["proc", "login-env"]).env("SHELL", &shell);
    if !test_mode {
        command.env_remove("MINICODE_TEST");
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let timed_out = match String::from_utf8(output.stdout).unwrap().as_str() {
        "timed_out=true\n" => true,
        "timed_out=false\n" => false,
        other => panic!("unexpected login-env report: {other:?}"),
    };
    (marker.exists(), timed_out)
}

#[test]
fn test_mode_runs_no_login_shell() {
    assert_eq!(
        login_shell_outcome(true),
        (false, false),
        "test mode started $SHELL"
    );
    let (ran, timed_out) = login_shell_outcome(false);
    assert!(ran || timed_out, "the control never started $SHELL");
}

#[test]
fn resolve_named_takes_the_first_executable_in_path_then_extra_dirs() {
    let root = tempfile::tempdir().unwrap();
    let [plain, path_bin, extra_bin] = ["plain", "path-bin", "extra-bin"].map(|name| {
        let dir = root.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        dir
    });
    std::fs::write(plain.join("tool"), "").unwrap();
    for dir in [&path_bin, &extra_bin] {
        write_script(dir, "tool", "");
    }
    let with_path = |dirs: &[&PathBuf]| {
        let mut env = EnvMap::default();
        let joined = std::env::join_paths(dirs.iter().copied()).unwrap();
        env.0.insert(OsString::from("PATH"), joined);
        env
    };

    let extra = std::slice::from_ref(&extra_bin);
    let any = |_: &Path, _: &str| true;
    assert_eq!(
        resolve_named(&["tool"], &[], &with_path(&[&plain]), &any),
        Err(vec![plain.clone()]),
        "a non-executable file was returned"
    );
    assert_eq!(
        resolve_named(&["tool"], extra, &with_path(&[&plain, &path_bin]), &any),
        Ok(path_bin.join("tool"))
    );
    assert_eq!(
        resolve_named(&["tool"], extra, &with_path(&[]), &any),
        Ok(extra_bin.join("tool"))
    );
}

#[tokio::test]
async fn a_spawn_into_a_deleted_folder_names_the_folder() {
    let sandbox = Sandbox::new();
    let gone = sandbox.root().join("removed-worktree");
    let spec = CommandSpec {
        program: fake_exe(),
        args: vec![OsString::from("proc"), OsString::from("tree")],
        cwd: gone.clone(),
        env: sandbox.env(),
    };
    let Err(error) = minicode_platform::process::spawn(spec, &guard()) else {
        panic!("a spawn into a missing folder started");
    };
    assert_eq!(
        error.to_string(),
        format!(
            "cannot start in {}: the folder no longer exists",
            gone.display()
        )
    );
}

#[tokio::test]
async fn a_forced_stop_with_a_setuid_helper_in_the_tree_is_confirmed() {
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncBufReadExt;

    let setuid =
        std::fs::metadata("/usr/bin/top").is_ok_and(|meta| meta.permissions().mode() & 0o4000 != 0);
    if !setuid {
        return;
    }
    let sandbox = Sandbox::new();
    let script = "trap '' TERM; /usr/bin/top -l 0 -s 1 >/dev/null 2>&1 & helper=$!; \
        tries=0; until [ \"$(/bin/ps -o uid= -p $helper)\" -eq 0 ] 2>/dev/null; do \
        tries=$((tries + 1)); [ $tries -gt 300 ] && { echo never; exit 1; }; /bin/sleep 0.01; done; \
        echo $helper; wait";
    let mut child = guarded(&sandbox, "/bin/sh", &["-c", script]);
    let mut line = String::new();
    tokio::io::BufReader::new(&mut child.stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    let helper: u32 = line
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("helper never ran as root: {line:?}"));
    let stopped = child.terminate_checked().await;
    assert!(stopped.is_ok(), "{stopped:?}");
    assert!(gone_within(helper, GONE_WITHIN), "helper {helper} survived");
}
