use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use minicode_testkit::contract::process_alive;
use minicode_testkit::scenario::{
    self, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, MISMATCH_EXIT, SCENARIO_ENV, VERSION_ENV,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::support::FAKE;
use crate::support::fake::grandchildren;
use crate::support::sandbox::Sandbox;

const DEADLINE: Duration = Duration::from_secs(10);

#[tokio::test]
async fn logs_and_process_tables_refuse_direct_and_symlink_escapes() {
    let outside = Sandbox::new();
    let sentinel = outside.root().join("sentinel");
    let original = b"123 synthetic-private-label\n";
    std::fs::write(&sentinel, original).unwrap();
    let sandbox = Sandbox::new();
    let link = sandbox.root().join("escape");
    std::os::unix::fs::symlink(&sentinel, &link).unwrap();
    let shell = sandbox.root().join("fake-shell");
    let ps = sandbox.root().join("ps");
    std::os::unix::fs::symlink(FAKE, &shell).unwrap();
    std::os::unix::fs::symlink(FAKE, &ps).unwrap();
    let scenario = sandbox.root().join("scenario.jsonl");
    std::fs::write(&scenario, "{\"exit\":0}\n").unwrap();
    let output = Command::from(sandbox.command(FAKE))
        .env("MINICODE_TEST", "0")
        .env(LOG_ENV, &sentinel)
        .env(SCENARIO_ENV, &scenario)
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read(&sentinel).unwrap(), original);
    for path in [&sentinel, &link] {
        for (program, args, variable) in [
            (Path::new(FAKE), vec![], LOG_ENV),
            (shell.as_path(), vec![], minicode_testkit::shell::LOG_ENV),
            (
                ps.as_path(),
                vec!["-o", "args=", "-p", "123"],
                minicode_testkit::shell::PS_TABLE_ENV,
            ),
        ] {
            let output = tokio::time::timeout(
                DEADLINE,
                Command::from(sandbox.command(program))
                    .args(args)
                    .env(variable, path)
                    .env(SCENARIO_ENV, &scenario)
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(output.status.code(), Some(2), "{program:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&path.display().to_string()),
                "{output:?}"
            );
            assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-private-label"));
            assert_eq!(std::fs::read(&sentinel).unwrap(), original);
        }
    }
    let table = sandbox.root().join("table");
    std::fs::write(&table, original).unwrap();
    let output = Command::from(sandbox.command(&ps))
        .args(["-o", "args=", "-p", "123"])
        .env(minicode_testkit::shell::PS_TABLE_ENV, table)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"synthetic-private-label\n");
}

