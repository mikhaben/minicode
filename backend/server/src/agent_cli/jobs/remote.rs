use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{CallError, Client, Step, Subscription};
use minicode_protocol::jobs::{
    JobFollowEvent, JobFollowParams, JobGetParams, JobLogParams, JobOutcome, JobStopBy,
    JobsFollowTopic, JobsGet, JobsLogTopic,
};
use serde_json::json;
use tokio::signal::unix::Signal;

use super::connect::{ConnectionTarget, connect_until, withdraw_job};
use super::{EXIT_DAEMON, EXIT_TEMPFAIL, EXIT_TIMEOUT, RETRY_START, recv_opt, sleep_until_opt};

const REMOTE_STOP_WAIT: Duration = Duration::from_secs(10);
const STOP_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const POST_END_LOG_WAIT: Duration = Duration::from_secs(5);

#[allow(
    clippy::too_many_arguments,
    reason = "remote follow coordinates signals, log streaming and reconnects"
)]
pub(super) async fn follow_remote_job(
    target: &ConnectionTarget,
    mut client: Client,
    job_id: &str,
    detach: bool,
    sent_env: &[String],
    sigterm: &mut Signal,
    sigint: &mut Signal,
    sighup: &mut Option<Signal>,
) -> u8 {
    if !sent_env.is_empty() {
        let _ = writeln!(
            io::stderr(),
            "minicode: sending env: {}",
            sent_env.join(", ")
        );
    }
    if detach {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{}", json!({ "jobId": job_id }));
        let _ = out.flush();
        return 0;
    }

    let mut log_offset = 0_u64;
    let mut stop_signal: Option<i32> = None;
    let mut stop_confirmed = false;
    let mut stop_deadline: Option<tokio::time::Instant> = None;
    let mut stop_retry: Option<tokio::time::Instant> = None;
    let mut follow_ended: Option<JobOutcome> = None;
    let mut log_eof = false;
    let mut post_end_log_deadline: Option<tokio::time::Instant> = None;
    let mut last_wait_reason: Option<String> = None;

    let outcome = loop {
        if stop_signal.is_some() && !stop_confirmed {
            stop_confirmed = withdraw_job(&client, job_id, None).await;
            if stop_confirmed {
                stop_retry = None;
            }
        }
        let follow_res = if follow_ended.is_some() {
            Ok(None)
        } else {
            client
                .subscribe::<JobsFollowTopic>(
                    JobFollowParams {
                        app: None,
                        job_id: job_id.to_owned(),
                    },
                    None,
                )
                .await
                .map(Some)
        };
        let log_res = if log_eof {
            Ok(None)
        } else {
            client
                .subscribe::<JobsLogTopic>(
                    JobLogParams {
                        app: None,
                        job_id: job_id.to_owned(),
                        offset: log_offset,
                    },
                    None,
                )
                .await
                .map(Some)
        };
        let (mut follow_sub, mut log_sub) = match (follow_res, log_res) {
            (Ok(follow), Ok(log)) => (follow, log),
            (Err(CallError::Server(error)), _) | (_, Err(CallError::Server(error))) => {
                if let Some(outcome) = follow_ended.take() {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: warning: remote log ended before EOF: {}",
                        error.message
                    );
                    break outcome;
                }
                let _ = writeln!(io::stderr(), "minicode: {}", error.message);
                return EXIT_DAEMON;
            }
            _ => {
                if let Some(deadline) = post_end_log_deadline
                    && tokio::time::Instant::now() >= deadline
                    && let Some(outcome) = follow_ended.take()
                {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: warning: remote log stream ended before EOF"
                    );
                    break outcome;
                }
                tokio::time::sleep(RETRY_START).await;
                client =
                    match connect_until(target, None, EXIT_DAEMON, sigterm, sigint, sighup).await {
                        Ok(conn) => conn,
                        Err(code) => return code,
                    };
                continue;
            }
        };

        let mut reconnecting = false;

        while !(follow_ended.is_some() && log_eof) {
            tokio::select! {
                step = next_follow(&mut follow_sub), if follow_ended.is_none() && follow_sub.is_some() => match step {
                    Some(Ok(
                        Step::Snapshot { data: JobFollowEvent::Ended { outcome }, .. }
                        | Step::Event { data: JobFollowEvent::Ended { outcome }, .. }
                    )) => {
                        follow_ended = Some(outcome);
                        if !log_eof && post_end_log_deadline.is_none() {
                            post_end_log_deadline = Some(tokio::time::Instant::now() + POST_END_LOG_WAIT);
                        }
                    }
                    Some(Ok(
                        Step::Snapshot { data: JobFollowEvent::Queued { wait_reason: Some(reason), .. }, .. }
                        | Step::Event { data: JobFollowEvent::Queued { wait_reason: Some(reason), .. }, .. }
                    )) => {
                        if last_wait_reason.as_deref() != Some(reason.as_str()) {
                            let _ = writeln!(io::stderr(), "minicode: waiting on remote machine: {reason}");
                            last_wait_reason = Some(reason);
                        }
                    }
                    Some(Ok(Step::End { .. })) | Some(Err(_)) | None => {
                        reconnecting = true;
                        break;
                    }
                    _ => {}
                },
                step = next_log(&mut log_sub), if !log_eof && log_sub.is_some() => match step {
                    Some(Ok(Step::Snapshot { data: chunk, .. } | Step::Event { data: chunk, .. })) => {
                        if chunk.dropped_before > 0 {
                            let _ = writeln!(
                                io::stderr(),
                                "minicode: {} bytes of earlier remote log were dropped",
                                chunk.dropped_before
                            );
                        }
                        if let Ok(bytes) = BASE64.decode(&chunk.data_base64)
                            && !bytes.is_empty()
                        {
                            let mut out = io::stdout().lock();
                            let _ = out.write_all(&bytes);
                            let _ = out.flush();
                            log_offset = chunk.offset + bytes.len() as u64;
                        }
                        if chunk.eof {
                            log_eof = true;
                        }
                    }
                    Some(Ok(Step::End { .. })) | Some(Err(_)) | None => {
                        reconnecting = true;
                        break;
                    }
                    _ => {}
                },
                _ = sleep_until_opt(post_end_log_deadline), if follow_ended.is_some() && !log_eof => {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: warning: remote log still arriving after job finished; output may be incomplete"
                    );
                    log_eof = true;
                }
                _ = sigterm.recv() => {
                    if stop_signal.is_some() {
                        report_stop_exit(job_id, stop_confirmed, false);
                        return 128 + libc::SIGTERM as u8;
                    }
                    stop_signal = Some(libc::SIGTERM);
                    stop_deadline = Some(tokio::time::Instant::now() + REMOTE_STOP_WAIT);
                    stop_confirmed = withdraw_job(&client, job_id, None).await;
                    if !stop_confirmed {
                        stop_retry = Some(tokio::time::Instant::now() + STOP_RETRY_INTERVAL);
                    }
                }
                _ = sigint.recv() => {
                    if stop_signal.is_some() {
                        report_stop_exit(job_id, stop_confirmed, false);
                        return 128 + libc::SIGINT as u8;
                    }
                    stop_signal = Some(libc::SIGINT);
                    stop_deadline = Some(tokio::time::Instant::now() + REMOTE_STOP_WAIT);
                    stop_confirmed = withdraw_job(&client, job_id, None).await;
                    if !stop_confirmed {
                        stop_retry = Some(tokio::time::Instant::now() + STOP_RETRY_INTERVAL);
                    }
                }
                _ = recv_opt(sighup) => {
                    if stop_signal.is_some() {
                        report_stop_exit(job_id, stop_confirmed, false);
                        return 128 + libc::SIGHUP as u8;
                    }
                    stop_signal = Some(libc::SIGHUP);
                    stop_deadline = Some(tokio::time::Instant::now() + REMOTE_STOP_WAIT);
                    stop_confirmed = withdraw_job(&client, job_id, None).await;
                    if !stop_confirmed {
                        stop_retry = Some(tokio::time::Instant::now() + STOP_RETRY_INTERVAL);
                    }
                }
                _ = sleep_until_opt(stop_retry), if stop_signal.is_some() && !stop_confirmed => {
                    stop_confirmed = withdraw_job(&client, job_id, None).await;
                    stop_retry = if stop_confirmed {
                        None
                    } else {
                        Some(tokio::time::Instant::now() + STOP_RETRY_INTERVAL)
                    };
                }
                _ = sleep_until_opt(stop_deadline) => {
                    let sig = stop_signal.unwrap_or(libc::SIGTERM);
                    report_stop_exit(job_id, stop_confirmed, true);
                    return 128 + sig as u8;
                }
            }
        }

        if follow_ended.is_some() && log_eof {
            break follow_ended.take().unwrap();
        }
        if reconnecting {
            if let Some(deadline) = post_end_log_deadline
                && tokio::time::Instant::now() >= deadline
                && let Some(outcome) = follow_ended.take()
            {
                let _ = writeln!(
                    io::stderr(),
                    "minicode: warning: remote log stream ended before EOF"
                );
                break outcome;
            }
            client = match connect_until(target, None, EXIT_DAEMON, sigterm, sigint, sighup).await {
                Ok(conn) => conn,
                Err(code) => return code,
            };
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };

    if let Ok(result) = client
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: job_id.to_owned(),
        })
        .await
    {
        if !result.job.files.is_empty() {
            let base = result.files_dir.map(PathBuf::from);
            let machine = result
                .job
                .machine_name
                .as_deref()
                .unwrap_or("remote machine");
            let cap = minicode_jobs::policy::MAX_REPORTED_FILE_WARNINGS;
            let _ = writeln!(io::stderr(), "minicode: job {}", result.job.id);
            for file in result.job.files.iter().take(cap) {
                if let Some(dir) = &base {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: collected: {}",
                        dir.join(&file.path).display()
                    );
                } else {
                    let _ = writeln!(io::stderr(), "minicode: kept on {machine}: {}", file.path);
                }
            }
            if result.job.files.len() > cap {
                let _ = writeln!(
                    io::stderr(),
                    "minicode: and {} more",
                    result.job.files.len() - cap
                );
            }
        }
        for warning in &minicode_jobs::policy::cap_file_warnings(&result.file_warnings) {
            let _ = writeln!(io::stderr(), "minicode: missing collected file: {warning}");
        }
    }

    outcome_exit_code(&outcome, stop_signal)
}

