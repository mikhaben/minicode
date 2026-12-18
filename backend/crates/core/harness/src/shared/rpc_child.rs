use std::future::Future;
use std::pin::pin;

use serde_json::Value;
use tokio::io::{AsyncWrite, DuplexStream};
use tokio::process::ChildStdout;
use tokio::sync::mpsc;

use minicode_kernel::GuardConfig;
use minicode_platform::process::{CommandSpec, SupervisedChild};

use super::jsonrpc::{Incoming, RpcClient, RpcOptions};
use crate::api::HarnessError;

pub const RPC_PIPE_BYTES: usize = 64 * 1024;

pub struct RpcPipes {
    pub rpc: RpcClient,
    pub incoming: mpsc::Receiver<Incoming>,
    pub stdout: DuplexStream,
}

pub fn rpc_pipes<W>(stdin: W, options: RpcOptions) -> RpcPipes
where
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (stdout, read) = tokio::io::duplex(RPC_PIPE_BYTES);
    let (rpc, incoming) = RpcClient::start(stdin, read, options);
    RpcPipes {
        rpc,
        incoming,
        stdout,
    }
}

pub fn spawn_rpc(
    spec: CommandSpec,
    guard: &GuardConfig,
    options: RpcOptions,
) -> Result<(SupervisedChild, Option<RpcPipes>), HarnessError> {
    let mut child = minicode_platform::process::spawn(spec, guard).map_err(super::spawn_error)?;
    let pipes = child.stdin.take().map(|stdin| rpc_pipes(stdin, options));
    Ok((child, pipes))
}

pub async fn copy_out(stdout: &mut ChildStdout, mut pipe: DuplexStream) {
    let _ = tokio::io::copy(stdout, &mut pipe).await;
}

pub async fn serve<T>(
    rpc: &RpcClient,
    mut incoming: mpsc::Receiver<Incoming>,
    copy: impl Future<Output = ()>,
    work: impl Future<Output = T>,
    unsolicited: Value,
) -> T {
    let mut copy = pin!(copy);
    let mut work = pin!(work);
    let (mut copying, mut open) = (true, true);
    loop {
        tokio::select! {
            result = &mut work => return result,
            () = &mut copy, if copying => copying = false,
            message = incoming.recv(), if open => match message {
                Some(Incoming::Request { id, .. }) => {
                    let _ = rpc.respond(&id, unsolicited.clone());
                }
                Some(Incoming::Notification { .. } | Incoming::Response { .. }) => {}
                Some(Incoming::Closed { .. } | Incoming::Failed { .. }) | None => open = false,
            },
        }
    }
}