#[tokio::test]
async fn composed_fake_fixtures_keep_each_harness_log_inside_the_child_root() {
    use crate::support::daemon::Daemon;
    use crate::support::fake::Fake as ScenarioFake;
    let fakes = [
        ScenarioFake::new("claude", &[]),
        ScenarioFake::new("codex", &[]),
    ];
    for fake in &fakes {
        std::fs::write(
            fake.scenario_path(1),
            "{\"pause\":\"test.fixture_boundary\"}\n{\"exit\":0}\n",
        )
        .unwrap();
    }
    let daemon = Daemon::new(ScenarioFake::options_all(&fakes.iter().collect::<Vec<_>>()));
    let template = daemon.command();
    let pause = daemon.sandbox().root().join("pause");
    std::fs::create_dir_all(&pause).unwrap();
    std::fs::write(pause.join("test.fixture_boundary.release"), b"").unwrap();
    for (name, fake) in ["claude", "codex"].iter().zip(&fakes) {
        let output = tokio::time::timeout(
            DEADLINE,
            Command::new(daemon.sandbox().root().join("harness-bin").join(name))
                .env_clear()
                .envs(
                    template
                        .get_envs()
                        .filter_map(|(key, value)| value.map(|value| (key, value))),
                )
                .current_dir(daemon.sandbox().root())
                .env("MINICODE_TEST_PAUSE", "test.fixture_boundary")
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(fake.starts().len(), 1);
    }
    assert!(pause.join("test.fixture_boundary.reached").is_file());
}

struct Fake {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr: ChildStderr,
    log: PathBuf,
    _sandbox: Sandbox,
}

struct Finished {
    status: ExitStatus,
    stdout: String,
    stderr: String,
    log: Vec<FakeLogRecord>,
}

impl Fake {
    fn start(scenario: &str, args: &[&str]) -> Self {
        Self::start_with_env(scenario, args, &[])
    }

    fn start_with_env(scenario: &str, args: &[&str], env: &[(&str, &str)]) -> Self {
        let sandbox = Sandbox::new();
        let scenario_path = sandbox.root().join("scenario.jsonl");
        std::fs::write(&scenario_path, scenario).expect("write scenario");
        let log = sandbox.root().join("fake.log");
        let mut child = Command::from(sandbox.command(FAKE))
            .args(args)
            .envs(env.iter().copied())
            .env(SCENARIO_ENV, &scenario_path)
            .env(LOG_ENV, &log)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn fake-harness");
        Self {
            stdin: child.stdin.take(),
            stdout: BufReader::new(child.stdout.take().expect("stdout")),
            stderr: child.stderr.take().expect("stderr"),
            child,
            log,
            _sandbox: sandbox,
        }
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("running")
    }

    async fn line(&mut self) -> String {
        let mut line = String::new();
        tokio::time::timeout(DEADLINE, self.stdout.read_line(&mut line))
            .await
            .expect("a stdout line in time")
            .expect("read stdout");
        line
    }

    async fn send(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write stdin");
        stdin.flush().await.expect("flush stdin");
    }

    async fn exit(mut self) -> Finished {
        let status = tokio::time::timeout(DEADLINE, self.child.wait())
            .await
            .expect("exits in time")
            .expect("wait");
        let mut stdout = String::new();
        self.stdout
            .read_to_string(&mut stdout)
            .await
            .expect("read stdout");
        let mut stderr = String::new();
        self.stderr
            .read_to_string(&mut stderr)
            .await
            .expect("read stderr");
        Finished {
            status,
            stdout,
            stderr,
            log: self.log(),
        }
    }

    async fn finish(mut self) -> Finished {
        drop(self.stdin.take());
        self.exit().await
    }

    fn log(&self) -> Vec<FakeLogRecord> {
        scenario::read_log(&self.log).expect("read fake log")
    }
}

struct KillOnDrop(Vec<u32>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for &pid in &self.0 {
            signal(pid, Signal::KILL);
        }
    }
}

fn signal(pid: u32, signal: Signal) {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .expect("pid");
    let _ = kill_process(pid, signal);
}

async fn pgid(pid: u32) -> u32 {
    let output = Command::new("/bin/ps")
        .args(["-o", "pgid=", "-p"])
        .arg(pid.to_string())
        .output()
        .await
        .expect("run ps");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("a pgid")
}

