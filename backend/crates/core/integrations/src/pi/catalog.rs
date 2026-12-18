use std::pin::pin;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Value, json};

use super::DISCOVERY_TIMEOUT;
use super::extension::MODE_ENV;
use super::protocol::{self, SpawnInput};
use super::rpc::{Limit, PiRpc, RpcError};
use minicode_harness::api::{
    CatalogContext, HarnessError, ModelCatalog, NativeCommand, NativeCommands,
};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, JsonlReader};
use minicode_harness::shared::output_tail::{Tail, exit_message, with_stderr_into};
use minicode_platform::process::CommandSpec;

const DISCOVERY: Limit = Limit {
    name: "pi_discovery_timeout",
    value: DISCOVERY_TIMEOUT,
};

pub(super) async fn discover(ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
    let args = protocol::spawn_args(&SpawnInput {
        no_session: true,
        ..SpawnInput::default()
    });
    let (data, state) = ask_once(&ctx, &args, "get_available_models", Some("get_state")).await?;
    let mut models = protocol::models_from_rpc_data(&data, None);
    if let Some(default) = state.as_ref().and_then(protocol::default_model_id) {
        for model in &mut models {
            model.default = model.id == default;
        }
    }
    Ok(models)
}

pub(super) struct PiSkills;

#[async_trait]
impl NativeCommands for PiSkills {
    async fn discover(&self, ctx: CatalogContext) -> Result<Vec<NativeCommand>, HarnessError> {
        let args = protocol::spawn_args(&SpawnInput {
            no_session: true,
            ..SpawnInput::default()
        });
        let (data, _) = ask_once(&ctx, &args, "get_commands", None).await?;
        protocol::skills_from_rpc_data(&data).map_err(|message| HarnessError::Protocol { message })
    }
}

async fn ask_once(
    ctx: &CatalogContext,
    args: &[String],
    command: &str,
    then: Option<&str>,
) -> Result<(Value, Option<Value>), HarnessError> {
    let mut env = ctx.env.clone();
    env.0.remove(std::ffi::OsStr::new(MODE_ENV));
    let spec = CommandSpec {
        program: ctx.binary.clone(),
        args: args.iter().map(Into::into).collect(),
        cwd: ctx.cwd.clone(),
        env,
    };
    let mut child = minicode_platform::process::spawn(spec, &ctx.guard)
        .map_err(minicode_harness::shared::spawn_error)?;
    let stdin = child.stdin.take().ok_or_else(|| HarnessError::Spawn {
        message: "Pi started without a stdin pipe".into(),
    })?;
    let rpc = PiRpc::start(stdin);
    let tail = Mutex::new(Tail::default());
    let work = async {
        let reader = JsonlReader::new(&mut child.stdout, HARNESS_LINE_BYTES);
        let stdout = futures::stream::unfold(reader, |mut reader| async {
            match reader.next_value().await {
                Ok(Some(item)) => Some((item, reader)),
                Ok(None) | Err(_) => None,
            }
        });
        let mut stdout = pin!(stdout);
        let mut stdout_open = true;
        let rpc = &rpc;
        let mut answer = pin!(async move {
            let first = rpc.request(json!({"type": command}), DISCOVERY).await?;
            let second = match then {
                Some(then) => rpc.request(json!({"type": then}), DISCOVERY).await.ok(),
                None => None,
            };
            Ok::<_, RpcError>((first, second))
        });
        loop {
            tokio::select! {
                result = &mut answer => break result,
                item = stdout.next(), if stdout_open => match item {
                    Some(Ok(frame)) => {
                        if let Some(frame) = rpc.route(frame)
                            && let Some(request) = protocol::parse_ui_request(&frame)
                            && request.reply_id().is_some()
                        {
                            let _ = rpc.send(request.response(false, None));
                        }
                    }
                    Some(Err(bad)) => tail.lock().unwrap_or_else(PoisonError::into_inner).push(&bad.to_string()),
                    None => {
                        stdout_open = false;
                        rpc.close();
                    }
                },
            }
        }
    };
    let result = with_stderr_into(&mut child.stderr, work, &tail).await;
    let tail = tail.into_inner().unwrap_or_else(PoisonError::into_inner);
    let exit = child.terminate().await;
    result.map_err(|error| {
        let mut message = error.to_string();
        if matches!(error, RpcError::Closed { .. }) {
            message = exit_message("Pi", exit, &tail);
        }
        HarnessError::Protocol { message }
    })
}
