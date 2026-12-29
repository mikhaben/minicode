use std::io::{self, Write};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{Client, Step};
use minicode_protocol::jobs::{
    JobFollowEvent, JobFollowParams, JobGetParams, JobLogParams, JobOutcome, JobStopBy,
    JobsFollowTopic, JobsGet, JobsLogTopic,
};
use serde_json::json;
use tokio::signal::unix::Signal;

use super::connect::{ConnectionTarget, connect_until, withdraw_job};
use super::{EXIT_DAEMON, EXIT_TEMPFAIL, EXIT_TIMEOUT, recv_opt};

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
    let outcome = loop {
        let follow_res = client
            .subscribe::<JobsFollowTopic>(JobFollowParams {
                app: None,
                job_id: job_id.to_owned(),
            })
            .await;
        let log_res = client
            .subscribe::<JobsLogTopic>(JobLogParams {
                app: None,
                job_id: job_id.to_owned(),
                offset: log_offset,
            })
            .await;
        let (mut follow_sub, mut log_sub) = match (follow_res, log_res) {
            (Ok(follow), Ok(log)) => (follow, log),
            _ => {
                client =
                    match connect_until(target, None, EXIT_DAEMON, sigterm, sigint, sighup).await {
                        Ok(conn) => conn,
                        Err(code) => return code,
                    };
                continue;
            }
        };

        let mut follow_ended: Option<JobOutcome> = None;
        let mut log_eof = false;
        let mut reconnecting = false;

        while !(follow_ended.is_some() && log_eof) {
            tokio::select! {
                step = follow_sub.next(), if follow_ended.is_none() => match step {
                    Step::Snapshot { data: JobFollowEvent::Ended { outcome }, .. }
                    | Step::Event { data: JobFollowEvent::Ended { outcome }, .. } => {
                        follow_ended = Some(outcome);
                    }
                    Step::End { .. } => {
                        reconnecting = true;
                        break;
                    }
                    _ => {}
                },
                step = log_sub.next(), if !log_eof => match step {
                    Step::Snapshot { data: chunk, .. } | Step::Event { data: chunk, .. } => {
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
                    Step::End { .. } => {
                        if follow_ended.is_some() {
                            log_eof = true;
                        } else {
                            reconnecting = true;
                            break;
                        }
                    }
                    _ => {}
                },
                _ = sigterm.recv() => {
                    withdraw_job(&client, job_id, JobStopBy::User).await;
                }
                _ = sigint.recv() => {
                    withdraw_job(&client, job_id, JobStopBy::User).await;
                }
                _ = recv_opt(sighup) => {
                    withdraw_job(&client, job_id, JobStopBy::User).await;
                }
            }
        }

        if let Some(outcome) = follow_ended {
            break outcome;
        }
        if reconnecting {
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
        && !result.job.files.is_empty()
    {
        let base = target
            .socket
            .parent()
            .map(|dir| dir.join("jobs").join("files").join(job_id));
        for file in &result.job.files {
            if let Some(dir) = &base {
                let _ = writeln!(
                    io::stderr(),
                    "minicode: collected: {}",
                    dir.join(&file.path).display()
                );
            } else {
                let _ = writeln!(io::stderr(), "minicode: collected: {}", file.path);
            }
        }
    }

    outcome_exit_code(&outcome)
}

fn outcome_exit_code(outcome: &JobOutcome) -> u8 {
    match outcome {
        JobOutcome::Exited { code } => u8::try_from(*code).unwrap_or(1),
        JobOutcome::Signaled { signal } => u8::try_from(128 + *signal).unwrap_or(128),
        JobOutcome::Stopped {
            by: JobStopBy::Timeout,
        } => EXIT_TIMEOUT,
        JobOutcome::Stopped {
            by: JobStopBy::Battery | JobStopBy::MaxWait,
        } => EXIT_TEMPFAIL,
        JobOutcome::Stopped { .. } => 128 + libc::SIGTERM as u8,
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
