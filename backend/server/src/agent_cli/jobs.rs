mod commands;
mod connect;
mod output;
mod remote;

use std::ffi::OsString;
use std::future::poll_fn;
use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::task::Poll;
use std::time::{Duration, Instant};

use minicode_client::CallError;
use minicode_platform::process::held::{
    ChildTree, HeldChild, JOB_ID_ENV, exec_direct, sighup_is_ignored,
};
use minicode_platform::process::relay::OutputTap;
use minicode_protocol::Namespace;
use minicode_protocol::jobs::{
    JobOutcome, JobRemoteSpec, JobStartedParams, JobStopBy, JobSubmitParams, JobsSubmit, ProcessRef,
};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use self::commands::{
    get_command, list_command, logs_command, status_command, stop_command, wait_command,
};
pub(super) use self::connect::{ConnectFailure, connect_once, resolve_target};
use self::connect::{
    connect_until, follow_while_running, print_waiting, report_finished, report_started,
    wait_for_admission, withdraw_job,
};
use self::output::OutputRecorder;

pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const RETRY_START: Duration = Duration::from_millis(250);
pub(super) const RETRY_MAX: Duration = Duration::from_secs(2);
pub(super) const NOTICE_REPEAT: Duration = Duration::from_secs(30);
pub(super) const FINISH_RETRY_WINDOW: Duration = Duration::from_secs(30);
const INT_GRACE: Duration = Duration::from_secs(1);
const STOP_GRACE: Duration = Duration::from_secs(5);
const TREE_POLL_START: Duration = Duration::from_millis(20);
const TREE_POLL_MAX: Duration = Duration::from_millis(500);
const EXIT_USAGE: u8 = 2;
pub(super) const EXIT_TEMPFAIL: u8 = 75;
pub(super) const EXIT_TIMEOUT: u8 = 124;
pub(super) const EXIT_DAEMON: u8 = 125;

pub(super) const JOBS_USAGE: &str =
    "minicode-cli jobs: queue and run heavy commands through Minicode.

  minicode-cli jobs run [options] -- <command> [args...]
      --label <text>         short title for the queue (default: program and first word)
      --lock <name>          named lock (repeatable)
      --timeout <duration>   bound the command run after it starts (e.g. 40m, 120s)
      --max-wait <duration>  optional limit on time spent waiting in the queue (e.g. 20m)
      --on <machine>         run on another connected machine
      --inline-env <NAME>    mark an inline environment variable for remote runs
      --env <NAME>           send an environment variable to a remote machine
      --include <path>       include an ignored file or folder for a remote run (write folders as ./folder)
      --collect <path>       collect an output file from a remote run
      --keep-remote          store collected files on the remote runner without copying them here
      --fresh                use a clean workspace on a remote machine
      --detach               submit a remote job without waiting for it to finish

  minicode-cli jobs status               show slots, running jobs and waiters
  minicode-cli jobs list [--active]      list jobs as JSON
  minicode-cli jobs get --jobId <id>     inspect one job as JSON
  minicode-cli jobs logs <id> [--tail N] read the tail of a job's log
  minicode-cli jobs stop --jobId <id>    stop a queued or running job
  minicode-cli jobs wait --jobId <id>    wait for a job to finish";

pub(super) fn main(args: Vec<OsString>) -> ExitCode {
    let Some(sub) = args.first().and_then(|arg| arg.to_str()) else {
        let _ = writeln!(io::stderr(), "{JOBS_USAGE}");
        return ExitCode::from(EXIT_USAGE);
    };
    if matches!(sub, "help" | "--help" | "-h") {
        let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
        return ExitCode::SUCCESS;
    }
    let rest = args[1..].to_vec();
    let code = match sub {
        "run" => run_command(rest),
        "status" => run_async(status_command(rest)),
        "list" => run_async(list_command(rest)),
        "get" => run_async(get_command(rest)),
        "logs" => run_async(logs_command(rest)),
        "stop" => run_async(stop_command(rest)),
        "wait" => run_async(wait_command(rest)),
        other => {
            let _ = writeln!(
                io::stderr(),
                "minicode: unknown jobs subcommand {other:?}; run `minicode-cli jobs --help`"
            );
            EXIT_USAGE
        }
    };
    ExitCode::from(code)
}

