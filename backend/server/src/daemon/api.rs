use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::cli::{ApiCommand, CliError, Place, out, runtime};
use super::compose::api_specs;
use super::endpoint;
use super::lifecycle::cli_options;
use minicode_client::{
    CallError, Client, ClientOptions, ConnectError, ConnectionState, Endpoint, RawRequest, RawStep,
    RawSubscribe,
};
use minicode_kernel::CommandId;
use minicode_protocol::binary::{InputKind, MAX_TERMINAL_CHUNK_BYTES};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{BINARY_FEATURE, TERMINAL_FEATURE};

const SCHEMA: &str = include_str!("../../schema/protocol.schema.json");

pub(crate) fn schema() -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    let _ = std::io::Write::write_all(&mut stdout, SCHEMA.as_bytes());
    ExitCode::SUCCESS
}

pub(crate) fn run(place: &Place, command: ApiCommand) -> Result<ExitCode, CliError> {
    let runtime = runtime()?;
    match command {
        ApiCommand::Schema => Ok(schema()),
        ApiCommand::Call {
            method,
            params,
            command_id,
            app,
        } => {
            let params = parse_params(params.as_deref())?;
            runtime.block_on(call(place, method, params, command_id, app))
        }
        ApiCommand::Sub {
            topic,
            params,
            cursor,
            input_stdin,
            app,
        } => {
            let params = parse_params(params.as_deref())?;
            let input = input_stdin.then(read_stdin);
            runtime.block_on(sub(place, topic, params, cursor, input, app))
        }
    }
}

