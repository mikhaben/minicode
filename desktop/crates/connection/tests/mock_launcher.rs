mod support;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use minicode_connection::connect_url;
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use support::process_group::{POLL, ProcessGroup, alive, members, signal};
use support::{launch, mock_command, options, serve};

const GONE_WAIT: Duration = Duration::from_secs(10);
const HOLD_ENV: &str = "MOCK_LAUNCHER_HOLD_FILE";
const HOLDER: &str =
    "connection::mock_launcher::holds_a_mock_server_until_its_parent_test_kills_it";
const HOLD_FOR: Duration = Duration::from_secs(60);
const HOLDER_START_WAIT: Duration = Duration::from_secs(25);

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_default()
}

fn wait_gone(what: &str, gone: impl Fn() -> bool, left: impl Fn() -> String, cleanup: impl Fn()) {
    let deadline = Instant::now() + GONE_WAIT;
    while !gone() {
        if Instant::now() >= deadline {
            let left = left();
            cleanup();
            panic!("{what} still runs {GONE_WAIT:?} later:\n{left}");
        }
        std::thread::sleep(POLL);
    }
}

fn assert_group_gone(group: u32, what: &str) {
    wait_gone(
        &format!("{what}: process group {group}"),
        || !alive(group),
        || members(group),
        || signal(group, "KILL"),
    );
}

fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn written_group(file: &Path) -> Option<u32> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

fn written_hold(file: &Path) -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(file).ok()?;
    let (group, pid) = text.trim().split_once(' ')?;
    Some((group.parse().ok()?, pid.parse().ok()?))
}

fn synthetic(script: &str, group_file: &Path) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]).arg(group_file);
    command
}

fn start_holder(runner: &mut Command, file: &Path) -> (ProcessGroup, u32, u32) {
    let mut runner = ProcessGroup::spawn(runner.env(HOLD_ENV, file).stdout(Stdio::null()))
        .expect("start the holding test");
    let deadline = Instant::now() + HOLDER_START_WAIT;
    loop {
        if let Some((group, holder)) = written_hold(file) {
            return (runner, group, holder);
        }
        if let Some(status) = runner.leader_exited() {
            panic!("the holding test exited ({status}) before its mock server started");
        }
        if Instant::now() >= deadline {
            panic!("the holding test wrote no mock server group within {HOLDER_START_WAIT:?}");
        }
        std::thread::sleep(POLL);
    }
}

fn killed(runner: &mut ProcessGroup, signal_name: &str) -> std::process::ExitStatus {
    let _ = Command::new("kill")
        .args([&format!("-{signal_name}"), &runner.id().to_string()])
        .status();
    let deadline = Instant::now() + GONE_WAIT;
    loop {
        if let Some(status) = runner.leader_exited() {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "the runner {} outlived SIG{signal_name} by {GONE_WAIT:?}",
            runner.id()
        );
        std::thread::sleep(POLL);
    }
}

fn holder_command() -> Command {
    let mut command = Command::new(std::env::current_exe().expect("the test binary"));
    command.args([HOLDER, "--exact", "--ignored", "--nocapture"]);
    command
}

fn killed_parent_leaves_no_mock_server(signal_name: &str) {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let file = scratch.path().join("hold");
    let (mut parent, group, _) = start_holder(&mut holder_command(), &file);
    assert!(
        alive(group),
        "the held mock server runs before its parent is killed"
    );
    let status = killed(&mut parent, signal_name);
    assert!(
        !status.success(),
        "the parent died from SIG{signal_name}, not by finishing: {status}"
    );
    assert_group_gone(
        group,
        &format!("the mock server of a parent killed with SIG{signal_name}"),
    );
}

fn fake_repository(
    installed: Option<&str>,
    wanted: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("a fake repository");
    let package = root.path().join("desktop/mock-server");
    std::fs::create_dir_all(&package).expect("the package folder");
    std::fs::write(root.path().join("pnpm-lock.yaml"), wanted).expect("the lockfile");
    if let Some(installed) = installed {
        std::fs::create_dir_all(package.join("node_modules/tsx")).expect("tsx");
        std::fs::write(package.join("node_modules/tsx/package.json"), "{}").expect("tsx package");
        std::fs::create_dir_all(root.path().join("node_modules/.pnpm")).expect(".pnpm");
        std::fs::write(root.path().join("node_modules/.pnpm/lock.yaml"), installed)
            .expect("the installed lockfile");
    }
    (root, package)
}