fn run_async(fut: impl std::future::Future<Output = u8>) -> u8 {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(fut),
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot start runtime: {error}");
            EXIT_DAEMON
        }
    }
}

struct RunOptions {
    label: Option<String>,
    locks: Vec<String>,
    timeout: Option<Duration>,
    max_wait: Option<Duration>,
    on: Option<String>,
    inline_env: Vec<String>,
    env_names: Vec<String>,
    include: Vec<String>,
    collect: Vec<String>,
    keep_remote: bool,
    fresh: bool,
    detach: bool,
    data_dir: Option<PathBuf>,
    namespace: Option<Namespace>,
    command: Vec<OsString>,
}

enum ParseRun {
    Help,
    Run(Box<RunOptions>),
}

fn parse_run(args: Vec<OsString>) -> Result<ParseRun, String> {
    let mut opts = RunOptions {
        label: None,
        locks: Vec::new(),
        timeout: None,
        max_wait: None,
        on: None,
        inline_env: Vec::new(),
        env_names: Vec::new(),
        include: Vec::new(),
        collect: Vec::new(),
        keep_remote: false,
        fresh: false,
        detach: false,
        data_dir: None,
        namespace: None,
        command: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let Some(flag) = args[index].to_str() else {
            return Err("options before -- must be UTF-8".to_owned());
        };
        index += 1;
        if flag == "--" {
            opts.command = args[index..].to_vec();
            break;
        }
        if matches!(flag, "-h" | "--help") {
            return Ok(ParseRun::Help);
        }
        let next = |index: &mut usize, name: &str| -> Result<String, String> {
            let value = args
                .get(*index)
                .ok_or_else(|| format!("missing value for {name}"))?
                .to_str()
                .ok_or_else(|| format!("value for {name} must be UTF-8"))?
                .to_owned();
            *index += 1;
            Ok(value)
        };
        match flag {
            "--label" => opts.label = Some(next(&mut index, flag)?),
            "--lock" => opts.locks.push(next(&mut index, flag)?),
            "--timeout" => opts.timeout = Some(parse_duration(&next(&mut index, flag)?)?),
            "--max-wait" => opts.max_wait = Some(parse_duration(&next(&mut index, flag)?)?),
            "--on" => opts.on = Some(next(&mut index, flag)?),
            "--inline-env" => opts.inline_env.push(next(&mut index, flag)?),
            "--env" => opts.env_names.push(next(&mut index, flag)?),
            "--include" => opts.include.push(next(&mut index, flag)?),
            "--collect" => opts.collect.push(next(&mut index, flag)?),
            "--keep-remote" => opts.keep_remote = true,
            "--fresh" => opts.fresh = true,
            "--detach" => opts.detach = true,
            "--data-dir" => opts.data_dir = Some(PathBuf::from(next(&mut index, flag)?)),
            "--namespace" => {
                opts.namespace = Some(parse_namespace(&next(&mut index, flag)?)?);
            }
            other => {
                return Err(format!(
                    "unknown option {other}; put `--` before the command"
                ));
            }
        }
    }
    if opts.command.is_empty() {
        return Err("missing command after `--`".to_owned());
    }
    if opts.keep_remote && (opts.on.is_none() || opts.collect.is_empty()) {
        return Err(
            "--keep-remote requires --on <machine> and at least one --collect <path>".to_owned(),
        );
    }
    Ok(ParseRun::Run(Box::new(opts)))
}

fn parse_namespace(value: &str) -> Result<Namespace, String> {
    match value {
        "prod" => Ok(Namespace::Prod),
        "dev" => Ok(Namespace::Dev),
        other => Err(format!("invalid namespace {other:?}; expected dev or prod")),
    }
}

