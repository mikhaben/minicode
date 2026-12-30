use minicode_kernel::LogCause;
use minicode_kernel::lock;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use super::jsonl::{HARNESS_LINE_BYTES, JsonlReader, LineError};
use super::line_client::{self, CallError, Framing, LineClient, RPC_WRITE_TIMEOUT};
use minicode_kernel::LimitExceeded;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RpcId {
    Num(i64),
    Str(String),
}

impl RpcId {
    fn from_value(value: &Value) -> Option<RpcId> {
        if let Some(n) = value.as_i64() {
            return Some(RpcId::Num(n));
        }
        if let Some(s) = value.as_str() {
            return Some(RpcId::Str(s.to_owned()));
        }
        integral(value).map(RpcId::Num)
    }

    fn to_value(&self) -> Value {
        match self {
            RpcId::Num(n) => Value::from(*n),
            RpcId::Str(s) => Value::from(s.as_str()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RpcOptions {
    pub header: bool,
    pub label: &'static str,
    pub incoming_capacity: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: RpcId,
        method: String,
        params: Value,
    },
    Response {
        id: u64,
        result: Result<Value, RpcError>,
    },
    Closed {
        reason: String,
    },
    Failed {
        error: RpcError,
    },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RpcError {
    #[error("{method}: {message}")]
    Remote {
        method: String,
        code: Option<i64>,
        message: String,
        data: Option<Box<Value>>,
    },
    #[error("{method}: the process exited before it answered")]
    Closed { method: String },
    #[error("{0}")]
    QueueFull(LimitExceeded),
    #[error("{method}: no answer within {limit_ms} ms")]
    Timeout { method: String, limit_ms: u64 },
    #[error("stdin write did not finish within {limit_ms} ms")]
    WriteStalled { limit_ms: u64 },
    #[error("{0}")]
    LimitExceeded(LimitExceeded),
}

impl minicode_kernel::LogCause for RpcError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            RpcError::Remote {
                code: Some(code), ..
            } => format!("rpc.Remote.{code}").into(),
            RpcError::QueueFull(limit) | RpcError::LimitExceeded(limit) => limit.cause(),
            other => minicode_kernel::cause::variant("rpc", other),
        }
    }
}

impl RpcError {
    fn unanswered(error: CallError, method: String) -> RpcError {
        match error {
            CallError::Closed | CallError::Broken => RpcError::Closed { method },
            CallError::Stalled => RpcError::WriteStalled {
                limit_ms: millis(RPC_WRITE_TIMEOUT),
            },
            CallError::QueueFull(limit) => RpcError::QueueFull(limit),
            CallError::LimitExceeded(limit) => RpcError::LimitExceeded(limit),
        }
    }
}

struct Remote {
    code: Option<i64>,
    message: String,
    data: Option<Box<Value>>,
}

struct JsonRpc {
    label: &'static str,
}

impl Framing for JsonRpc {
    type Reply = Result<Value, Remote>;

    fn response(&self, mut frame: Value) -> Result<Option<(u64, Self::Reply)>, Value> {
        let Some(object) = frame.as_object_mut() else {
            return Err(frame);
        };
        let is_response = !matches!(object.get("method"), Some(Value::String(_)))
            && object.get("id").is_some_and(|id| !id.is_null());
        if !is_response {
            return Err(frame);
        }
        let label = self.label;
        let reply = if let Some(error) = object.get("error") {
            Err(remote_error(error, label))
        } else if let Some(result) = object.remove("result") {
            Ok(result)
        } else {
            tracing::debug!(label, "skipped a response with neither result nor error");
            return Ok(None);
        };
        let id = object.get("id").unwrap_or(&Value::Null);
        match response_id(id).and_then(|id| u64::try_from(id).ok()) {
            Some(id) => Ok(Some((id, reply))),
            None => {
                tracing::debug!(label, %id, "skipped a response with an unusable id");
                Ok(None)
            }
        }
    }
}

type InOrder = Arc<Mutex<HashMap<u64, String>>>;

#[derive(Clone)]
pub struct RpcClient {
    lines: LineClient<JsonRpc>,
    header: bool,
    in_order: InOrder,
}

impl RpcClient {
    pub fn start<W, R>(
        stdin: W,
        stdout: R,
        opts: RpcOptions,
    ) -> (RpcClient, mpsc::Receiver<Incoming>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        let framing = JsonRpc { label: opts.label };
        let lines = LineClient::start(stdin, framing, opts.label);
        let (incoming_tx, incoming_rx) = mpsc::channel(opts.incoming_capacity);
        let in_order = InOrder::default();
        tokio::spawn(read_loop(
            stdout,
            incoming_tx,
            lines.clone(),
            Arc::clone(&in_order),
            opts.label,
        ));
        let client = RpcClient {
            lines,
            header: opts.header,
            in_order,
        };
        (client, incoming_rx)
    }