fn refused(package: &Path) -> String {
    let failed = std::panic::catch_unwind(|| mock_command(package, &["--scenario", "demo"]));
    panic_text(failed.expect_err("the command is refused"))
}

mod connection {
    mod mock_launcher {
        use super::super::*;

        #[test]
        #[ignore = "the parent half of the killed-parent tests, which start it themselves"]
        fn holds_a_mock_server_until_its_parent_test_kills_it() {
            let file = std::env::var_os(HOLD_ENV).unwrap_or_else(|| {
                panic!("run only by the killed-parent tests, which set {HOLD_ENV}")
            });
            let server = serve("demo");
            std::fs::write(
                &file,
                format!("{} {}", server.process_group(), std::process::id()),
            )
            .expect("write the group and pid");
            std::thread::sleep(HOLD_FOR);
        }

        #[test]
        fn a_test_orphaned_by_a_killed_runner_exits_and_leaves_no_mock_server() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("hold");
            let holder = holder_command();
            let mut runner = Command::new("sh");
            runner
                .args(["-c", r#""$0" "$@" & wait"#])
                .arg(holder.get_program())
                .args(holder.get_args());
            let (mut runner, group, test) = start_holder(&mut runner, &file);
            killed(&mut runner, "KILL");
            wait_gone(
                &format!("the orphaned holding test {test}"),
                || !pid_alive(test),
                || members(group),
                || {
                    let _ = Command::new("kill")
                        .args(["-KILL", &test.to_string()])
                        .status();
                    signal(group, "KILL");
                },
            );
            assert_group_gone(group, "the mock server of an orphaned test");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_served_mock_answers_a_client_and_its_drop_leaves_no_process() {
            let server = serve("demo");
            let group = server.process_group();
            let client = connect_url(&server.url, &server.ticket, options())
                .await
                .expect("connect");
            let projects = client
                .call::<ProjectsList>(ProjectsListParams::default())
                .await
                .expect("projects.list");
            assert!(!projects.is_empty(), "the demo scenario lists its projects");
            drop(client);
            drop(server);
            assert!(
                !alive(group),
                "a dropped server's process group is gone when drop returns"
            );
        }

        #[test]
        fn a_parent_test_killed_with_sigkill_leaves_no_mock_server() {
            killed_parent_leaves_no_mock_server("KILL");
        }

        #[test]
        fn a_parent_test_terminated_like_a_nextest_timeout_leaves_no_mock_server() {
            killed_parent_leaves_no_mock_server("TERM");
        }

        #[test]
        fn a_panicking_test_leaves_no_mock_server() {
            let group = std::sync::Mutex::new(None);
            let failed = std::panic::catch_unwind(|| {
                let server = serve("demo");
                *group.lock().expect("group") = Some(server.process_group());
                panic!("the test body failed while its mock server ran");
            });
            assert!(failed.is_err());
            let group = group.lock().expect("group").expect("the server started");
            assert_group_gone(group, "the mock server of a panicking test");
        }

        #[test]
        fn a_launcher_that_exits_before_its_url_fails_and_leaves_no_child() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("group");
            let failed = std::panic::catch_unwind(|| {
                launch(
                    &mut synthetic(r#"echo $$ > "$0"; sleep 120 & exit 3"#, &file),
                    Duration::from_secs(15),
                )
            });
            let message = panic_text(failed.err().expect("startup fails"));
            assert!(
                message.contains("exited (exit status: 3) before printing its `mock-server url="),
                "{message}"
            );
            let group = written_group(&file).expect("the launcher wrote its group");
            assert_group_gone(group, "a launcher that exited before its url");
        }

        #[test]
        fn a_launcher_that_ignores_sigterm_and_never_prints_its_url_is_killed_at_its_deadline() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("group");
            let wait = Duration::from_secs(1);
            let failed = std::panic::catch_unwind(|| {
                launch(
                    &mut synthetic(
                        r#"trap "" TERM; echo $$ > "$0"; sleep 120 & wait; wait"#,
                        &file,
                    ),
                    wait,
                )
            });
            let message = panic_text(failed.err().expect("startup times out"));
            assert!(
                message.contains(
                    "said nothing within 1s before printing its `mock-server url=… ticket=…` line"
                ),
                "{message}"
            );
            let group = written_group(&file).expect("the launcher wrote its group");
            assert_group_gone(group, "a launcher that ignores SIGTERM");
        }

        #[test]
        fn missing_mock_server_dependencies_fail_fast_without_installing() {
            let (_root, package) = fake_repository(None, "lockfileVersion: '9.0'\n");
            let message = refused(&package);
            assert!(
                message.starts_with("desktop/mock-server dependencies are missing in ")
                    && message.ends_with("run `pnpm install` there first; tests never install"),
                "{message}"
            );
        }

        #[test]
        fn outdated_mock_server_dependencies_fail_fast_and_a_current_install_is_launched() {
            let (_root, package) = fake_repository(
                Some("lockfileVersion: '9.0'\nold: 1\n"),
                "lockfileVersion: '9.0'\nnew: 2\n",
            );
            let message = refused(&package);
            assert!(
                message.contains(
                    "are outdated: pnpm-lock.yaml differs from node_modules/.pnpm/lock.yaml"
                ) && message.ends_with("run `pnpm install` there first; tests never install"),
                "{message}"
            );
            let (_root, package) =
                fake_repository(Some("lockfileVersion: '9.0'\n"), "lockfileVersion: '9.0'\n");
            let command = mock_command(&package, &["--scenario", "demo"]);
            assert_eq!(command.get_program(), "node");
            let arguments: Vec<_> = command.get_args().collect();
            assert_eq!(
                arguments,
                [
                    "--import",
                    "tsx",
                    "src/server.ts",
                    "--scenario",
                    "demo",
                    "--lifetime",
                    "stdin"
                ]
            );
        }

        #[test]
        fn a_bounded_command_returns_what_it_printed_and_leaves_no_group() {
            let output = ProcessGroup::output_within(
                Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
                Duration::from_secs(15),
            )
            .expect("the command finishes");
            assert_eq!(output.status.code(), Some(3));
            assert_eq!(output.stdout, b"out\n");
            assert_eq!(output.stderr, b"err\n");
        }

        #[test]
        fn a_bounded_command_past_its_deadline_is_stopped_with_its_group() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("group");
            let problem = ProcessGroup::output_within(
                &mut synthetic(r#"echo $$ > "$0"; sleep 120 & wait"#, &file),
                Duration::from_secs(1),
            )
            .err()
            .expect("the command is stopped at its deadline");
            assert!(problem.contains("did not finish within 1s"), "{problem}");
            let group = written_group(&file).expect("the command wrote its group");
            assert_group_gone(group, "a bounded command past its deadline");
        }

        #[test]
        fn a_driver_that_ignores_its_stdin_closing_and_sigterm_is_killed_after_its_settle() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("group");
            let driver = ProcessGroup::spawn(&mut synthetic(
                r#"trap "" TERM; echo $$ > "$0"; sleep 120 & wait; wait"#,
                &file,
            ))
            .expect("start the synthetic driver")
            .with_settle(Duration::from_secs(1));
            let deadline = Instant::now() + HOLDER_START_WAIT;
            let group = loop {
                if let Some(group) = written_group(&file) {
                    break group;
                }
                assert!(Instant::now() < deadline, "the driver wrote no group");
                std::thread::sleep(POLL);
            };
            drop(driver);
            assert!(
                !alive(group),
                "the driver's group is gone when its drop returns"
            );
        }

        #[test]
        fn a_driver_that_exits_when_its_stdin_closes_is_never_signalled() {
            let scratch = tempfile::tempdir().expect("a scratch folder");
            let file = scratch.path().join("said");
            let mut driver = ProcessGroup::spawn(&mut synthetic(
                r#"trap 'echo terminated >> "$0"' TERM; cat > /dev/null; echo disposed >> "$0""#,
                &file,
            ))
            .expect("start the synthetic driver")
            .with_settle(Duration::from_secs(10));
            driver.stop().expect("the driver stops");
            assert_eq!(
                std::fs::read_to_string(&file).expect("the driver's notes"),
                "disposed\n"
            );
        }
    }
}