pub(crate) fn parse_duration(raw: &str) -> Result<Duration, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("duration must not be empty".to_owned());
    }
    if let Some(ms) = text.strip_suffix("ms") {
        let value = ms
            .parse::<u64>()
            .map_err(|_| format!("invalid duration {raw:?}"))?;
        return Ok(Duration::from_millis(value));
    }
    if let Some(secs) = text.strip_suffix('s') {
        let value = secs
            .parse::<u64>()
            .map_err(|_| format!("invalid duration {raw:?}"))?;
        return Ok(Duration::from_secs(value));
    }
    if let Some(mins) = text.strip_suffix('m') {
        let value = mins
            .parse::<u64>()
            .map_err(|_| format!("invalid duration {raw:?}"))?;
        return Ok(Duration::from_secs(value.saturating_mul(60)));
    }
    if let Some(hours) = text.strip_suffix('h') {
        let value = hours
            .parse::<u64>()
            .map_err(|_| format!("invalid duration {raw:?}"))?;
        return Ok(Duration::from_secs(value.saturating_mul(3600)));
    }
    let value = text
        .parse::<u64>()
        .map_err(|_| format!("invalid duration {raw:?}; use e.g. 30s, 20m, 1h"))?;
    Ok(Duration::from_secs(value))
}

fn default_title(command: &[OsString]) -> String {
    let program = command
        .first()
        .and_then(|arg| Path::new(arg).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("job");
    let first_word = command.get(1).and_then(|arg| arg.to_str()).filter(|arg| {
        !arg.is_empty()
            && !arg.starts_with('-')
            && !arg.contains('/')
            && !arg.contains('=')
            && arg.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b':'
            })
    });
    match first_word {
        Some(word) => format!("{program} {word}"),
        None => program.to_owned(),
    }
}

fn run_command(args: Vec<OsString>) -> u8 {
    let opts = match parse_run(args) {
        Ok(ParseRun::Help) => {
            let _ = writeln!(io::stdout(), "{JOBS_USAGE}");
            return 0;
        }
        Ok(ParseRun::Run(opts)) => *opts,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return EXIT_USAGE;
        }
    };
    if opts.on.is_none() && opts.detach {
        let _ = writeln!(
            io::stderr(),
            "minicode: --detach is only for remote jobs; for local background work use your harness's background mode"
        );
        return EXIT_USAGE;
    }
    if opts.on.is_none() && std::env::var_os(JOB_ID_ENV).is_some() {
        if !opts.locks.is_empty() {
            let _ = writeln!(
                io::stderr(),
                "minicode: nested_lock: cannot take --lock inside an already-running job"
            );
            return EXIT_DAEMON;
        }
        return exec_direct(&opts.command);
    }
    run_async(run_queued(opts))
}