    pub fn call(&self, method: &str, params: Value) -> Result<PendingCall, RpcError> {
        let call = self.lines.call(|id| {
            let mut frame = self.frame();
            frame.insert("id".into(), Value::from(id));
            frame.insert("method".into(), Value::from(method));
            if !params.is_null() {
                frame.insert("params".into(), params);
            }
            Value::Object(frame)
        });
        match call {
            Ok(call) => Ok(PendingCall {
                call,
                method: method.to_owned(),
            }),
            Err(error) => Err(RpcError::unanswered(error, method.to_owned())),
        }
    }

    pub fn call_in_order(&self, method: &str, params: Value) -> Result<u64, RpcError> {
        let mut issued = None;
        let call = self.lines.call(|id| {
            issued = Some(id);
            lock(&self.in_order).insert(id, method.to_owned());
            let mut frame = self.frame();
            frame.insert("id".into(), Value::from(id));
            frame.insert("method".into(), Value::from(method));
            if !params.is_null() {
                frame.insert("params".into(), params);
            }
            Value::Object(frame)
        });
        let id = issued.expect("the frame builder ran");
        match call {
            Ok(pending) => {
                drop(pending);
                Ok(id)
            }
            Err(error) => {
                lock(&self.in_order).remove(&id);
                Err(RpcError::unanswered(error, method.to_owned()))
            }
        }
    }

    pub fn notify(&self, method: &str, params: Option<Value>) -> Result<(), RpcError> {
        let mut frame = self.frame();
        frame.insert("method".into(), Value::from(method));
        if let Some(params) = params {
            frame.insert("params".into(), params);
        }
        self.send(method.to_owned(), frame)
    }

    pub fn respond(&self, id: &RpcId, result: Value) -> Result<(), RpcError> {
        let mut frame = self.frame();
        frame.insert("id".into(), id.to_value());
        frame.insert("result".into(), result);
        self.send(response_label(id), frame)
    }

    pub fn respond_error(&self, id: &RpcId, code: i64, message: &str) -> Result<(), RpcError> {
        let mut frame = self.frame();
        frame.insert("id".into(), id.to_value());
        frame.insert(
            "error".into(),
            serde_json::json!({ "code": code, "message": message }),
        );
        self.send(response_label(id), frame)
    }

    pub fn is_closed(&self) -> bool {
        self.lines.is_closed()
    }

    pub async fn failure(&self) -> CallError {
        self.lines.failure().await
    }

    pub fn close(&self) {
        self.lines.close();
    }

    pub fn fail_write(&self, error: CallError) {
        self.lines.fail_write(error);
    }

    fn frame(&self) -> Map<String, Value> {
        let mut frame = Map::new();
        if self.header {
            frame.insert("jsonrpc".into(), Value::from("2.0"));
        }
        frame
    }

    fn send(&self, name: String, frame: Map<String, Value>) -> Result<(), RpcError> {
        self.lines
            .send(&Value::Object(frame))
            .map_err(|error| RpcError::unanswered(error, name))
    }
}

pub struct PendingCall {
    call: line_client::PendingCall<Result<Value, Remote>>,
    method: String,
}

impl Future for PendingCall {
    type Output = Result<Value, RpcError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let reply = match Pin::new(&mut self.call).poll(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(reply) => reply,
        };
        let method = self.method.clone();
        Poll::Ready(match reply {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(Remote {
                code,
                message,
                data,
            })) => Err(RpcError::Remote {
                method,
                code,
                message,
                data,
            }),
            Err(error) => Err(RpcError::unanswered(error, method)),
        })
    }
}

pub async fn with_timeout(
    call: PendingCall,
    method: &str,
    limit: Duration,
) -> Result<Value, RpcError> {
    match tokio::time::timeout(limit, call).await {
        Ok(outcome) => outcome,
        Err(_) => Err(RpcError::Timeout {
            method: method.to_owned(),
            limit_ms: millis(limit),
        }),
    }
}

