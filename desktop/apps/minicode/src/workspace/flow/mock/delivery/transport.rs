use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::*;

#[derive(Default)]
pub(super) struct Gate {
    released: AtomicBool,
    changed: Notify,
}

impl Gate {
    pub(super) fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    async fn wait(&self) {
        loop {
            let changed = self.changed.notified();
            if self.released.load(Ordering::SeqCst) {
                return;
            }
            changed.await;
        }
    }
}

#[derive(Clone)]
pub(super) enum Outcome {
    Forward,
    Disconnect,
    DisconnectAfterReceipt,
    Refuse { uncertain: bool },
    Receipt,
}

struct Rule {
    method: &'static str,
    gate: Option<Arc<Gate>>,
    outcome: Outcome,
}

pub(super) struct Transport {
    pub(super) url: String,
    rules: Arc<Mutex<VecDeque<Rule>>>,
    task: JoinHandle<()>,
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Transport {
    pub(super) fn start(runtime: &tokio::runtime::Runtime, server: &MockServer) -> Self {
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("proxy listener");
        let port = listener.local_addr().expect("proxy address").port();
        let rules = Arc::new(Mutex::new(VecDeque::<Rule>::new()));
        let scripted = rules.clone();
        let upstream = server.url.clone();
        let ticket = server.ticket.clone();
        let task = runtime.spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((socket, _)) = listener.accept().await {
                socket.set_nodelay(true).expect("proxy client TCP_NODELAY");
                let scripted = scripted.clone();
                let upstream = upstream.clone();
                let ticket = ticket.clone();
                connections.spawn(async move {
                    #[expect(clippy::result_large_err, reason = "tungstenite fixes the handshake callback's response error type")]
                    let client = tokio_tungstenite::accept_hdr_async(socket, |_: &_, mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        response.headers_mut().insert("Sec-WebSocket-Protocol", "minicode.1".parse().expect("protocol"));
                        Ok(response)
                    }).await.expect("client WebSocket");
                    let mut request = upstream.into_client_request().expect("upstream request");
                    request.headers_mut().insert("Sec-WebSocket-Protocol", format!("minicode.1, ticket.{ticket}").parse().expect("ticket header"));
                    let (server, _) = tokio_tungstenite::connect_async_with_config(request, None, true).await.expect("mock WebSocket");
                    let (mut send_server, mut from_client) = client.split();
                    let (mut send_mock, mut from_mock) = server.split();
                    let (replies, mut synthetic) = mpsc::unbounded_channel::<Message>();
                    let lost = Mutex::new(HashSet::<u64>::new());
                    let requests = async {
                        while let Some(Ok(message)) = from_client.next().await {
                            let frame = message.to_text().ok().and_then(|text| serde_json::from_str::<Value>(text).ok());
                            let rule = frame.as_ref().and_then(|frame| {
                                let mut rules = scripted.lock().expect("script");
                                let index = rules.iter().position(|rule| frame["method"] == rule.method)?;
                                rules.remove(index)
                            });
                            if let Some(rule) = rule {
                                if let Some(gate) = rule.gate { gate.wait().await; }
                                let frame = frame.expect("a request");
                                let answer = match rule.outcome {
                                    Outcome::Forward => None,
                                    Outcome::Disconnect => break,
                                    Outcome::DisconnectAfterReceipt => {
                                        lost.lock().expect("lost receipts").insert(frame["id"].as_u64().expect("request id"));
                                        None
                                    },
                                    Outcome::Refuse { uncertain } => Some(json!({"t":"res", "id":frame["id"], "err":{
                                        "code":"conflict", "reason":"journey_refusal", "message":"The session cannot take this turn.", "retryable":false, "uncertain":uncertain
                                    }})),
                                    Outcome::Receipt => Some(json!({"t":"res", "id":frame["id"], "ok":{
                                        "commandId":frame["commandId"], "revision":1, "sessionId":frame["params"]["sessionId"]
                                    }})),
                                };
                                if let Some(answer) = answer {
                                    if replies.send(Message::Text(answer.to_string().into())).is_err() { break; }
                                    continue;
                                }
                            }
                            if send_mock.send(message).await.is_err() { break; }
                        }
                    };
                    let answers = async {
                        loop {
                            let message = tokio::select! {
                                received = from_mock.next() => match received { Some(Ok(message)) => message, _ => break },
                                received = synthetic.recv() => match received { Some(message) => message, None => break },
                            };
                            if let Some(frame) = message.to_text().ok().and_then(|text| serde_json::from_str::<Value>(text).ok())
                                && frame["t"] == "res"
                                && frame["id"].as_u64().is_some_and(|id| lost.lock().expect("lost receipts").remove(&id)) {
                                break;
                            }
                            if send_server.send(message).await.is_err() { break; }
                        }
                    };
                    tokio::select! { _ = requests => {}, _ = answers => {} }
                });
            }
        });
        Self {
            url: format!("ws://127.0.0.1:{port}/ws"),
            rules,
            task,
        }
    }

    pub(super) fn next(&self, method: &'static str, outcome: Outcome, held: bool) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        self.rules.lock().expect("script").push_back(Rule {
            method,
            gate: held.then(|| gate.clone()),
            outcome,
        });
        gate
    }
}