pub(super) async fn recv_opt(sig: &mut Option<Signal>) {
    match sig {
        Some(signal) => {
            let _ = signal.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn poll_pending_signal(
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> Option<i32> {
    poll_fn(|cx| {
        if sigterm.poll_recv(cx).is_ready() {
            return Poll::Ready(Some(libc::SIGTERM));
        }
        if sigint.poll_recv(cx).is_ready() {
            return Poll::Ready(Some(libc::SIGINT));
        }
        if let Some(hup) = sighup.as_mut()
            && hup.poll_recv(cx).is_ready()
        {
            return Poll::Ready(Some(libc::SIGHUP));
        }
        Poll::Ready(None)
    })
    .await
}

async fn run_queued(opts: RunOptions) -> u8 {
    let target = match resolve_target(opts.data_dir.as_deref(), opts.namespace) {
        Ok(target) => target,
        Err(message) => {
            let _ = writeln!(io::stderr(), "minicode: {message}");
            return EXIT_DAEMON;
        }
    };
    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(sig) => sig,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot listen for SIGTERM: {error}");
            return EXIT_DAEMON;
        }
    };
    let mut sigint = match signal(SignalKind::interrupt()) {
        Ok(sig) => sig,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot listen for SIGINT: {error}");
            return EXIT_DAEMON;
        }
    };
    let mut sighup = if sighup_is_ignored() {
        None
    } else {
        signal(SignalKind::hangup()).ok()
    };

    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd.display().to_string(),
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "minicode: cannot read current directory: {error}"
            );
            return EXIT_DAEMON;
        }
    };
    let job_id = Uuid::now_v7().to_string();
    let title = opts
        .label
        .clone()
        .unwrap_or_else(|| default_title(&opts.command));
    let pid = std::process::id();
    let started_at =
        minicode_platform::process::started_at(pid).unwrap_or_else(|| format!("pid-{pid}"));
    let mut sent_env_names = Vec::new();
    let remote = if opts.on.is_some() {
        let mut env = std::collections::BTreeMap::new();
        for name in &opts.env_names {
            match std::env::var(name) {
                Ok(value) => {
                    env.insert(name.clone(), value);
                    sent_env_names.push(name.clone());
                }
                Err(_) => {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: --env {name} is not set in the current environment"
                    );
                    return EXIT_USAGE;
                }
            }
        }
        sent_env_names.sort();
        sent_env_names.dedup();
        Some(JobRemoteSpec {
            argv: opts
                .command
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
            env,
            inline_env: opts.inline_env.clone(),
            include: opts.include.clone(),
            collect: opts.collect.clone(),
            fresh: opts.fresh,
            detach: opts.detach,
            keep_remote: opts.keep_remote,
        })
    } else {
        None
    };
    let submit_params = JobSubmitParams {
        app: None,
        job_id: job_id.clone(),
        cwd,
        title,
        locks: opts.locks.clone(),
        timeout_ms: opts
            .timeout
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        max_wait_ms: opts
            .max_wait
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        owner: ProcessRef { pid, started_at },
        on: opts.on.clone(),
        remote,
    };

    let wait_deadline = opts.max_wait.map(|d| Instant::now() + d);
    let mut client = match connect_until(
        &target,
        wait_deadline,
        EXIT_TEMPFAIL,
        &mut sigterm,
        &mut sigint,
        &mut sighup,
    )
    .await
    {
        Ok(client) => client,
        Err(code) => return code,
    };

    let submitted = loop {
        tokio::select! {
            res = client.call::<JobsSubmit>(submit_params.clone()) => match res {
                Ok(result) => break result,
                Err(CallError::Server(error)) => {
                    let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                    return EXIT_DAEMON;
                }
                Err(_) => {
                    client = match connect_until(
                        &target,
                        wait_deadline,
                        EXIT_TEMPFAIL,
                        &mut sigterm,
                        &mut sigint,
                        &mut sighup,
                    )
                    .await
                    {
                        Ok(client) => client,
                        Err(code) => return code,
                    };
                }
            },
            _ = sigterm.recv() => {
                let _ = withdraw_job(&client, &job_id, None).await;
                return 128 + libc::SIGTERM as u8;
            }
            _ = sigint.recv() => {
                let _ = withdraw_job(&client, &job_id, None).await;
                return 128 + libc::SIGINT as u8;
            }
            _ = recv_opt(&mut sighup) => {
                let _ = withdraw_job(&client, &job_id, None).await;
                return 128 + libc::SIGHUP as u8;
            }
        }
    };

    if opts.on.is_some() {
        return remote::follow_remote_job(
            &target,
            client,
            &submitted.job.id,
            opts.detach,
            &sent_env_names,
            &mut sigterm,
            &mut sigint,
            &mut sighup,
        )
        .await;
    }

    if !submitted.admitted {
        let mut last_pos = submitted.position;
        if let Some(pos) = last_pos {
            print_waiting(
                pos,
                submitted.ahead,
                &submitted.idle_machines,
                target.grant.is_some(),
            );
        }
        let admitted = wait_for_admission(
            &target,
            &mut client,
            &job_id,
            wait_deadline,
            &mut last_pos,
            &mut sigterm,
            &mut sigint,
            &mut sighup,
        )
        .await;
        if let Err(code) = admitted {
            return code;
        }
    }

    let signal_stop_by = if target.grant.is_some() {
        JobStopBy::Agent
    } else {
        JobStopBy::User
    };
    if let Some(sig) = poll_pending_signal(&mut sigterm, &mut sigint, &mut sighup).await {
        let _ = report_finished(
            &target,
            Some(client),
            &job_id,
            JobOutcome::Stopped { by: signal_stop_by },
        )
        .await;
        return 128 + sig as u8;
    }

    let self_exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot locate executable: {error}");
            return EXIT_DAEMON;
        }
    };
    let (output, tap) = match OutputTap::open(&self_exe) {
        Ok(opened) => opened.unzip(),
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "minicode: cannot record this command's output in the job log: {error}"
            );
            (None, None)
        }
    };
    let mut holder = match HeldChild::spawn_with_output(&self_exe, &job_id, &opts.command, output) {
        Ok(holder) => holder,
        Err(error) => {
            let outcome = JobOutcome::NotStarted {
                message: error.to_string(),
            };
            let _ = report_finished(&target, Some(client), &job_id, outcome).await;
            let _ = writeln!(io::stderr(), "minicode: cannot start command: {error}");
            return if error.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
        }
    };

    let started_params = JobStartedParams {
        app: None,
        job_id: job_id.clone(),
        pid: holder.pid(),
        started_at: holder.started_at().to_owned(),
    };
    let started_ok = report_started(
        &target,
        &mut client,
        &started_params,
        &mut sigterm,
        &mut sigint,
        &mut sighup,
    )
    .await;
    if let Err(code) = started_ok {
        holder.abort();
        if code > 128 {
            let _ = report_finished(
                &target,
                Some(client),
                &job_id,
                JobOutcome::Stopped { by: signal_stop_by },
            )
            .await;
        }
        return code;
    }

    if let Some(sig) = poll_pending_signal(&mut sigterm, &mut sigint, &mut sighup).await {
        holder.abort();
        let _ = report_finished(
            &target,
            Some(client),
            &job_id,
            JobOutcome::Stopped { by: signal_stop_by },
        )
        .await;
        return 128 + sig as u8;
    }

    if let Err(error) = holder.release() {
        holder.abort();
        let outcome = JobOutcome::NotStarted {
            message: error.to_string(),
        };
        let _ = report_finished(&target, Some(client), &job_id, outcome).await;
        let _ = writeln!(io::stderr(), "minicode: cannot release command: {error}");
        return EXIT_DAEMON;
    }

    let run_timeout = opts.timeout.map(|d| tokio::time::Instant::now() + d);
    let follow_cancel = CancellationToken::new();
    let (stop_tx, mut stop_rx) = mpsc::unbounded_channel();
    let follow_task = tokio::spawn(follow_while_running(
        target.clone(),
        Some(client),
        job_id.clone(),
        stop_tx,
        follow_cancel.clone(),
    ));

    let recorder = tap.map(|tap| OutputRecorder::start(target.clone(), job_id.clone(), tap));

    let child_pid = holder.pid();
    let mut child = holder.into_child();
    let (exit_tx, mut exit_rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait());
    });

    let mut int_deadline: Option<tokio::time::Instant> = None;
    let mut saw_sigint = false;
    let mut stop_override: Option<(JobStopBy, u8)> = None;
    let mut stop_tree: Option<ChildTree> = None;
    let mut forwarded_tree: Option<ChildTree> = None;
    let mut live_tree = ChildTree::capture(child_pid);
    let mut tree_poll = TREE_POLL_START;
    let mut next_tree_poll = tokio::time::Instant::now() + tree_poll;
    let mut kill_deadline: Option<tokio::time::Instant> = None;

    let exit_status = loop {
        tokio::select! {
            res = &mut exit_rx => {
                break res.ok().and_then(Result::ok);
            }
            _ = tokio::time::sleep_until(next_tree_poll) => {
                live_tree.refresh();
                tree_poll = (tree_poll * 2).min(TREE_POLL_MAX);
                next_tree_poll = tokio::time::Instant::now() + tree_poll;
            }
            _ = sigterm.recv() => {
                live_tree.refresh();
                match forwarded_tree.as_mut() {
                    Some(tree) => tree.refresh(),
                    None => forwarded_tree = Some(ChildTree::capture(child_pid)),
                }
                send_signal(child_pid, libc::SIGTERM);
            }
            _ = recv_opt(&mut sighup) => {
                live_tree.refresh();
                match forwarded_tree.as_mut() {
                    Some(tree) => tree.refresh(),
                    None => forwarded_tree = Some(ChildTree::capture(child_pid)),
                }
                send_signal(child_pid, libc::SIGHUP);
            }
            _ = sigint.recv() => {
                saw_sigint = true;
                live_tree.refresh();
                if int_deadline.is_none() {
                    int_deadline = Some(tokio::time::Instant::now() + INT_GRACE);
                }
            }
            _ = sleep_until_opt(int_deadline) => {
                int_deadline = None;
                live_tree.refresh();
                match forwarded_tree.as_mut() {
                    Some(tree) => tree.refresh(),
                    None => forwarded_tree = Some(ChildTree::capture(child_pid)),
                }
                send_signal(child_pid, libc::SIGINT);
            }
            _ = sleep_until_opt(run_timeout), if stop_override.is_none() => {
                let _ = writeln!(io::stderr(), "minicode: command exceeded --timeout; stopping");
                stop_override = Some((JobStopBy::Timeout, EXIT_TIMEOUT));
                live_tree.refresh();
                let mut tree = ChildTree::capture(child_pid);
                tree.signal(libc::SIGTERM);
                stop_tree = Some(tree);
                kill_deadline = Some(tokio::time::Instant::now() + STOP_GRACE);
            }
            _ = sleep_until_opt(kill_deadline) => {
                kill_deadline = None;
                if let Some(tree) = stop_tree.as_mut() {
                    tree.kill();
                } else {
                    send_signal(child_pid, libc::SIGKILL);
                }
            }
            stop = stop_rx.recv() => {
                if let Some((by, grace_ms)) = stop && stop_override.is_none() {
                    let code = if by == JobStopBy::Battery {
                        let _ = writeln!(io::stderr(), "minicode: stopping command: battery below stop floor");
                        EXIT_TEMPFAIL
                    } else {
                        let _ = writeln!(io::stderr(), "minicode: stopping command (requested by {})", by.as_str());
                        128 + libc::SIGTERM as u8
                    };
                    stop_override = Some((by, code));
                    live_tree.refresh();
                    let mut tree = ChildTree::capture(child_pid);
                    tree.signal(libc::SIGTERM);
                    stop_tree = Some(tree);
                    kill_deadline = Some(
                        tokio::time::Instant::now() + Duration::from_millis(grace_ms.max(100))
                    );
                }
            }
        }
    };

    let interrupted_exit = saw_sigint
        || forwarded_tree.is_some()
        || exit_status.is_some_and(|status| {
            status.signal().is_some()
                || status.code().is_some_and(|code| {
                    code == 128 + libc::SIGINT
                        || code == 128 + libc::SIGTERM
                        || code == 128 + libc::SIGHUP
                })
        });

    if let Some(mut tree) = stop_tree {
        tree.kill();
        live_tree.kill();
    } else if interrupted_exit {
        if let Some(mut tree) = forwarded_tree {
            terminate_tree(&mut tree).await;
        }
        terminate_tree(&mut live_tree).await;
    }
    if let Some(recorder) = recorder {
        recorder.finish().await;
    }
    follow_cancel.cancel();
    let recovered_client = follow_task.await.ok().flatten();

    let (outcome, exit_code) = match (stop_override, exit_status) {
        (Some((by, code)), _) => (JobOutcome::Stopped { by }, code),
        (None, Some(status)) => {
            if let Some(code) = status.code() {
                (JobOutcome::Exited { code }, u8::try_from(code).unwrap_or(1))
            } else if let Some(sig) = status.signal() {
                (
                    JobOutcome::Signaled { signal: sig },
                    u8::try_from(128 + sig).unwrap_or(128),
                )
            } else {
                (
                    JobOutcome::Lost {
                        message: "command exited without status".to_owned(),
                    },
                    EXIT_DAEMON,
                )
            }
        }
        (None, None) => (
            JobOutcome::Lost {
                message: "failed to read command exit status".to_owned(),
            },
            EXIT_DAEMON,
        ),
    };

    let _ = report_finished(&target, recovered_client, &job_id, outcome).await;
    exit_code
}

fn send_signal(pid: u32, sig: i32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid > 0 {
        minicode_platform::process::held::send_pid_signal(pid, sig);
    }
}

async fn terminate_tree(tree: &mut ChildTree) {
    if tree.is_empty() {
        return;
    }
    tree.signal(libc::SIGTERM);
    let deadline = tokio::time::Instant::now() + STOP_GRACE;
    while tokio::time::Instant::now() < deadline && !tree.is_empty() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !tree.is_empty() {
        tree.kill();
    }
}

pub(super) async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}