async fn read_loop<R: AsyncRead + Unpin>(
    stdout: R,
    incoming: mpsc::Sender<Incoming>,
    lines: LineClient<JsonRpc>,
    in_order: InOrder,
    label: &'static str,
) {
    let mut reader = JsonlReader::new(stdout, HARNESS_LINE_BYTES);
    let reason = loop {
        let next = tokio::select! {
            biased;
            error = lines.failure() => {
                let _ = incoming.send(Incoming::Failed {
                    error: RpcError::unanswered(error, "transport".into()),
                }).await;
                break "stdin failed".to_owned();
            }
            next = reader.next_value() => next,
        };
        let message = match next {
            Ok(Some(Ok(message))) => message,
            Ok(Some(Err(LineError::TooLong { limit: error, .. }))) => {
                lines.fail(CallError::LimitExceeded(error));
                let _ = incoming
                    .send(Incoming::Failed {
                        error: RpcError::LimitExceeded(error),
                    })
                    .await;
                break "stdout frame exceeded its limit".to_owned();
            }
            Ok(Some(Err(error))) => {
                tracing::debug!(label, error_kind = %error.cause(), "skipped a stdout line");
                continue;
            }
            Ok(None) => break "stdout closed".to_owned(),
            Err(error) => break format!("stdout read failed: {error}"),
        };
        let message = match ordered_reply(&in_order, message, label) {
            Ok(reply) => Some(reply),
            Err(message) => lines
                .route(message)
                .and_then(|m| incoming_message(m, label)),
        };
        let Some(message) = message else {
            continue;
        };
        if !incoming.is_closed() {
            let _ = incoming.send(message).await;
        }
    };
    lines.close();
    let mut unanswered: Vec<(u64, String)> = lock(&in_order).drain().collect();
    unanswered.sort_unstable();
    for (id, method) in unanswered {
        let result = Err(RpcError::Closed { method });
        let _ = incoming.send(Incoming::Response { id, result }).await;
    }
    let _ = incoming.send(Incoming::Closed { reason }).await;
}

fn ordered_reply(in_order: &InOrder, mut frame: Value, label: &str) -> Result<Incoming, Value> {
    let id = match frame.as_object() {
        Some(object) if !matches!(object.get("method"), Some(Value::String(_))) => object
            .get("id")
            .and_then(response_id)
            .and_then(|id| u64::try_from(id).ok()),
        _ => None,
    };
    let Some((id, method)) = id.and_then(|id| Some((id, lock(in_order).remove(&id)?))) else {
        return Err(frame);
    };
    let object = frame.as_object_mut().expect("checked above");
    let result = match object.get("error") {
        Some(error) => {
            let Remote {
                code,
                message,
                data,
            } = remote_error(error, label);
            Err(RpcError::Remote {
                method,
                code,
                message,
                data,
            })
        }
        None => Ok(object.remove("result").unwrap_or(Value::Null)),
    };
    Ok(Incoming::Response { id, result })
}

fn incoming_message(mut message: Value, label: &'static str) -> Option<Incoming> {
    let Some(object) = message.as_object_mut() else {
        tracing::debug!(label, "skipped a stdout value that isn't an object");
        return None;
    };
    let params = object.remove("params").unwrap_or(Value::Null);
    let id = object.remove("id").filter(|id| !id.is_null());
    let method = match object.remove("method") {
        Some(Value::String(method)) => method,
        _ => {
            tracing::debug!(label, "skipped a message with neither method nor id");
            return None;
        }
    };
    match id {
        Some(id) => match RpcId::from_value(&id) {
            Some(id) => Some(Incoming::Request { id, method, params }),
            None => {
                tracing::debug!(label, method, %id, "skipped a request with an unusable id");
                None
            }
        },
        None => Some(Incoming::Notification { method, params }),
    }
}

fn response_id(id: &Value) -> Option<i64> {
    if let Some(n) = id.as_i64() {
        return Some(n);
    }
    if let Some(s) = id.as_str() {
        return s.parse().ok();
    }
    integral(id)
}

fn integral(value: &Value) -> Option<i64> {
    let f = value.as_f64()?;
    (f.fract() == 0.0 && f >= i64::MIN as f64 && f < i64::MAX as f64).then_some(f as i64)
}

