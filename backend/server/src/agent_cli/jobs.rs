mod commands;

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use minicode_client::{CallError, Client, ClientOptions, ConnectError, Endpoint, Step};
use minicode_harness::api::{CLI_ENDPOINT_ENV, CLI_TOKEN_ENV};
use minicode_kernel::testing;
use minicode_platform::process::held::{HeldChild, JOB_ID_ENV, exec_direct, sighup_is_ignored};
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowEvent, JobFollowParams, JobOutcome, JobRemoteSpec,
    JobStartedParams, JobStopBy, JobStopParams, JobSubmitParams, JobsFinished, JobsFollowTopic,
    JobsStarted, JobsStop, JobsSubmit, ProcessRef,
};
use minicode_protocol::{AppId, ByeReason, ClientKind, Namespace};
use tokio::signal::unix::{SignalKind, signal};
use uuid::Uuid;

use self::commands::{get_command, list_command, status_command, stop_command, wait_command};
use crate::daemon::cli;

const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(20 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const RETRY_START: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(2);
const FINISH_RETRY_WINDOW: Duration = Duration::from_secs(30);
const INT_GRACE: Duration = Duration::from_secs(1);
const STOP_GRACE: Duration = Duration::from_secs(5);
const EXIT_USAGE: u8 = 2;
const EXIT_TEMPFAIL: u8 = 75;
const EXIT_TIMEOUT: u8 = 124;
const EXIT_DAEMON: u8 = 125;

const JOBS_USAGE: &str = "minicode-cli jobs: queue and run heavy commands through Minicode.

  minicode-cli jobs run [options] -- <command> [args...]
      --label <text>         short title for the queue (default: program and first word)
      --lock <name>          named lock (repeatable)
      --timeout <duration>   bound the command run after it starts (e.g. 40m, 120s)
      --max-wait <duration>  bound time spent waiting in the queue (default: 20m)
      --on <machine>         run on another connected machine
      --inline-env <NAME>    mark an inline environment variable for remote runs
      --env <NAME>           send an environment variable to a remote machine
      --include <path>       include an ignored file or directory for a remote run
      --collect <path>       collect an output file from a remote run
      --fresh                use a clean workspace on a remote machine
      --detach               submit a remote job without waiting for it to finish

  minicode-cli jobs status               show slots, running jobs and waiters
  minicode-cli jobs list [--active]      list jobs as JSON
  minicode-cli jobs get --jobId <id>     inspect one job as JSON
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
    max_wait: Duration,
    on: Option<String>,
    inline_env: Vec<String>,
    env_names: Vec<String>,
    include: Vec<String>,
    collect: Vec<String>,
    fresh: bool,
    detach: bool,
    data_dir: Option<PathBuf>,
    namespace: Option<Namespace>,
    command: Vec<OsString>,
}