async fn replay(
    sandbox: &Sandbox,
    scenario: &Path,
    log: Option<&Path>,
) -> (ExitStatus, String, String) {
    let mut command = Command::from(sandbox.command(FAKE));
    command
        .env(SCENARIO_ENV, scenario)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(log) = log {
        command.env(LOG_ENV, log);
    }
    let output = tokio::time::timeout(DEADLINE, command.output())
        .await
        .expect("exits in time")
        .expect("run fake-harness");
    (
        output.status,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[tokio::test]
async fn version_answers_a_probe_without_starting() {
    let fake = Fake::start("{\"expect_stdin\": {\"type\": \"user\"}}\n", &["--version"]);
    let done = fake.exit().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(done.stdout, "2.0.0 (Claude Code)\n");
    assert_eq!(done.log, Vec::new());
}

#[tokio::test]
async fn emit_replays_bytes_exactly() {
    let fake = Fake::start(
        "{\"emit\": {\"z\":1,  \"a\":\"ї\\u0457\", \"n\": 1.50}}\n{\"emit\":[ 1,2 ]}\n",
        &[],
    );
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(
        done.stdout,
        "{\"z\":1,  \"a\":\"ї\\u0457\", \"n\": 1.50}\n[ 1,2 ]\n"
    );
}

#[tokio::test]
async fn expect_stdin_matches_a_subset_and_every_line_is_logged() {
    let mut fake = Fake::start(
        r#"{"expect_stdin": {"type": "control_response", "response": {"behavior": "deny"}}}
{"emit": {"ok": true}}"#,
        &["-p", "--output-format", "stream-json"],
    );
    let pid = fake.pid();
    let answer =
        r#"{"type":"control_response","response":{"behavior":"deny","message":"no"},"id":"r1"}"#;
    fake.send(answer).await;
    assert_eq!(fake.line().await, "{\"ok\": true}\n");
    fake.send(r#"{"late":1}"#).await;
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(
        done.log,
        vec![
            FakeLogRecord::Started {
                pid,
                args: vec!["-p".into(), "--output-format".into(), "stream-json".into()],
                env: BTreeMap::new(),
                text_run: false,
                catalog: false,
                cwd: None,
            },
            FakeLogRecord::Stdin {
                pid,
                stdin: answer.into()
            },
            FakeLogRecord::Stdin {
                pid,
                stdin: r#"{"late":1}"#.into()
            },
        ]
    );
}

#[tokio::test]
async fn read_stdin_lines_leaves_later_lines_unread() {
    let mut fake = Fake::start(
        r#"{"read_stdin_lines": 1}
{"expect_stdin": {"n": 1}}
{"emit": {"ok": true}}"#,
        &[],
    );
    let pid = fake.pid();
    fake.send(r#"{"n":1}"#).await;
    fake.send(r#"{"n":2}"#).await;
    assert_eq!(fake.line().await, "{\"ok\": true}\n");
    let done = fake.exit().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(
        done.log,
        vec![
            FakeLogRecord::Started {
                pid,
                args: Vec::new(),
                env: BTreeMap::new(),
                text_run: false,
                catalog: false,
                cwd: None,
            },
            FakeLogRecord::Stdin {
                pid,
                stdin: r#"{"n":1}"#.into()
            },
        ]
    );

    let misplaced = Fake::start("{\"emit\": {}}\n{\"read_stdin_lines\": 1}", &[]);
    let done = misplaced.finish().await;
    assert_eq!(done.status.code(), Some(2), "{}", done.stderr);
    assert!(
        done.stderr
            .contains("read_stdin_lines must be the first step"),
        "{}",
        done.stderr
    );
}

#[tokio::test]
async fn stdin_mismatch_exits_97_naming_expected_and_got() {
    let mut fake = Fake::start(
        r#"{"expect_stdin": {"response": {"behavior": "deny"}}}"#,
        &[],
    );
    fake.send(r#"{"response":{"behavior":"allow"}}"#).await;
    let done = fake.exit().await;
    assert_eq!(done.status.code(), Some(MISMATCH_EXIT));
    assert_eq!(
        done.stderr.trim(),
        r#"fake-harness: expected stdin matching {"response":{"behavior":"deny"}} got {"response":{"behavior":"allow"}}"#
    );
}

#[tokio::test]
async fn args_check_needs_the_consecutive_run() {
    let args = ["--resume", "abc", "-p"];
    let good = Fake::start(r#"{"expect_args_contain": ["--resume", "abc"]}"#, &args);
    let done = good.finish().await;
    assert!(done.status.success(), "{}", done.stderr);

    let bad = Fake::start(r#"{"expect_args_contain": ["--resume", "xyz"]}"#, &args);
    let done = bad.finish().await;
    assert_eq!(done.status.code(), Some(MISMATCH_EXIT));
    assert!(
        done.stderr.contains("expected args containing"),
        "{}",
        done.stderr
    );
}

#[tokio::test]
async fn exit_step_ends_the_process_with_its_code() {
    let fake = Fake::start("{\"emit\": {\"partial\": 1}}\n{\"exit\": 3}\n", &[]);
    let done = fake.exit().await;
    assert_eq!(done.status.code(), Some(3));
    assert_eq!(done.stdout, "{\"partial\": 1}\n");
}

#[tokio::test]
async fn ignore_sigterm_survives_sigterm() {
    let mut fake = Fake::start(
        r#"{"ignore_sigterm": {}}
{"emit": {"ready": 1}}
{"expect_stdin": {"go": 1}}
{"emit": {"survived": 1}}"#,
        &[],
    );
    assert_eq!(fake.line().await, "{\"ready\": 1}\n");
    signal(fake.pid(), Signal::TERM);
    fake.send(r#"{"go":1}"#).await;
    assert_eq!(fake.line().await, "{\"survived\": 1}\n");
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
}

#[tokio::test]
async fn grandchildren_are_reported_and_setsid_leaves_the_group() {
    let mut fake = Fake::start(
        r#"{"spawn_grandchild": {}}
{"spawn_grandchild": {"setsid": true}}
{"emit": {"spawned": 2}}"#,
        &[],
    );
    assert_eq!(fake.line().await, "{\"spawned\": 2}\n");
    let fake_pid = fake.pid();
    let log = fake.log();
    let pids = grandchildren(&log);
    let _cleanup = KillOnDrop(pids.clone());
    let [same_group, own_session] = pids[..] else {
        panic!("expected two grandchildren in {log:?}");
    };

    assert_eq!(pgid(same_group).await, pgid(fake_pid).await);
    assert_eq!(pgid(own_session).await, own_session);

    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(
        done.stderr,
        format!("{{\"fake_grandchild\":{same_group}}}\n{{\"fake_grandchild\":{own_session}}}\n")
    );
    for pid in pids {
        assert!(
            process_alive(pid).await.expect("ps"),
            "grandchild {pid} didn't outlive the fake"
        );
    }
}

#[tokio::test]
async fn grandchild_inherits_ignore_sigterm() {
    let mut fake = Fake::start(
        r#"{"ignore_sigterm": {}}
{"spawn_grandchild": {}}
{"emit": {"spawned": 1}}"#,
        &[],
    );
    assert_eq!(fake.line().await, "{\"spawned\": 1}\n");
    let pids = grandchildren(&fake.log());
    let _cleanup = KillOnDrop(pids.clone());
    let [grandchild] = pids[..] else {
        panic!("expected one grandchild");
    };
    signal(grandchild, Signal::TERM);
    let ignored = FakeLogRecord::Ignored {
        pid: grandchild,
        ignored: "SIGTERM".into(),
    };
    let deadline = tokio::time::Instant::now() + DEADLINE;
    while !fake.log().contains(&ignored) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "grandchild {grandchild} never logged ignoring SIGTERM within {DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        process_alive(grandchild).await.expect("ps"),
        "the grandchild died on SIGTERM"
    );
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
}

#[tokio::test]
async fn a_scenario_directory_plays_one_file_per_start() {
    let sandbox = Sandbox::new();
    let dir = tempfile::tempdir_in(sandbox.root()).expect("tempdir");
    let scenarios = dir.path().join("scenarios");
    std::fs::create_dir(&scenarios).expect("scenario dir");
    for (name, start) in [("1", "1"), ("2", "2"), ("default", "\"default\"")] {
        std::fs::write(
            scenarios.join(format!("{name}.jsonl")),
            format!("{{\"emit\": {{\"start\": {start}}}}}\n"),
        )
        .expect("write scenario");
    }
    let log = dir.path().join("fake.log");
    for expected in ["1", "2", "\"default\""] {
        let (status, stdout, stderr) = replay(&sandbox, &scenarios, Some(&log)).await;
        assert!(status.success(), "{stderr}");
        assert_eq!(stdout, format!("{{\"start\": {expected}}}\n"));
    }
}

#[tokio::test]
async fn a_scenario_directory_needs_the_log() {
    let sandbox = Sandbox::new();
    let dir = tempfile::tempdir_in(sandbox.root()).expect("tempdir");
    std::fs::write(dir.path().join("1.jsonl"), "{\"emit\": {}}\n").expect("write scenario");
    let (status, stdout, stderr) = replay(&sandbox, dir.path(), None).await;
    assert_eq!(status.code(), Some(MISMATCH_EXIT));
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "fake-harness: directory scenarios need MINICODE_FAKE_LOG\n"
    );
}

#[tokio::test]
async fn version_prints_the_configured_line() {
    let fake = Fake::start_with_env(
        "{\"expect_stdin\": {}}\n",
        &["--version"],
        &[(VERSION_ENV, "codex-cli 0.160.0")],
    );
    let done = fake.exit().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert_eq!(done.stdout, "codex-cli 0.160.0\n");
    assert_eq!(done.log, Vec::new());
}

fn link(dir: &Path, name: &str) -> PathBuf {
    let link = dir.join(name);
    std::os::unix::fs::symlink(FAKE, &link).expect("link the fake");
    link
}

async fn run_as(
    sandbox: &Sandbox,
    program: &Path,
    args: &[&str],
    env: &[(String, PathBuf)],
) -> (ExitStatus, String) {
    let output = Command::from(sandbox.command(program))
        .args(args)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(DEADLINE, output)
        .await
        .expect("exits in time")
        .expect("run the fake");
    (
        output.status,
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[tokio::test]
async fn a_fake_started_as_a_harness_reads_that_harness_variables_first() {
    let sandbox = Sandbox::new();
    let dir = tempfile::tempdir_in(sandbox.root()).expect("tempdir");
    let scenario = |name: &str| {
        let path = dir.path().join(format!("{name}.jsonl"));
        std::fs::write(&path, format!("{{\"emit\": {{\"played\": \"{name}\"}}}}\n"))
            .expect("write scenario");
        path
    };
    let env = vec![
        (scenario::for_name(SCENARIO_ENV, "codex"), scenario("codex")),
        (SCENARIO_ENV.to_owned(), scenario("plain")),
        (
            scenario::for_name(LOG_ENV, "codex"),
            dir.path().join("codex.log"),
        ),
        (LOG_ENV.to_owned(), dir.path().join("plain.log")),
        (
            scenario::for_name(VERSION_ENV, "codex"),
            PathBuf::from("codex-cli 0.160.0"),
        ),
    ];
    let codex = link(dir.path(), "codex");
    let claude = link(dir.path(), "claude");
    let (status, stdout) = run_as(&sandbox, &codex, &[], &env).await;
    assert!(status.success());
    assert_eq!(stdout, "{\"played\": \"codex\"}\n");
    let (status, stdout) = run_as(&sandbox, &claude, &[], &env).await;
    assert!(status.success());
    assert_eq!(stdout, "{\"played\": \"plain\"}\n");
    let starts = |log: &str| {
        scenario::read_log(&dir.path().join(log))
            .expect("log")
            .iter()
            .filter(|record| matches!(record, FakeLogRecord::Started { .. }))
            .count()
    };
    assert_eq!((starts("codex.log"), starts("plain.log")), (1, 1));
    assert_eq!(
        run_as(&sandbox, &codex, &["--version"], &env).await.1,
        "codex-cli 0.160.0\n"
    );
    assert_eq!(
        run_as(&sandbox, &claude, &["--version"], &env).await.1,
        "2.0.0 (Claude Code)\n"
    );
}

#[tokio::test]
async fn help_names_pis_package_and_rpc_mode() {
    let fake = Fake::start("{\"expect_stdin\": {}}\n", &["--help"]);
    let done = fake.exit().await;
    assert!(done.status.success(), "{}", done.stderr);
    assert!(done.stdout.contains("pi-coding-agent"), "{}", done.stdout);
    assert!(done.stdout.contains("--mode rpc"), "{}", done.stdout);
    assert_eq!(done.log, Vec::new());
}

#[tokio::test]
async fn the_text_run_marker_counts_a_start_among_the_text_runs() {
    let sandbox = Sandbox::new();
    let dir = tempfile::tempdir_in(sandbox.root()).expect("tempdir");
    for (name, played) in [("1", "session"), ("text-1", "text")] {
        std::fs::write(
            dir.path().join(format!("{name}.jsonl")),
            format!("{{\"emit\": {{\"played\": \"{played}\"}}}}\n"),
        )
        .expect("write scenario");
    }
    let log = dir.path().join("fake.log");
    let codex = link(dir.path(), "codex");
    let mut env = vec![
        (SCENARIO_ENV.to_owned(), dir.path().to_owned()),
        (LOG_ENV.to_owned(), log.clone()),
    ];
    let marked = [(
        minicode_harness::api::TEXT_RUN_ENV.to_owned(),
        PathBuf::from("1"),
    )];
    env.extend(marked.iter().cloned());
    let (status, stdout) = run_as(&sandbox, &codex, &["app-server"], &env).await;
    assert!(status.success());
    assert_eq!(stdout, "{\"played\": \"text\"}\n");
    env.truncate(2);
    let (status, stdout) = run_as(&sandbox, &codex, &["app-server"], &env).await;
    assert!(status.success());
    assert_eq!(stdout, "{\"played\": \"session\"}\n");
    let flags: Vec<bool> = scenario::read_log(&log)
        .expect("log")
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { text_run, .. } => Some(*text_run),
            _ => None,
        })
        .collect();
    assert_eq!(flags, [true, false]);
}

#[tokio::test]
async fn catalog_starts_have_their_own_scenario_counter_and_log() {
    let sandbox = Sandbox::new();
    let dir = tempfile::tempdir_in(sandbox.root()).unwrap();
    for (name, played) in [
        ("1", "session"),
        ("text-1", "text"),
        ("catalog-1", "catalog"),
        ("catalog", "next catalog"),
    ] {
        std::fs::write(
            dir.path().join(format!("{name}.jsonl")),
            format!("{{\"emit\":{{\"played\":\"{played}\"}}}}\n"),
        )
        .unwrap();
    }
    let log = dir.path().join("runs.log");
    let other = dir.path().join("other-tool.log");
    let binary = link(dir.path(), "codex");
    let base = vec![
        (SCENARIO_ENV.to_owned(), dir.path().to_owned()),
        (LOG_ENV.to_owned(), other.clone()),
        (
            scenario::CATALOG_SCENARIO_ENV.to_owned(),
            dir.path().to_owned(),
        ),
        (scenario::CATALOG_LOG_ENV.to_owned(), log.clone()),
    ];
    for expected in ["catalog", "next catalog"] {
        let mut env = base.clone();
        env.push((
            minicode_harness::api::MODEL_CATALOG_ENV.to_owned(),
            "1".into(),
        ));
        let (status, stdout) = run_as(&sandbox, &binary, &["app-server"], &env).await;
        assert!(status.success());
        assert_eq!(json_line(stdout.trim())["played"], expected);
    }
    assert!(!other.exists());
    let mut env = base;
    env[1].1 = log.clone();
    let (status, stdout) = run_as(&sandbox, &binary, &["app-server"], &env).await;
    assert!(status.success());
    assert_eq!(json_line(stdout.trim())["played"], "session");
    env.push((minicode_harness::api::TEXT_RUN_ENV.to_owned(), "1".into()));
    let (status, stdout) = run_as(&sandbox, &binary, &["app-server"], &env).await;
    assert!(status.success());
    assert_eq!(json_line(stdout.trim())["played"], "text");
    let flags: Vec<_> = scenario::read_log(&log)
        .unwrap()
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started {
                catalog, text_run, ..
            } => Some((catalog, text_run)),
            _ => None,
        })
        .collect();
    assert_eq!(
        flags,
        [(true, false), (true, false), (false, false), (false, true)]
    );
}

fn json_line(line: &str) -> Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("{line:?} is not JSON: {e}"))
}

#[tokio::test]
async fn respond_echoes_the_matched_request_id() {
    let mut fake = Fake::start(
        r#"{"expect_stdin": {"method": "x"}}
{"respond": {"id": "$id", "result": {"ok": true}}}
{"expect_stdin": {"type": "prompt"}}
{"respond": {"type": "response", "id": "$id", "success": true}}"#,
        &[],
    );
    fake.send(r#"{"id": 7, "method": "x"}"#).await;
    assert_eq!(
        json_line(&fake.line().await),
        json!({"id": 7, "result": {"ok": true}})
    );
    fake.send(r#"{"type": "prompt", "id": "mc_3"}"#).await;
    assert_eq!(
        json_line(&fake.line().await),
        json!({"type": "response", "id": "mc_3", "success": true})
    );
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
}

#[tokio::test]
async fn respond_preserves_captured_payload_lexemes() {
    let mut fake = Fake::start(
        r#"{"expect_stdin":{"method":"first"}}
{"respond":{"id":"$id","result":{"numbers":[1.2300,9e-09,0.045744599999999996],"nested":{"id":"$id"}}}}
{"expect_stdin":{"method":"second"}}
{"respond":{"id":"$id","error":{"code":-32000,"data":{"value":1.000,"text":"$id"}}}}"#,
        &[],
    );
    fake.send(r#"{"method":"first","id":7}"#).await;
    let first = fake.line().await;
    assert!(first.contains(r#""id":7"#), "{first}");
    assert!(
        first.contains(
            r#""result":{"numbers":[1.2300,9e-09,0.045744599999999996],"nested":{"id":"$id"}}"#
        ),
        "captured result must retain its lexemes: {first}"
    );
    fake.send(r#"{"method":"second","id":"mc_3"}"#).await;
    let second = fake.line().await;
    assert!(second.contains(r#""id":"mc_3""#), "{second}");
    assert!(
        second.contains(r#""error":{"code":-32000,"data":{"value":1.000,"text":"$id"}}"#),
        "captured error must retain its lexemes: {second}"
    );
    let done = fake.finish().await;
    assert!(done.status.success(), "{}", done.stderr);
}

#[tokio::test]
async fn respond_without_a_request_id_exits_97() {
    let early = Fake::start(r#"{"respond": {"id": "$id"}}"#, &[]);
    let done = early.exit().await;
    assert_eq!(done.status.code(), Some(MISMATCH_EXIT));
    assert_eq!(done.stdout, "");
    assert_eq!(
        done.stderr,
        "fake-harness: expected a request with an id before respond got no request\n"
    );

    let mut notification = Fake::start(
        r#"{"expect_stdin": {"method": "initialized"}}
{"respond": {"id": "$id"}}"#,
        &[],
    );
    notification.send(r#"{"method":"initialized"}"#).await;
    let done = notification.exit().await;
    assert_eq!(done.status.code(), Some(MISMATCH_EXIT));
    assert_eq!(
        done.stderr,
        "fake-harness: expected a request with an id before respond got {\"method\":\"initialized\"}\n"
    );
}

fn started_env(log: &[FakeLogRecord]) -> BTreeMap<String, String> {
    match log {
        [FakeLogRecord::Started { env, .. }, ..] => env.clone(),
        other => panic!("the log doesn't start with Started: {other:?}"),
    }
}

#[tokio::test]
async fn started_records_only_the_named_variables() {
    let secrets = [
        ("OPENCODE_SERVER_PASSWORD", "pw-named-4f1c"),
        ("OPENCODE_PASSWORD", "pw-unnamed-9b2e"),
    ];

    let mut env = secrets.to_vec();
    env.push((LOGGED_ENV_ENV, "OPENCODE_SERVER_PASSWORD, CODEX_HOME"));
    let named = Fake::start_with_env("", &[], &env).finish().await;
    assert!(named.status.success(), "{}", named.stderr);
    assert_eq!(
        started_env(&named.log),
        BTreeMap::from([(
            "OPENCODE_SERVER_PASSWORD".to_owned(),
            "pw-named-4f1c".to_owned()
        )])
    );

    let unnamed = Fake::start_with_env("", &[], &secrets).finish().await;
    assert!(unnamed.status.success(), "{}", unnamed.stderr);
    assert_eq!(started_env(&unnamed.log), BTreeMap::new());
    let text = serde_json::to_string(&unnamed.log).expect("serialize");
    for (_, secret) in secrets {
        assert!(!text.contains(secret), "{secret} leaked into {text}");
    }
}