fn remote_error(error: &Value, label: &str) -> Remote {
    let code = error.get("code").and_then(Value::as_i64);
    let message = match (error.get("message").and_then(Value::as_str), code) {
        (Some(message), _) if !message.is_empty() => message.to_owned(),
        (_, Some(code)) => format!("{label} error {code}"),
        _ => error.to_string(),
    };
    Remote {
        code,
        message,
        data: error
            .get("data")
            .filter(|data| !data.is_null())
            .cloned()
            .map(Box::new),
    }
}

fn response_label(id: &RpcId) -> String {
    match id {
        RpcId::Num(n) => format!("response to {n}"),
        RpcId::Str(s) => format!("response to {s:?}"),
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    use super::*;

    fn options() -> RpcOptions {
        RpcOptions {
            header: true,
            label: "test",
            incoming_capacity: 16,
        }
    }

    fn pending(client: &RpcClient) -> usize {
        client.lines.pending_calls()
    }

    #[tokio::test]
    async fn call_after_eof_fails_at_once_without_a_pending_entry() {
        let (stdin, _child_stdin) = tokio::io::duplex(1024);
        let (child_stdout, stdout) = tokio::io::duplex(1024);
        let (client, mut incoming) = RpcClient::start(stdin, stdout, options());
        drop(child_stdout);
        assert!(matches!(
            incoming.recv().await,
            Some(Incoming::Closed { .. })
        ));
        let result = client.call("session/prompt", json!({}));
        assert!(matches!(result, Err(RpcError::Closed { method }) if method == "session/prompt"));
        assert_eq!(pending(&client), 0);
        assert!(client.is_closed());
    }

    #[tokio::test]
    async fn a_reply_asked_in_order_arrives_behind_every_frame_written_before_it() {
        let (stdin, _child_stdin) = tokio::io::duplex(1024);
        let (mut child_stdout, stdout) = tokio::io::duplex(64 * 1024);
        let (client, mut incoming) = RpcClient::start(
            stdin,
            stdout,
            RpcOptions {
                incoming_capacity: 1,
                ..options()
            },
        );
        let id = client
            .call_in_order("session/prompt", json!({}))
            .expect("sent");
        let mut frames = String::new();
        for index in 0..3 {
            frames.push_str(&format!("{{\"method\":\"update\",\"params\":{index}}}\n"));
        }
        frames.push_str(&format!("{{\"id\":{id},\"result\":\"done\"}}\n"));
        child_stdout
            .write_all(frames.as_bytes())
            .await
            .expect("write");
        for index in 0..3 {
            assert_eq!(
                incoming.recv().await,
                Some(Incoming::Notification {
                    method: "update".into(),
                    params: json!(index)
                })
            );
        }
        assert_eq!(
            incoming.recv().await,
            Some(Incoming::Response {
                id,
                result: Ok(json!("done"))
            })
        );
        let failed = client
            .call_in_order("session/prompt", json!({}))
            .expect("sent");
        child_stdout
            .write_all(
                format!(
                    "{{\"id\":{failed},\"error\":{{\"code\":-32000,\"message\":\"quota\"}}}}\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write");
        assert!(matches!(
            incoming.recv().await,
            Some(Incoming::Response { id, result: Err(RpcError::Remote { code: Some(-32000), method, .. }) })
                if id == failed && method == "session/prompt"
        ));
        assert_eq!(pending(&client), 0);
        let unanswered = client
            .call_in_order("session/prompt", json!({}))
            .expect("sent");
        drop(child_stdout);
        assert!(matches!(
            incoming.recv().await,
            Some(Incoming::Response { id, result: Err(RpcError::Closed { method }) })
                if id == unanswered && method == "session/prompt"
        ));
        assert!(matches!(
            incoming.recv().await,
            Some(Incoming::Closed { .. })
        ));
    }

    #[tokio::test]
    async fn dropping_a_call_forgets_its_id() {
        let (stdin, _child_stdin) = tokio::io::duplex(1024);
        let (mut child_stdout, stdout) = tokio::io::duplex(1024);
        let (client, mut incoming) = RpcClient::start(stdin, stdout, options());
        let call = client.call("slow", Value::Null).expect("call");
        assert_eq!(pending(&client), 1);
        drop(call);
        assert_eq!(pending(&client), 0);
        child_stdout
            .write_all(b"{\"id\":1,\"result\":\"late\"}\n{\"method\":\"after\"}\n")
            .await
            .expect("write");
        assert_eq!(
            incoming.recv().await,
            Some(Incoming::Notification {
                method: "after".into(),
                params: Value::Null
            })
        );
    }
}