async fn call(
    place: &Place,
    method: String,
    params: Value,
    command_id: Option<String>,
    app: AppId,
) -> Result<ExitCode, CliError> {
    let is_command = api_specs()
        .iter()
        .flat_map(|spec| &spec.methods)
        .any(|spec| spec.name == method && spec.attrs.command);
    let command_id = match command_id {
        Some(id) => Some(CommandId(id)),
        None if is_command => Some(CommandId(uuid::Uuid::new_v4().to_string())),
        None => None,
    };
    let mut options = cli_options("api call");
    options.app = Some(app);
    let client = connect(place, options).await?;
    let answer = client
        .request(RawRequest {
            method,
            params,
            command_id,
            env: None,
        })
        .await;
    match answer {
        Ok(result) => {
            out(&result.to_string());
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => Ok(call_failed(&error)),
    }
}

async fn sub(
    place: &Place,
    topic: String,
    mut params: Value,
    cursor: Option<String>,
    mut input: Option<mpsc::Receiver<std::io::Result<Vec<u8>>>>,
    app: AppId,
) -> Result<ExitCode, CliError> {
    if input.is_some()
        && let Some(params) = params.as_object_mut()
    {
        params
            .entry("inputStream")
            .or_insert_with(|| Value::from(uuid::Uuid::new_v4().to_string()));
    }
    let mut sent: u64 = 0;
    let mut options = cli_options("api sub");
    options.app = Some(app);
    options.features = vec![BINARY_FEATURE.to_owned(), TERMINAL_FEATURE.to_owned()];
    let client = connect(place, options).await?;
    let mut subscription = match client
        .subscribe_raw(RawSubscribe {
            topic,
            params,
            cursor,
            env: None,
        })
        .await
    {
        Ok(subscription) => subscription,
        Err(error) => return Ok(call_failed(&error)),
    };
    let mut connection = client.state();
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    if let std::task::Poll::Ready(result) = futures::poll!(&mut interrupted) {
        result.map_err(|error| CliError::Failed(format!("cannot listen for SIGINT: {error}")))?;
        return Ok(ExitCode::SUCCESS);
    }
    loop {
        let step = tokio::select! {
            biased;
            step = subscription.next() => step,
            changed = connection.changed() => {
                let connected = changed.is_ok()
                    && matches!(*connection.borrow_and_update(), ConnectionState::Connected { .. });
                if connected {
                    continue;
                }
                eprintln!(
                    "minicode-host: the daemon stopped or restarted, so the subscription ended"
                );
                return Ok(ExitCode::FAILURE);
            }
            chunk = async {
                match input.as_mut() {
                    Some(input) => input.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match chunk {
                    Some(Ok(chunk)) => {
                        let unit = InputKind::Unit(sent + 1);
                        match subscription.input(Bytes::from(chunk), unit).await {
                            Ok(()) => sent += 1,
                            Err(error) => eprintln!("minicode-host: input not sent: {error}"),
                        }
                    }
                    Some(Err(error)) => {
                        eprintln!("minicode-host: cannot read stdin: {error}");
                        return Ok(ExitCode::FAILURE);
                    }
                    None => input = None,
                }
                continue;
            }
            _ = &mut interrupted => return Ok(ExitCode::SUCCESS),
        };
        let line = match step {
            Some(RawStep::Snapshot { data, cursor }) => {
                json!({ "t": "snap", "data": data, "cursor": cursor })
            }
            Some(RawStep::Event { data, cursor }) => {
                json!({ "t": "evt", "data": data, "cursor": cursor })
            }
            Some(RawStep::Bytes { offset, bytes }) => {
                json!({ "offset": offset, "bytes": STANDARD.encode(&bytes) })
            }
            Some(RawStep::Replay { bytes }) => {
                json!({ "replay": true, "bytes": STANDARD.encode(&bytes) })
            }
            Some(RawStep::End {
                reason: EndReason::Unsubscribed,
                ..
            }) => return Ok(ExitCode::SUCCESS),
            Some(RawStep::End {
                reason,
                resume_cursor,
                error,
            }) => {
                let mut end = json!({ "reason": reason });
                if let Some(cursor) = resume_cursor {
                    end["resumeCursor"] = Value::from(cursor);
                }
                if let Some(error) = error {
                    end["error"] = json!(error);
                }
                eprintln!("{end}");
                return Ok(ExitCode::FAILURE);
            }
            Some(RawStep::Error { error }) => return Ok(call_failed(&error)),
            None => {
                eprintln!("minicode-host: the connection to the daemon ended");
                return Ok(ExitCode::FAILURE);
            }
        };
        out(&line.to_string());
    }
}

async fn connect(place: &Place, options: ClientOptions) -> Result<Client, CliError> {
    let record = endpoint::read(&place.data).ok_or_else(|| {
        CliError::NotRunning(format!(
            "the daemon is not running (no {})",
            place.data.endpoint().display()
        ))
    })?;
    Client::connect(Endpoint::Socket(record.socket), options)
        .await
        .map_err(|error| match error {
            ConnectError::NotRunning => CliError::NotRunning(error.to_string()),
            _ => CliError::Failed(error.to_string()),
        })
}

fn call_failed(error: &CallError) -> ExitCode {
    match error {
        CallError::Server(error) => match serde_json::to_string(error) {
            Ok(json) => eprintln!("{json}"),
            Err(_) => eprintln!("minicode-host: {}", error.message),
        },
        CallError::Disconnected { .. } | CallError::Protocol(_) => {
            eprintln!("minicode-host: {error}");
        }
    }
    ExitCode::FAILURE
}

fn read_stdin() -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
    let (chunks, received) = mpsc::channel(1);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buffer = vec![0; MAX_TERMINAL_CHUNK_BYTES];
        loop {
            let chunk = match std::io::Read::read(&mut stdin, &mut buffer) {
                Ok(0) => return,
                Ok(read) => Ok(buffer[..read].to_vec()),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => Err(error),
            };
            let failed = chunk.is_err();
            if chunks.blocking_send(chunk).is_err() || failed {
                return;
            }
        }
    });
    received
}

fn parse_params(text: Option<&str>) -> Result<Value, CliError> {
    match text {
        None => Ok(json!({})),
        Some(text) => serde_json::from_str(text)
            .map_err(|error| CliError::Usage(format!("the params are not JSON: {error}"))),
    }
}