fn parse_run(args: Vec<OsString>) -> Result<RunOptions, String> {
    let mut opts = RunOptions {
        label: None,
        locks: Vec::new(),
        timeout: None,
        max_wait: DEFAULT_MAX_WAIT,
        on: None,
        inline_env: Vec::new(),
        env_names: Vec::new(),
        include: Vec::new(),
        collect: Vec::new(),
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
            return Err(JOBS_USAGE.to_owned());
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
            "--max-wait" => opts.max_wait = parse_duration(&next(&mut index, flag)?)?,
            "--on" => opts.on = Some(next(&mut index, flag)?),
            "--inline-env" => opts.inline_env.push(next(&mut index, flag)?),
            "--env" => opts.env_names.push(next(&mut index, flag)?),
            "--include" => opts.include.push(next(&mut index, flag)?),
            "--collect" => opts.collect.push(next(&mut index, flag)?),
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
    Ok(opts)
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
        Ok(opts) => opts,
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

struct ConnectionTarget {
    socket: PathBuf,
    grant: Option<String>,
}

fn resolve_target(
    data_dir: Option<&Path>,
    namespace: Option<Namespace>,
) -> Result<ConnectionTarget, String> {
    if let (Some(endpoint), Some(token)) = (
        std::env::var_os(CLI_ENDPOINT_ENV),
        std::env::var(CLI_TOKEN_ENV).ok(),
    ) {
        let socket = PathBuf::from(endpoint);
        if !socket.is_absolute() {
            return Err(format!(
                "{CLI_ENDPOINT_ENV} must be an absolute socket path, not {}",
                socket.display()
            ));
        }
        return Ok(ConnectionTarget {
            socket,
            grant: Some(token),
        });
    }
    let home = testing::user_home().map_err(|error| error.message)?;
    let namespace = match namespace {
        Some(ns) => ns,
        None => match std::env::var("MINICODE_NAMESPACE").ok().as_deref() {
            Some("dev") => Namespace::Dev,
            Some("prod") | None => Namespace::Prod,
            Some(other) => {
                return Err(format!(
                    "invalid MINICODE_NAMESPACE {other:?}; expected dev or prod"
                ));
            }
        },
    };
    let place = cli::resolve(namespace, data_dir, None, home.as_deref(), false)?;
    if testing::test_mode() {
        testing::require_under_root(place.data.root()).map_err(|error| error.to_string())?;
    }
    Ok(ConnectionTarget {
        socket: place.data.socket(),
        grant: None,
    })
}

async fn connect_once(target: &ConnectionTarget) -> Result<Client, ConnectFailure> {
    if !std::fs::metadata(&target.socket).is_ok_and(|meta| meta.file_type().is_socket()) {
        return Err(ConnectFailure::Transient(format!(
            "socket {} is not listening",
            target.socket.display()
        )));
    }
    let options = match &target.grant {
        Some(token) => ClientOptions {
            id: format!("minicode-cli-job-{}", Uuid::new_v4()),
            kind: ClientKind::Agent,
            name: "minicode-cli".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: Some(token.clone()),
            features: Vec::new(),
            observer: None,
        },
        None => ClientOptions {
            id: format!("minicode-cli-job-{}", Uuid::new_v4()),
            kind: ClientKind::Cli,
            name: "minicode-cli".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    };
    match tokio::time::timeout(
        CONNECT_TIMEOUT,
        Client::connect(Endpoint::Socket(target.socket.clone()), options),
    )
    .await
    {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(ConnectError::Refused {
            reason: ByeReason::GrantRefused,
            message,
            ..
        })) => Err(ConnectFailure::Fatal(message)),
        Ok(Err(error)) => Err(ConnectFailure::Transient(error.to_string())),
        Err(_) => Err(ConnectFailure::Transient("timed out".to_owned())),
    }
}

enum ConnectFailure {
    Transient(String),
    Fatal(String),
}

async fn connect_until(
    target: &ConnectionTarget,
    deadline: Instant,
    sigterm: &mut tokio::signal::unix::Signal,
    sigint: &mut tokio::signal::unix::Signal,
    sighup: &mut Option<tokio::signal::unix::Signal>,
) -> Result<Client, u8> {
    let mut backoff = RETRY_START;
    let mut warned = false;
    loop {
        match connect_once(target).await {
            Ok(client) => return Ok(client),
            Err(ConnectFailure::Fatal(message)) => {
                let _ = writeln!(io::stderr(), "minicode: {message}");
                return Err(EXIT_DAEMON);
            }
            Err(ConnectFailure::Transient(message)) => {
                if !warned {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: daemon unavailable ({message}); waiting for it to answer"
                    );
                    warned = true;
                }
                let now = Instant::now();
                if now >= deadline {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: timed out waiting for the Minicode daemon"
                    );
                    return Err(EXIT_TEMPFAIL);
                }
                let sleep_for = backoff.min(deadline.saturating_duration_since(now));
                tokio::select! {
                    _ = tokio::time::sleep(sleep_for) => {}
                    _ = sigterm.recv() => return Err(128 + libc::SIGTERM as u8),
                    _ = sigint.recv() => return Err(128 + libc::SIGINT as u8),
                    _ = recv_opt(sighup) => return Err(128 + libc::SIGHUP as u8),
                }
                backoff = (backoff * 2).min(RETRY_MAX);
            }
        }
    }
}

