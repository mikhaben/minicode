use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

use super::{CommandSpec, ExitInfo, ProcessError, spawn};
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded};

pub const PROBE_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;

const READ_CHUNK: usize = 64 * 1024;

#[derive(Debug)]
pub struct ProbeOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit: ExitInfo,
}

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error(transparent)]
    Spawn(#[from] ProcessError),
    #[error("cannot read its output: {0}")]
    Read(io::Error),
    #[error(
        "it did not finish: probe_ms={ms}, still running after {ms} ms",
        ms = .0.as_millis()
    )]
    TimedOut(Duration),
    #[error("it printed too much: {0}")]
    Output(LimitExceeded),
    #[error("its process tree couldn't be confirmed gone: {0}")]
    Unconfirmed(io::Error),
    #[error("its process tree couldn't be confirmed gone ({cleanup}); probe failed: {first}")]
    CleanupFailed {
        first: Box<ProbeError>,
        cleanup: io::Error,
    },
}

impl ProbeError {
    pub fn output_limit(&self) -> Option<(LimitExceeded, Option<&io::Error>)> {
        match self {
            ProbeError::Output(limit) => Some((*limit, None)),
            ProbeError::CleanupFailed { first, cleanup } => match first.as_ref() {
                ProbeError::Output(limit) => Some((*limit, Some(cleanup))),
                _ => None,
            },
            _ => None,
        }
    }
}

pub async fn run_probe(
    program: &Path,
    args: &[&str],
    env: &EnvMap,
    guard: &GuardConfig,
    cwd: &Path,
    deadline: Duration,
) -> Result<ProbeOutput, ProbeError> {
    let spec = CommandSpec {
        program: program.to_owned(),
        args: args.iter().map(OsString::from).collect(),
        cwd: cwd.to_owned(),
        env: env.clone(),
    };
    let mut child = spawn(spec, guard)?;
    drop(child.stdin.take());
    let total = AtomicU64::new(0);
    let run = async {
        let (stdout, stderr) = tokio::try_join!(
            read_capped(&mut child.stdout, &total),
            read_capped(&mut child.stderr, &total)
        )?;
        let exit = child
            .wait_checked()
            .await
            .map_err(ProbeError::Unconfirmed)?;
        Ok(ProbeOutput {
            stdout,
            stderr,
            exit,
        })
    };
    let failure = match tokio::time::timeout(deadline, run).await {
        Ok(Ok(output)) => return Ok(output),
        Ok(Err(failure @ ProbeError::Unconfirmed(_))) => return Err(failure),
        Ok(Err(failure)) => failure,
        Err(_) => ProbeError::TimedOut(deadline),
    };
    match child.kill_checked().await {
        Ok(_) => Err(failure),
        Err(cleanup) => Err(ProbeError::CleanupFailed {
            first: Box::new(failure),
            cleanup,
        }),
    }
}

async fn read_capped(
    stream: &mut (impl AsyncRead + Unpin),
    total: &AtomicU64,
) -> Result<Vec<u8>, ProbeError> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = stream.read(&mut chunk).await.map_err(ProbeError::Read)?;
        if read == 0 {
            return Ok(bytes);
        }
        let read_now = u64::try_from(read).unwrap_or(u64::MAX);
        let sum = total.fetch_add(read_now, Ordering::Relaxed) + read_now;
        if sum > PROBE_OUTPUT_BYTES {
            return Err(ProbeError::Output(LimitExceeded {
                name: "probe_output_bytes",
                limit: PROBE_OUTPUT_BYTES,
                actual: sum,
            }));
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
}
