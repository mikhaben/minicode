use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWrite;

use super::protocol::{kind, str_field};
use minicode_harness::shared::line_client::{self, CallError, Framing, LineClient};
use minicode_kernel::LimitExceeded;

const ID_PREFIX: &str = "mc_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limit {
    pub(crate) name: &'static str,
    pub(crate) value: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RpcError {
    #[error("{message}")]
    Refused { message: String },
    #[error("Pi did not answer {command} within {}={}", limit.name, seconds(limit.value))]
    Timeout { command: String, limit: Limit },
    #[error("Pi exited before it answered {command}")]
    Closed { command: String },
    #[error("{0}")]
    QueueFull(LimitExceeded),
}

impl RpcError {
    fn unanswered(error: CallError, command: String) -> RpcError {
        match error {
            CallError::QueueFull(limit) | CallError::LimitExceeded(limit) => {
                RpcError::QueueFull(limit)
            }
            CallError::Closed | CallError::Stalled | CallError::Broken => {
                RpcError::Closed { command }
            }
        }
    }
}

pub(crate) fn seconds(limit: Duration) -> String {
    if limit.subsec_millis() == 0 {
        format!("{} s", limit.as_secs())
    } else {
        format!("{} ms", limit.as_millis())
    }
}

struct PiFraming;

impl Framing for PiFraming {
    type Reply = Result<Value, String>;

    fn response(&self, frame: Value) -> Result<Option<(u64, Self::Reply)>, Value> {
        if kind(&frame) != Some("response") {
            return Err(frame);
        }
        let id = frame
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| id.strip_prefix(ID_PREFIX))
            .and_then(|n| n.parse().ok());
        let Some(id) = id else {
            return Err(frame);
        };
        let reply = if frame.get("success") == Some(&Value::Bool(true)) {
            Ok(frame.get("data").cloned().unwrap_or(Value::Null))
        } else {
            let command = str_field(&frame, "command").unwrap_or("command");
            Err(str_field(&frame, "error")
                .map_or_else(|| format!("Pi {command} failed"), str::to_owned))
        };
        Ok(Some((id, reply)))
    }
}

#[derive(Clone)]
pub(crate) struct PiRpc {
    lines: LineClient<PiFraming>,
}

impl PiRpc {
    pub(crate) fn start<W>(stdin: W) -> Self
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self {
            lines: LineClient::start(stdin, PiFraming, "pi"),
        }
    }

    pub(crate) fn call(&self, mut command: Value) -> Result<Call, RpcError> {
        let name = kind(&command).unwrap_or("command").to_owned();
        let waiting = self.lines.call(|id| {
            command["id"] = Value::String(format!("{ID_PREFIX}{id}"));
            command
        });
        match waiting {
            Ok(waiting) => Ok(Call {
                command: name,
                waiting,
            }),
            Err(error) => Err(RpcError::unanswered(error, name)),
        }
    }

    pub(crate) async fn request(&self, command: Value, limit: Limit) -> Result<Value, RpcError> {
        self.call(command)?.wait(limit).await
    }

    pub(crate) fn send(&self, frame: Value) -> Result<(), RpcError> {
        let name = kind(&frame).unwrap_or("line").to_owned();
        self.lines
            .send(&frame)
            .map_err(|error| RpcError::unanswered(error, name))
    }

    pub(crate) fn route(&self, frame: Value) -> Option<Value> {
        self.lines.route(frame)
    }

    pub(crate) fn close(&self) {
        self.lines.close();
    }

    pub(crate) async fn failure(&self) -> CallError {
        self.lines.failure().await
    }
}

pub(crate) struct Call {
    command: String,
    waiting: line_client::PendingCall<Result<Value, String>>,
}

impl Call {
    pub(crate) async fn wait(self, limit: Limit) -> Result<Value, RpcError> {
        let Self { command, waiting } = self;
        match tokio::time::timeout(limit.value, waiting).await {
            Ok(Ok(Ok(data))) => Ok(data),
            Ok(Ok(Err(message))) => Err(RpcError::Refused { message }),
            Ok(Err(error)) => Err(RpcError::unanswered(error, command)),
            Err(_) => Err(RpcError::Timeout { command, limit }),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const LIMIT: Limit = Limit {
        name: "pi_request_timeout",
        value: Duration::from_secs(15),
    };

    #[tokio::test]
    async fn a_closed_stdin_fails_the_request_at_once() {
        let (stdin, reader) = tokio::io::duplex(64);
        drop(reader);
        let rpc = PiRpc::start(stdin);
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            rpc.request(json!({"type": "get_state"}), LIMIT),
        )
        .await
        .expect("the request ended before its bound");
        assert_eq!(
            error,
            Err(RpcError::Closed {
                command: "get_state".into()
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_write_still_times_out() {
        const SHORT: Limit = Limit {
            name: "pi_stats_timeout",
            value: Duration::from_secs(4),
        };
        let (stdin, _reader) = tokio::io::duplex(8);
        let rpc = PiRpc::start(stdin);
        let error = rpc
            .request(json!({"type": "get_state", "pad": "x".repeat(64)}), SHORT)
            .await;
        assert_eq!(
            error,
            Err(RpcError::Timeout {
                command: "get_state".into(),
                limit: SHORT
            })
        );
        assert!(
            error
                .unwrap_err()
                .to_string()
                .ends_with("within pi_stats_timeout=4 s")
        );
    }

    #[tokio::test]
    async fn responses_reach_their_caller_and_others_go_to_the_driver() {
        let (stdin, _reader) = tokio::io::duplex(4096);
        let rpc = PiRpc::start(stdin);
        let call = rpc.call(json!({"type": "set_model"})).expect("queued");
        let event = json!({"type": "agent_start"});
        assert_eq!(rpc.route(event.clone()), Some(event));
        let stray = json!({"type": "response", "id": "elsewhere", "success": true});
        assert_eq!(rpc.route(stray.clone()), Some(stray));
        let refusal = json!({"type": "response", "id": "mc_1", "command": "set_model",
                             "success": false, "error": "Model unavailable"});
        assert_eq!(rpc.route(refusal), None);
        assert_eq!(
            call.wait(LIMIT).await,
            Err(RpcError::Refused {
                message: "Model unavailable".into()
            })
        );
    }
}