async fn recv_opt(sig: &mut Option<tokio::signal::unix::Signal>) {
    match sig {
        Some(signal) => {
            let _ = signal.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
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
    let remote = opts.on.as_ref().map(|_| {
        let mut env = std::collections::BTreeMap::new();
        for name in opts.inline_env.iter().chain(opts.env_names.iter()) {
            if let Ok(value) = std::env::var(name) {
                env.insert(name.clone(), value);
            }
        }
        JobRemoteSpec {
            argv: opts
                .command
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
            env,
            include: opts.include.clone(),
            collect: opts.collect.clone(),
            fresh: opts.fresh,
            detach: opts.detach,
        }
    });
    let submit_params = JobSubmitParams {
        app: None,
        job_id: job_id.clone(),
        cwd,
        title,
        locks: opts.locks.clone(),
        timeout_ms: opts
            .timeout
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        max_wait_ms: Some(u64::try_from(opts.max_wait.as_millis()).unwrap_or(u64::MAX)),
        owner: ProcessRef { pid, started_at },
        on: opts.on.clone(),
        remote,
    };

    let wait_deadline = Instant::now() + opts.max_wait;
    let mut client = match connect_until(
        &target,
        wait_deadline,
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
        match client.call::<JobsSubmit>(submit_params.clone()).await {
            Ok(result) => break result,
            Err(CallError::Server(error)) => {
                let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                return EXIT_DAEMON;
            }
            Err(_) => {
                client = match connect_until(
                    &target,
                    wait_deadline,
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
        }
    };

    if opts.on.is_some() {
        let _ = writeln!(
            io::stderr(),
            "minicode: remote job {} submitted",
            submitted.job.id
        );
        return EXIT_DAEMON;
    }

    if !submitted.admitted {
        let mut last_pos = submitted.position;
        if let Some(pos) = last_pos {
            print_waiting(pos, submitted.ahead, &submitted.idle_machines);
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

    let self_exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot locate executable: {error}");
            return EXIT_DAEMON;
        }
    };
    let mut holder = match HeldChild::spawn(&self_exe, &job_id, &opts.command) {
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
        return code;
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

    let mut follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: job_id.clone(),
        })
        .await
        .ok();

    let child_pid = holder.pid();
    let mut child = holder.into_child();
    let (exit_tx, mut exit_rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait());
    });

    let run_timeout = opts.timeout.map(|d| tokio::time::Instant::now() + d);
    let mut int_deadline: Option<tokio::time::Instant> = None;
    let mut stop_override: Option<(JobStopBy, u8)> = None;
    let mut kill_deadline: Option<tokio::time::Instant> = None;

    let exit_status = loop {
        tokio::select! {
            res = &mut exit_rx => {
                break res.ok().and_then(Result::ok);
            }
            _ = sigterm.recv() => {
                send_signal(child_pid, libc::SIGTERM);
            }
            _ = recv_opt(&mut sighup) => {
                send_signal(child_pid, libc::SIGHUP);
            }
            _ = sigint.recv() => {
                if int_deadline.is_none() {
                    int_deadline = Some(tokio::time::Instant::now() + INT_GRACE);
                }
            }
            _ = sleep_until_opt(int_deadline) => {
                int_deadline = None;
                send_signal(child_pid, libc::SIGINT);
            }
            _ = sleep_until_opt(run_timeout), if stop_override.is_none() => {
                let _ = writeln!(io::stderr(), "minicode: command exceeded --timeout; stopping");
                stop_override = Some((JobStopBy::Timeout, EXIT_TIMEOUT));
                send_signal(child_pid, libc::SIGTERM);
                kill_deadline = Some(tokio::time::Instant::now() + STOP_GRACE);
            }
            _ = sleep_until_opt(kill_deadline) => {
                kill_deadline = None;
                send_signal(child_pid, libc::SIGKILL);
            }
            step = next_follow_opt(&mut follow) => {
                match step {
                    Some(Step::Event { data: JobFollowEvent::Stop { by, grace_ms }, .. })
                    | Some(Step::Snapshot { data: JobFollowEvent::Stop { by, grace_ms }, .. }) => {
                        if stop_override.is_none() {
                            let code = if by == JobStopBy::Battery {
                                let _ = writeln!(io::stderr(), "minicode: stopping command: battery below stop floor");
                                EXIT_TEMPFAIL
                            } else {
                                let _ = writeln!(io::stderr(), "minicode: stopping command (requested by {})", by.as_str());
                                128 + libc::SIGTERM as u8
                            };
                            stop_override = Some((by, code));
                            send_signal(child_pid, libc::SIGTERM);
                            kill_deadline = Some(
                                tokio::time::Instant::now() + Duration::from_millis(grace_ms.max(100))
                            );
                        }
                    }
                    Some(Step::End { .. }) | None => {
                        follow = None;
                    }
                    _ => {}
                }
            }
        }
    };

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

    let _ = report_finished(&target, Some(client), &job_id, outcome).await;
    exit_code
}

#[allow(
    clippy::too_many_arguments,
    reason = "signal channels and queue state belong to the wait loop"
)]
async fn wait_for_admission(
    target: &ConnectionTarget,
    client: &mut Client,
    job_id: &str,
    deadline: Instant,
    last_pos: &mut Option<u32>,
    sigterm: &mut tokio::signal::unix::Signal,
    sigint: &mut tokio::signal::unix::Signal,
    sighup: &mut Option<tokio::signal::unix::Signal>,
) -> Result<(), u8> {
    loop {
        let mut sub = match client
            .subscribe::<JobsFollowTopic>(JobFollowParams {
                app: None,
                job_id: job_id.to_owned(),
            })
            .await
        {
            Ok(sub) => sub,
            Err(_) => {
                *client = connect_until(target, deadline, sigterm, sigint, sighup).await?;
                continue;
            }
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            tokio::select! {
                step = sub.next() => match step {
                    Step::Snapshot { data, .. } | Step::Event { data, .. } => match data {
                        JobFollowEvent::Queued { position, ahead, idle_machines } => {
                            if *last_pos != Some(position) {
                                *last_pos = Some(position);
                                print_waiting(position, ahead, &idle_machines);
                            }
                        }
                        JobFollowEvent::Admitted => return Ok(()),
                        JobFollowEvent::Stop { by, .. } => {
                            return Err(ended_before_start(JobOutcome::Stopped { by }));
                        }
                        JobFollowEvent::Ended { outcome } => {
                            return Err(ended_before_start(outcome));
                        }
                        JobFollowEvent::Unknown => {}
                    },
                    Step::End { .. } => {
                        *client = connect_until(target, deadline, sigterm, sigint, sighup).await?;
                        break;
                    }
                    Step::Bytes { .. } | Step::Replay { .. } => {}
                },
                _ = tokio::time::sleep(remaining) => {
                    let _ = withdraw_job(client, job_id, JobStopBy::MaxWait).await;
                    let _ = writeln!(io::stderr(), "minicode: --max-wait expired in queue");
                    return Err(EXIT_TEMPFAIL);
                }
                _ = sigterm.recv() => {
                    let _ = withdraw_job(client, job_id, JobStopBy::User).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGTERM before start; command did not run");
                    return Err(128 + libc::SIGTERM as u8);
                }
                _ = sigint.recv() => {
                    let _ = withdraw_job(client, job_id, JobStopBy::User).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGINT before start; command did not run");
                    return Err(128 + libc::SIGINT as u8);
                }
                _ = recv_opt(sighup) => {
                    let _ = withdraw_job(client, job_id, JobStopBy::User).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGHUP before start; command did not run");
                    return Err(128 + libc::SIGHUP as u8);
                }
            }
        }
    }
}