fn outcome_exit_code(outcome: &JobOutcome, stop_signal: Option<i32>) -> u8 {
    match outcome {
        JobOutcome::Exited { code } => u8::try_from(*code).unwrap_or(1),
        JobOutcome::Signaled { signal } => u8::try_from(128 + *signal).unwrap_or(128),
        JobOutcome::Stopped {
            by: JobStopBy::Timeout,
        } => EXIT_TIMEOUT,
        JobOutcome::Stopped {
            by: JobStopBy::Battery | JobStopBy::MaxWait,
        } => EXIT_TEMPFAIL,
        JobOutcome::Stopped { .. } => {
            let sig = stop_signal.unwrap_or(libc::SIGTERM);
            u8::try_from(128 + sig).unwrap_or(128 + libc::SIGTERM as u8)
        }
        JobOutcome::NotStarted { message } => {
            let _ = writeln!(
                io::stderr(),
                "minicode: remote job did not start: {message}"
            );
            EXIT_DAEMON
        }
        JobOutcome::Lost { message } => {
            let _ = writeln!(io::stderr(), "minicode: remote job lost: {message}");
            EXIT_DAEMON
        }
        JobOutcome::Unknown => EXIT_DAEMON,
    }
}

async fn next_follow(
    sub: &mut Option<Subscription<JobsFollowTopic>>,
) -> Option<Result<Step<JobsFollowTopic>, CallError>> {
    match sub {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

async fn next_log(
    sub: &mut Option<Subscription<JobsLogTopic>>,
) -> Option<Result<Step<JobsLogTopic>, CallError>> {
    match sub {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

fn report_stop_exit(job_id: &str, confirmed: bool, timed_out: bool) {
    if confirmed {
        if timed_out {
            let _ = writeln!(
                io::stderr(),
                "minicode: stop stored for job {job_id}; remote machine did not finish within 10s, exiting"
            );
        } else {
            let _ = writeln!(
                io::stderr(),
                "minicode: stop stored for job {job_id}; exiting"
            );
        }
    } else {
        let _ = writeln!(
            io::stderr(),
            "minicode: warning: stop for job {job_id} was not confirmed by the daemon; run `minicode-cli jobs stop {job_id}`"
        );
    }
}
