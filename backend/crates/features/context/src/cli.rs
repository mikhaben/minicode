use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use super::mentions::js_trim;
use minicode_harness::data_folders::DataFolders;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded};
use minicode_platform::process::command::{CommandError, RunOptions, run_command};
use minicode_platform::process::within_deadline;
use minicode_protocol::HarnessId;

const MCP_CLI_OUTPUT_BYTES: usize = 1024 * 1024;

pub type CliStop = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

pub struct CliPlace {
    pub binary: PathBuf,
    pub env: EnvMap,
    pub guard: GuardConfig,
    pub user_umask: u32,
}

pub trait CliPlaces: Send + Sync {
    fn place<'a>(
        &'a self,
        harness: HarnessId,
        label: &'a str,
        stop: CliStop,
    ) -> BoxFuture<'a, Result<CliPlace, BackendError>>;
}

pub(crate) struct CliCall {
    pub harness: HarnessId,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub limit: Duration,
    pub label: String,
}

#[derive(Clone)]
pub(crate) struct Cli {
    places: Arc<dyn CliPlaces>,
    native_place: Arc<[&'static str]>,
    folders: Option<DataFolders>,
}

impl Cli {
    pub(crate) fn new(
        places: Arc<dyn CliPlaces>,
        native_place: Vec<&'static str>,
        folders: Option<DataFolders>,
    ) -> Cli {
        Cli {
            places,
            native_place: native_place.into(),
            folders,
        }
    }

    pub(crate) async fn text(
        &self,
        call: CliCall,
        cancel: &CancellationToken,
    ) -> Result<String, BackendError> {
        let stopping = CancellationToken::new();
        let finished = CancellationToken::new();
        let stop: CliStop = {
            let (stopping, finished) = (stopping.clone(), finished.clone());
            Arc::new(move || -> BoxFuture<'static, ()> {
                stopping.cancel();
                let finished = finished.clone();
                Box::pin(async move { finished.cancelled().await })
            })
        };
        let (places, running) = (Arc::clone(&self.places), stopping.clone());
        let native_place = Arc::clone(&self.native_place);
        let folders = self.folders.clone();
        let mut task = tokio::spawn(async move {
            let _finished = finished.drop_guard();
            run(
                places.as_ref(),
                call,
                &native_place,
                folders.as_ref(),
                stop,
                running,
            )
            .await
        });
        let _stop_on_drop = stopping.clone().drop_guard();
        let joined = tokio::select! {
            joined = &mut task => joined,
            () = cancel.cancelled() => {
                stopping.cancel();
                task.await
            }
        };
        joined.map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the CLI call stopped: {error}"),
            )
        })?
    }
}

async fn run(
    places: &dyn CliPlaces,
    call: CliCall,
    native_place: &[&str],
    folders: Option<&DataFolders>,
    stop: CliStop,
    cancel: CancellationToken,
) -> Result<String, BackendError> {
    if cancel.is_cancelled() {
        return Err(cancelled(&call.label));
    }
    let place = places.place(call.harness, &call.label, stop).await?;
    let mut env = place.env;
    scrub(&mut env, native_place);
    if let Some(folders) = folders {
        folders.apply(call.harness, &mut env);
    }
    let args: Vec<OsString> = call.args.iter().map(OsString::from).collect();
    let mut options = RunOptions {
        input: None,
        max_bytes: MCP_CLI_OUTPUT_BYTES,
        env,
        cancel: cancel.clone(),
        guard: Some(place.guard),
        user_umask: place.user_umask,
        on_chunk: None,
    };
    let running = run_command(place.binary.as_os_str(), &call.cwd, &args, &mut options);
    let (output, timed_out) = within_deadline(running, &cancel, call.limit).await;
    match output {
        Ok(output) if output.truncated => Err(BackendError::limit(
            LimitExceeded {
                name: "mcp_cli_output_bytes",
                limit: MCP_CLI_OUTPUT_BYTES as u64,
                actual: output.stdout_bytes,
            },
            &format!("{} printed too much:", call.label),
        )),
        Ok(output) if output.code == Some(0) => {
            Ok(js_trim(&String::from_utf8_lossy(&output.stdout)).to_owned())
        }
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let printed = format!("{} {}", js_trim(&output.stderr), js_trim(&stdout));
            Err(BackendError::new(
                ErrorCode::Unavailable,
                js_trim(&printed).to_owned(),
            ))
        }
        Err(CommandError::Cancelled) if timed_out => Err(BackendError::new(
            ErrorCode::Timeout,
            format!(
                "{} timed out; retry after checking the CLI: mcp_cli_ms={}",
                call.label,
                call.limit.as_millis()
            ),
        )),
        Err(CommandError::Cancelled) => Err(cancelled(&call.label)),
        Err(CommandError::Missing(error)) => Err(BackendError::new(
            ErrorCode::Unavailable,
            format!("cannot run {}: {error}", call.harness.as_str()),
        )),
        Err(CommandError::Refused(error)) => Err(error),
        Err(CommandError::Limit(exceeded)) => Err(BackendError::limit(
            exceeded,
            &format!("{} printed too much:", call.label),
        )),
        Err(CommandError::Io(error)) => Err(BackendError::new(
            ErrorCode::Unavailable,
            format!("{} failed: {error}", call.label),
        )),
    }
}

fn scrub(env: &mut EnvMap, native_place: &[&str]) {
    env.0
        .retain(|key, _| !native_place.contains(&&*key.to_string_lossy()));
}

fn cancelled(label: &str) -> BackendError {
    BackendError::new(ErrorCode::Cancelled, format!("{label} was cancelled"))
}
