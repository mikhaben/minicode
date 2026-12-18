use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::probe;
use super::protocol::{initialize_params, remote_refusal};
use minicode_harness::api::{BeforeDispatch, HarnessError, ProbeSpawn, UsageProbe};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError, with_timeout};
use minicode_harness::shared::output_tail::with_stderr;
use minicode_harness::shared::rpc_child::{RpcPipes, copy_out, serve, spawn_rpc};
use minicode_platform::process::CommandSpec;

const READ_RATE_LIMITS: &str = "account/rateLimits/read";
const CONSUME_RESET_CREDIT: &str = "account/rateLimitResetCredit/consume";

const PROBE: &str = "Codex usage probe";

pub(super) struct CodexUsage;

#[async_trait]
impl UsageProbe for CodexUsage {
    async fn read_rate_limits(&self, spawn: ProbeSpawn) -> Result<Value, HarnessError> {
        ask_once(spawn, READ_RATE_LIMITS, json!({}), None).await
    }

    async fn consume_reset_credit(
        &self,
        spawn: ProbeSpawn,
        params: Value,
        before_dispatch: BeforeDispatch,
    ) -> Result<Value, HarnessError> {
        ask_once(spawn, CONSUME_RESET_CREDIT, params, Some(before_dispatch)).await
    }
}

async fn ask_once(
    spawn: ProbeSpawn,
    method: &'static str,
    params: Value,
    before: Option<BeforeDispatch>,
) -> Result<Value, HarnessError> {
    if spawn.cancel.is_cancelled() {
        return Err(HarnessError::Cancelled);
    }
    let deadline = Instant::now() + spawn.discovery;
    let spec = CommandSpec {
        program: spawn.binary.clone(),
        args: vec!["app-server".into()],
        cwd: spawn.cwd.clone(),
        env: spawn.env.clone(),
    };
    let (mut child, pipes) = spawn_rpc(spec, &spawn.guard, probe::options("codex-usage"))?;
    let outcome = match pipes {
        Some(RpcPipes {
            rpc,
            incoming,
            stdout,
        }) => {
            let copy = copy_out(&mut child.stdout, stdout);
            let bounds = Bounds {
                cancel: &spawn.cancel,
                deadline,
                spawn: &spawn,
            };
            let work = serve(
                &rpc,
                incoming,
                copy,
                exchange(&rpc, &bounds, method, params, before),
                json!({}),
            );
            let (result, tail) = with_stderr(&mut child.stderr, work).await;
            if result.is_err()
                && let Some(diagnostic) = tail.text()
            {
                tracing::debug!(subsystem = "codex", %diagnostic, "usage probe stderr");
            }
            result
        }
        None => Err(HarnessError::Spawn {
            message: "Codex started without a stdin pipe".into(),
        }),
    };
    if let Err(error) = child.terminate_checked().await {
        tracing::warn!(
            event = "accounts.probe_cleanup",
            subsystem = "accounts",
            outcome = "error",
            "the Codex usage probe's process cleanup couldn't be checked, so its account folder \
             stays occupied: {error}"
        );
    }
    outcome
}

struct Bounds<'a> {
    cancel: &'a CancellationToken,
    deadline: Instant,
    spawn: &'a ProbeSpawn,
}

impl Bounds<'_> {
    async fn run<T>(
        &self,
        work: impl Future<Output = Result<T, HarnessError>>,
    ) -> Result<T, HarnessError> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(HarnessError::Cancelled),
            () = tokio::time::sleep_until(self.deadline) => Err(self.timed_out()),
            result = work => result,
        }
    }

    fn check(&self) -> Result<(), HarnessError> {
        if self.cancel.is_cancelled() {
            return Err(HarnessError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(self.timed_out());
        }
        Ok(())
    }

    fn timed_out(&self) -> HarnessError {
        HarnessError::TimedOut {
            what: PROBE,
            after: self.spawn.discovery,
        }
    }
}

async fn exchange(
    rpc: &RpcClient,
    bounds: &Bounds<'_>,
    method: &'static str,
    params: Value,
    before: Option<BeforeDispatch>,
) -> Result<Value, HarnessError> {
    let limit = bounds.spawn.request;
    bounds
        .run(request(rpc, "initialize", initialize_params(), limit))
        .await?;
    rpc.notify("initialized", None)
        .map_err(rpc_error("initialized"))?;
    if let Some(before) = before {
        bounds.check()?;
        before().await.map_err(|error| HarnessError::Failed {
            message: error.message,
        })?;
        bounds.check()?;
    }
    bounds.run(request(rpc, method, params, limit)).await
}

async fn request(
    rpc: &RpcClient,
    method: &'static str,
    params: Value,
    limit: Duration,
) -> Result<Value, HarnessError> {
    let call = rpc.call(method, params).map_err(rpc_error(method))?;
    with_timeout(call, method, limit)
        .await
        .map_err(|error| match error {
            RpcError::Timeout { .. } => HarnessError::TimedOut {
                what: method,
                after: limit,
            },
            other => rpc_error(method)(other),
        })
}

fn rpc_error(method: &'static str) -> impl Fn(RpcError) -> HarnessError {
    move |error| match error {
        RpcError::Remote { message, data, .. } => remote_refusal(message, data.as_deref()),
        RpcError::Closed { .. } => HarnessError::Failed {
            message: format!("{PROBE} exited before it answered {method}"),
        },
        RpcError::QueueFull(limit) | RpcError::LimitExceeded(limit) => {
            HarnessError::LimitExceeded(limit)
        }
        other => HarnessError::Protocol {
            message: other.to_string(),
        },
    }
}
