use std::io::{self, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use minicode_client::{CallError, Client, ClientOptions, ConnectError, Endpoint, Step};
use minicode_harness::api::{CLI_ENDPOINT_ENV, CLI_TOKEN_ENV};
use minicode_kernel::testing;
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowEvent, JobFollowParams, JobOutcome, JobStartedParams, JobStopBy,
    JobStopParams, JobsFinished, JobsFollowTopic, JobsStarted, JobsStop,
};
use minicode_protocol::{AppId, ByeReason, ClientKind, Namespace};
use tokio::signal::unix::Signal;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    CONNECT_TIMEOUT, EXIT_DAEMON, EXIT_TEMPFAIL, FINISH_RETRY_WINDOW, NOTICE_REPEAT, RETRY_MAX,
    RETRY_START, recv_opt, sleep_until_opt,
};
use crate::daemon::cli;

#[derive(Clone)]
pub(in crate::agent_cli) struct ConnectionTarget {
    pub(super) socket: PathBuf,
    pub(super) grant: Option<String>,
}

pub(in crate::agent_cli) enum ConnectFailure {
    Transient(String),
    Fatal(String),
}

pub(in crate::agent_cli) fn resolve_target(
    data_dir: Option<&Path>,
    namespace: Option<Namespace>,
) -> Result<ConnectionTarget, String> {
    if data_dir.is_none()
        && let (Some(endpoint), Some(token)) = (
            std::env::var_os(CLI_ENDPOINT_ENV),
            std::env::var(CLI_TOKEN_ENV).ok(),
        )
    {
        let socket = PathBuf::from(endpoint);
        if !socket.is_absolute() {
            return Err(format!(
                "{CLI_ENDPOINT_ENV} must be an absolute socket path, not {}",
                socket.display()
            ));
        }
        if testing::test_mode() {
            testing::require_under_root(&socket).map_err(|error| error.to_string())?;
        }
        return Ok(ConnectionTarget {
            socket,
            grant: Some(token),
        });
    }
    let home = testing::user_home().map_err(|error| error.to_string())?;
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

pub(in crate::agent_cli) async fn connect_once(
    target: &ConnectionTarget,
) -> Result<Client, ConnectFailure> {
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

pub(super) enum ConnectStop {
    Timeout,
    Signal(i32),
    Fatal(u8),
}

pub(super) async fn connect_until_bounded(
    target: &ConnectionTarget,
    deadline: Option<tokio::time::Instant>,
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> Result<Client, ConnectStop> {
    let mut backoff = RETRY_START;
    let mut last_notice: Option<tokio::time::Instant> = None;
    loop {
        let now = tokio::time::Instant::now();
        if let Some(limit) = deadline
            && now >= limit
        {
            return Err(ConnectStop::Timeout);
        }
        let attempt = match deadline {
            Some(limit) => match tokio::time::timeout_at(limit, connect_once(target)).await {
                Ok(res) => res,
                Err(_) => return Err(ConnectStop::Timeout),
            },
            None => connect_once(target).await,
        };
        match attempt {
            Ok(client) => return Ok(client),
            Err(ConnectFailure::Fatal(message)) => {
                let _ = writeln!(io::stderr(), "minicode: {message}");
                return Err(ConnectStop::Fatal(EXIT_DAEMON));
            }
            Err(ConnectFailure::Transient(message)) => {
                let now = tokio::time::Instant::now();
                if last_notice
                    .is_none_or(|prev| now.saturating_duration_since(prev) >= NOTICE_REPEAT)
                {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: daemon unavailable ({message}); waiting for it to answer"
                    );
                    last_notice = Some(now);
                }
                let sleep_for = match deadline {
                    Some(limit) if now >= limit => return Err(ConnectStop::Timeout),
                    Some(limit) => backoff.min(limit.saturating_duration_since(now)),
                    None => backoff,
                };
                tokio::select! {
                    _ = tokio::time::sleep(sleep_for) => {}
                    _ = sigterm.recv() => return Err(ConnectStop::Signal(libc::SIGTERM)),
                    _ = sigint.recv() => return Err(ConnectStop::Signal(libc::SIGINT)),
                    _ = recv_opt(sighup) => return Err(ConnectStop::Signal(libc::SIGHUP)),
                }
                backoff = (backoff * 2).min(RETRY_MAX);
            }
        }
    }
}

pub(super) async fn connect_until(
    target: &ConnectionTarget,
    deadline: Option<Instant>,
    on_timeout_code: u8,
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> Result<Client, u8> {
    match connect_until_bounded(target, deadline.map(Into::into), sigterm, sigint, sighup).await {
        Ok(client) => Ok(client),
        Err(ConnectStop::Timeout) => {
            let _ = writeln!(
                io::stderr(),
                "minicode: timed out waiting for the Minicode daemon"
            );
            Err(on_timeout_code)
        }
        Err(ConnectStop::Signal(sig)) => Err(128 + sig as u8),
        Err(ConnectStop::Fatal(code)) => Err(code),
    }
}

pub(super) async fn follow_while_running(
    target: ConnectionTarget,
    mut client: Option<Client>,
    job_id: String,
    stop_tx: mpsc::UnboundedSender<(JobStopBy, u64)>,
    cancel: CancellationToken,
) -> Option<Client> {
    let mut backoff = RETRY_START;
    loop {
        if cancel.is_cancelled() {
            return client;
        }
        if client.is_none() {
            match tokio::select! {
                () = cancel.cancelled() => return None,
                res = connect_once(&target) => res,
            } {
                Ok(conn) => {
                    client = Some(conn);
                    backoff = RETRY_START;
                }
                Err(ConnectFailure::Fatal(_)) => return None,
                Err(ConnectFailure::Transient(_)) => {
                    tokio::select! {
                        () = cancel.cancelled() => return None,
                        _ = tokio::time::sleep(backoff) => {}
                    }
                    backoff = (backoff * 2).min(RETRY_MAX);
                    continue;
                }
            }
        }
        let Some(conn) = client.as_ref() else {
            continue;
        };
        let sub_res = tokio::select! {
            () = cancel.cancelled() => return client,
            res = conn.subscribe::<JobsFollowTopic>(
                JobFollowParams {
                    app: None,
                    job_id: job_id.clone(),
                },
                None,
            ) => res,
        };
        let mut sub = match sub_res {
            Ok(sub) => {
                backoff = RETRY_START;
                sub
            }
            Err(_) => {
                client = None;
                tokio::select! {
                    () = cancel.cancelled() => return None,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(RETRY_MAX);
                continue;
            }
        };
        loop {
            tokio::select! {
                () = cancel.cancelled() => return client,
                step = sub.next() => match step {
                    Some(Ok(
                        Step::Snapshot { data: JobFollowEvent::Stop { by, grace_ms }, .. }
                        | Step::Event { data: JobFollowEvent::Stop { by, grace_ms }, .. }
                    )) => {
                        let _ = stop_tx.send((by, grace_ms));
                    }
                    Some(Ok(
                        Step::Snapshot { data: JobFollowEvent::Ended { .. }, .. }
                        | Step::Event { data: JobFollowEvent::Ended { .. }, .. }
                    )) => {
                        return client;
                    }
                    Some(Ok(Step::End { .. })) | Some(Err(_)) | None => {
                        client = None;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "signal channels and queue state belong to the wait loop"
)]
pub(super) async fn wait_for_admission(
    target: &ConnectionTarget,
    client: &mut Client,
    job_id: &str,
    deadline: Option<Instant>,
    last_pos: &mut Option<u32>,
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> Result<(), u8> {
    let mut last_notice = Instant::now();
    let mut last_ahead = 0_u32;
    let mut last_idle: Vec<String> = Vec::new();
    loop {
        let mut sub = match client
            .subscribe::<JobsFollowTopic>(
                JobFollowParams {
                    app: None,
                    job_id: job_id.to_owned(),
                },
                None,
            )
            .await
        {
            Ok(sub) => sub,
            Err(CallError::Server(error)) => {
                let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                return Err(EXIT_DAEMON);
            }
            Err(_) => {
                tokio::time::sleep(RETRY_START).await;
                *client =
                    connect_until(target, deadline, EXIT_TEMPFAIL, sigterm, sigint, sighup).await?;
                continue;
            }
        };
        loop {
            let deadline_sleep = deadline.map(|limit| {
                tokio::time::Instant::now() + limit.saturating_duration_since(Instant::now())
            });
            let repeat_at =
                tokio::time::Instant::now() + NOTICE_REPEAT.saturating_sub(last_notice.elapsed());
            tokio::select! {
                step = sub.next() => match step {
                    Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) => match data {
                        JobFollowEvent::Queued { position, ahead, idle_machines, .. } => {
                            last_ahead = ahead;
                            last_idle = idle_machines.clone();
                            if *last_pos != Some(position) {
                                *last_pos = Some(position);
                                last_notice = Instant::now();
                                print_waiting(
                                    position,
                                    ahead,
                                    &idle_machines,
                                    target.grant.is_some(),
                                );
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
                    Some(Ok(Step::End { .. })) | Some(Err(_)) | None => {
                        *client = connect_until(
                            target,
                            deadline,
                            EXIT_TEMPFAIL,
                            sigterm,
                            sigint,
                            sighup,
                        )
                        .await?;
                        break;
                    }
                    Some(Ok(Step::Bytes { .. } | Step::Replay { .. })) => {}
                },
                _ = tokio::time::sleep_until(repeat_at) => {
                    last_notice = Instant::now();
                    if let Some(pos) = *last_pos {
                        print_waiting(pos, last_ahead, &last_idle, target.grant.is_some());
                    }
                }
                _ = sleep_until_opt(deadline_sleep) => {
                    let _ = withdraw_job(client, job_id, Some(JobStopBy::MaxWait)).await;
                    let _ = writeln!(io::stderr(), "minicode: --max-wait expired in queue");
                    return Err(EXIT_TEMPFAIL);
                }
                _ = sigterm.recv() => {
                    let _ = withdraw_job(client, job_id, None).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGTERM before start; command did not run");
                    return Err(128 + libc::SIGTERM as u8);
                }
                _ = sigint.recv() => {
                    let _ = withdraw_job(client, job_id, None).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGINT before start; command did not run");
                    return Err(128 + libc::SIGINT as u8);
                }
                _ = recv_opt(sighup) => {
                    let _ = withdraw_job(client, job_id, None).await;
                    let _ = writeln!(io::stderr(), "minicode: SIGHUP before start; command did not run");
                    return Err(128 + libc::SIGHUP as u8);
                }
            }
        }
    }
}

pub(super) async fn report_started(
    target: &ConnectionTarget,
    client: &mut Client,
    params: &JobStartedParams,
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> Result<(), u8> {
    let deadline = Some(Instant::now() + Duration::from_secs(10));
    loop {
        tokio::select! {
            res = client.call::<JobsStarted>(params.clone()) => match res {
                Ok(_) => return Ok(()),
                Err(CallError::Server(error)) => {
                    let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                    return Err(EXIT_DAEMON);
                }
                Err(_) => {
                    *client = connect_until(
                        target,
                        deadline,
                        EXIT_DAEMON,
                        sigterm,
                        sigint,
                        sighup,
                    )
                    .await?;
                }
            },
            _ = sigterm.recv() => return Err(128 + libc::SIGTERM as u8),
            _ = sigint.recv() => return Err(128 + libc::SIGINT as u8),
            _ = recv_opt(sighup) => return Err(128 + libc::SIGHUP as u8),
        }
    }
}

pub(super) async fn report_finished(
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

pub(super) async fn withdraw_job(client: &Client, job_id: &str, by: Option<JobStopBy>) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(2),
            client.call::<JobsStop>(JobStopParams {
                app: None,
                job_id: job_id.to_owned(),
                by,
            }),
        )
        .await,
        Ok(Ok(_))
    )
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

pub(super) fn print_waiting(
    position: u32,
    ahead: u32,
    idle_machines: &[String],
    can_offload: bool,
) {
    let _ = writeln!(
        io::stderr(),
        "minicode: waiting in queue (position {position}, {ahead} ahead)"
    );
    if can_offload && let Some(machine) = idle_machines.first() {
        let _ = writeln!(
            io::stderr(),
            "minicode: {machine} is idle, add --on {machine} to run there"
        );
    }
}