async fn report_started(
    target: &ConnectionTarget,
    client: &mut Client,
    params: &JobStartedParams,
    sigterm: &mut tokio::signal::unix::Signal,
    sigint: &mut tokio::signal::unix::Signal,
    sighup: &mut Option<tokio::signal::unix::Signal>,
) -> Result<(), u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match client.call::<JobsStarted>(params.clone()).await {
            Ok(_) => return Ok(()),
            Err(CallError::Server(error)) => {
                let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                return Err(EXIT_DAEMON);
            }
            Err(_) => {
                *client = connect_until(target, deadline, sigterm, sigint, sighup).await?;
            }
        }
    }
}

async fn report_finished(
    target: &ConnectionTarget,
    mut client: Option<Client>,
    job_id: &str,
    outcome: JobOutcome,
) {
    let deadline = Instant::now() + FINISH_RETRY_WINDOW;
    let mut backoff = RETRY_START;
    let params = JobFinishedParams {
        app: None,
        job_id: job_id.to_owned(),
        outcome,
    };
    while Instant::now() < deadline {
        if client.is_none() {
            client = connect_once(target).await.ok();
        }
        if let Some(conn) = client.as_ref() {
            match conn.call::<JobsFinished>(params.clone()).await {
                Ok(_) | Err(CallError::Server(_)) => return,
                Err(_) => client = None,
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(RETRY_MAX);
    }
}

async fn withdraw_job(client: &Client, job_id: &str, by: JobStopBy) {
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        client.call::<JobsStop>(JobStopParams {
            app: None,
            job_id: job_id.to_owned(),
            by: Some(by),
        }),
    )
    .await;
}

fn ended_before_start(outcome: JobOutcome) -> u8 {
    match outcome {
        JobOutcome::Stopped {
            by: JobStopBy::Battery,
        } => {
            let _ = writeln!(
                io::stderr(),
                "minicode: stopped before start (battery floor)"
            );
            EXIT_TEMPFAIL
        }
        JobOutcome::Stopped {
            by: JobStopBy::MaxWait,
        } => {
            let _ = writeln!(
                io::stderr(),
                "minicode: stopped before start (--max-wait expired)"
            );
            EXIT_TEMPFAIL
        }
        JobOutcome::Stopped { by } => {
            let _ = writeln!(
                io::stderr(),
                "minicode: stopped before start ({})",
                by.as_str()
            );
            EXIT_DAEMON
        }
        other => {
            let _ = writeln!(io::stderr(), "minicode: job ended before start ({other:?})");
            EXIT_DAEMON
        }
    }
}

fn print_waiting(position: u32, ahead: u32, idle_machines: &[String]) {
    if idle_machines.is_empty() {
        let _ = writeln!(
            io::stderr(),
            "minicode: waiting in queue (position {position}, {ahead} ahead)"
        );
    } else {
        let _ = writeln!(
            io::stderr(),
            "minicode: waiting in queue (position {position}, {ahead} ahead; idle machines: {})",
            idle_machines.join(", ")
        );
    }
}

fn send_signal(pid: u32, sig: i32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid > 0 {
        let _ = minicode_platform::process::held::send_pid_signal(pid, sig);
    }
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

async fn next_follow_opt(
    follow: &mut Option<minicode_client::Subscription<JobsFollowTopic>>,
) -> Option<Step<JobsFollowTopic>> {
    match follow {
        Some(sub) => Some(sub.next().await),
        None => std::future::pending().await,
    }
}
