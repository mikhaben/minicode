use std::time::Duration;

use super::acp::{self, SessionConfig};
use super::core_ask::remote_failure;
use super::managed::{self, Login};
use minicode_harness::api::{CatalogContext, HarnessError, ModelCatalog, is_auth_failure};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError, RpcOptions, with_timeout};
use minicode_harness::shared::output_tail::with_stderr;
use minicode_harness::shared::rpc_child::{RpcPipes, copy_out, serve, spawn_rpc};
use minicode_kernel::GuardConfig;
use minicode_platform::process::CommandSpec;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(90);
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) async fn discover(ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
    let launch = managed::launch(&ctx.env).await?;
    let login = launch.login;
    let spec = CommandSpec {
        program: ctx.binary.clone(),
        args: launch.args,
        cwd: ctx.cwd.clone(),
        env: launch.env,
    };
    let server = Server {
        label: "antigravity-catalog",
        limit: DISCOVERY_TIMEOUT,
        what: "list its models",
        receipt: "antigravity_catalog_timeout",
    };
    let guard = ctx.guard.clone();
    run(spec, &guard, server, |rpc| async move {
        list(&rpc, &ctx, login).await
    })
    .await
}

pub(super) struct Server {
    pub label: &'static str,
    pub limit: Duration,
    pub what: &'static str,
    pub receipt: &'static str,
}

pub(super) async fn run<T, F>(
    spec: CommandSpec,
    guard: &GuardConfig,
    server: Server,
    work: impl FnOnce(RpcClient) -> F,
) -> Result<T, HarnessError>
where
    F: Future<Output = Result<T, HarnessError>>,
{
    let options = RpcOptions {
        header: true,
        label: server.label,
        incoming_capacity: 64,
    };
    let (mut child, pipes) = spawn_rpc(spec, guard, options)?;
    let Some(RpcPipes {
        rpc,
        incoming,
        stdout,
    }) = pipes
    else {
        child.terminate().await;
        return Err(HarnessError::Spawn {
            message: "agy started without a stdin pipe".into(),
        });
    };
    let copy = copy_out(&mut child.stdout, stdout);
    let run = serve(
        &rpc,
        incoming,
        copy,
        work(rpc.clone()),
        acp::cancelled_outcome(),
    );
    let (result, tail) =
        with_stderr(&mut child.stderr, tokio::time::timeout(server.limit, run)).await;
    child.terminate().await;
    match result {
        Ok(result) => result,
        Err(_) => Err(HarnessError::StartTimedOut {
            message: format!(
                "agy didn't {} within {} s ({}={} s){}",
                server.what,
                server.limit.as_secs(),
                server.receipt,
                server.limit.as_secs(),
                tail.text()
                    .map(|text| format!(": {text}"))
                    .unwrap_or_default()
            ),
        }),
    }
}

async fn list(
    rpc: &RpcClient,
    ctx: &CatalogContext,
    login: Login,
) -> Result<ModelCatalog, HarnessError> {
    request(rpc, "initialize", acp::initialize_params(), REQUEST_TIMEOUT).await?;
    if login == Login::ApiKey {
        let key = serde_json::json!({"methodId": managed::KEY_METHOD});
        sent(rpc, "authenticate", key, REQUEST_TIMEOUT)
            .await?
            .map_err(|error| match error {
                RpcError::Remote { .. } => managed::key_refused(),
                other => failure("authenticate", other),
            })?;
    }
    let opened = request(
        rpc,
        "session/new",
        acp::session_params(&ctx.cwd, None),
        REQUEST_TIMEOUT,
    )
    .await?;
    let models = SessionConfig::read(&opened).catalog();
    if models.is_empty() {
        return Err(HarnessError::Protocol {
            message: "agy offered no model choice for a new session".into(),
        });
    }
    Ok(models)
}

pub(super) async fn request(
    rpc: &RpcClient,
    method: &str,
    params: serde_json::Value,
    limit: Duration,
) -> Result<serde_json::Value, HarnessError> {
    sent(rpc, method, params, limit)
        .await?
        .map_err(|error| failure(method, error))
}

pub(super) async fn sent(
    rpc: &RpcClient,
    method: &str,
    params: serde_json::Value,
    limit: Duration,
) -> Result<Result<serde_json::Value, RpcError>, HarnessError> {
    let call = rpc
        .call(method, params)
        .map_err(|error| HarnessError::Spawn {
            message: error.to_string(),
        })?;
    Ok(with_timeout(call, method, limit).await)
}

pub(super) fn failure(method: &str, error: RpcError) -> HarnessError {
    match error {
        RpcError::Remote {
            code,
            message,
            data,
            ..
        } if code == Some(acp::AUTH_REQUIRED) || is_auth_failure(&message) => {
            remote_failure(code, &message, data.as_deref())
        }
        other => HarnessError::Spawn {
            message: format!("agy {method}: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_answers_an_unsolicited_request_as_cancelled_and_returns_its_work() {
        let crate::test_helpers::UnsolicitedRequest {
            rpc,
            incoming,
            mut written,
            cli: _cli,
        } = crate::test_helpers::unsolicited_request(true).await;
        let reply = serve(
            &rpc,
            incoming,
            async {},
            crate::test_helpers::first_reply(&mut written),
            acp::cancelled_outcome(),
        )
        .await;
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["result"], acp::cancelled_outcome());
    }
}
