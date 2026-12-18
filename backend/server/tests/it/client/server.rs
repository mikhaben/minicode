use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use axum::routing::get;
use minicode_protocol::binary::{self, BinaryFrame};
use minicode_protocol::parts;
use minicode_protocol::{
    ClientFrame, ErrorCode, MAX_FRAME_BYTES, Outcome, ServerFrame, WS_PATH, WireError,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::support::sandbox::Sandbox;

pub const WAIT: Duration = Duration::from_secs(10);

pub const COUNTER: &str = "test.counter";

#[derive(Debug, Clone)]
pub struct Upgrade {
    pub uri: String,
    pub origin: Option<String>,
    pub protocols: Option<String>,
}

#[derive(Default)]
pub struct Hub {
    pub answer: String,
    pub hellos: Vec<String>,
    pub frames: Vec<ClientFrame>,
    pub binary: Vec<Vec<u8>>,
    pub upgrades: Vec<Upgrade>,
    pub drop_on: Vec<&'static str>,
    pub published: u64,
    subscribers: Vec<(u64, mpsc::UnboundedSender<Message>)>,
    kills: Vec<oneshot::Sender<()>>,
}

impl Hub {
    pub fn requests(&self) -> Vec<(u64, String, Option<String>)> {
        self.frames
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Req {
                    id,
                    method,
                    command_id,
                    ..
                } => Some((*id, method.clone(), command_id.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn subs(&self) -> Vec<(u64, Value, Option<String>)> {
        self.frames
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Sub {
                    id, params, cursor, ..
                } => Some((*id, params.clone(), cursor.clone())),
                _ => None,
            })
            .collect()
    }
}

pub struct TestServer {
    state: Arc<Shared>,
    socket: PathBuf,
    _sandbox: Sandbox,
}

struct Shared {
    hub: Mutex<Hub>,
    changed: watch::Sender<u64>,
}

impl Shared {
    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap()
    }

    fn touch(&self) {
        self.changed.send_modify(|count| *count += 1);
    }
}

impl TestServer {
    fn new() -> TestServer {
        let sandbox = Sandbox::new();
        let hub = Hub {
            answer: compact(&crate::protocol::fixtures::read("welcome.json")),
            ..Hub::default()
        };
        TestServer {
            state: Arc::new(Shared {
                hub: Mutex::new(hub),
                changed: watch::channel(0).0,
            }),
            socket: sandbox.root().join("host.sock"),
            _sandbox: sandbox,
        }
    }

    pub fn on_socket() -> TestServer {
        let server = TestServer::new();
        let listener = tokio::net::UnixListener::bind(&server.socket).unwrap();
        tokio::spawn(axum::serve(listener, router(server.state.clone())).into_future());
        server
    }

    pub async fn on_loopback() -> (TestServer, u16) {
        let server = TestServer::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(axum::serve(listener, router(server.state.clone())).into_future());
        (server, port)
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn hub(&self) -> MutexGuard<'_, Hub> {
        self.state.hub()
    }

    pub async fn until(&self, what: &str, done: impl Fn(&Hub) -> bool) {
        let mut changed = self.state.changed.subscribe();
        let waited = tokio::time::timeout(WAIT, async {
            loop {
                if done(&self.hub()) {
                    return;
                }
                changed.changed().await.unwrap();
            }
        })
        .await;
        assert!(waited.is_ok(), "timed out waiting for {what}");
    }

    pub fn publish(&self, pad: usize) {
        let mut hub = self.hub();
        hub.published += 1;
        let n = hub.published;
        let data = json!({ "n": n, "pad": "x".repeat(pad) });
        hub.subscribers.retain(|(id, out)| {
            out.send(text(&ServerFrame::evt(*id, data.clone(), format!("c{n}"))))
                .is_ok()
        });
    }

    pub fn end(&self, reason: minicode_protocol::EndReason, error: WireError) {
        let hub = self.hub();
        for (id, out) in &hub.subscribers {
            out.send(text(&ServerFrame::End {
                id: *id,
                reason,
                resume_cursor: Some("remote-boot.7".to_owned()),
                error: Some(error.clone()),
            }))
            .unwrap();
        }
    }

    pub fn malformed_event(&self) {
        let hub = self.hub();
        for (id, out) in &hub.subscribers {
            out.send(Message::Text(malformed("evt", *id).into()))
                .unwrap();
        }
    }

    pub fn output(&self, sub: u64, offset: u64, bytes: &[u8]) {
        let hub = self.hub();
        let (_, out) = hub
            .subscribers
            .iter()
            .find(|(id, _)| *id == sub)
            .expect("a live subscription");
        let frame = binary::encode(&BinaryFrame::TerminalOutput { sub, offset, bytes });
        out.send(Message::Binary(frame.into())).unwrap();
    }

    pub fn drop_connections(&self) {
        let mut hub = self.hub();
        hub.subscribers.clear();
        for kill in hub.kills.drain(..) {
            let _ = kill.send(());
        }
    }
}

fn compact(json: &str) -> String {
    serde_json::to_string(&serde_json::from_str::<Value>(json).unwrap()).unwrap()
}

fn text(frame: &ServerFrame) -> Message {
    Message::Text(serde_json::to_string(frame).unwrap().into())
}

fn router(state: Arc<Shared>) -> Router {
    Router::new().route(WS_PATH, get(upgrade)).with_state(state)
}

async fn upgrade(
    upgrade: WebSocketUpgrade,
    headers: HeaderMap,
    uri: Uri,
    State(state): State<Arc<Shared>>,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    };
    state.hub().upgrades.push(Upgrade {
        uri: uri.to_string(),
        origin: header("origin"),
        protocols: header("sec-websocket-protocol"),
    });
    state.touch();
    upgrade
        .protocols(["minicode.1"])
        .on_upgrade(move |socket| connection(socket, state))
}

async fn connection(mut socket: WebSocket, state: Arc<Shared>) {
    let Some(Ok(Message::Text(hello))) = socket.recv().await else {
        return;
    };
    let answer = {
        let mut hub = state.hub();
        hub.hellos.push(hello.as_str().to_owned());
        hub.answer.clone()
    };
    state.touch();
    if socket.send(Message::Text(answer.into())).await.is_err() {
        return;
    }
    let (out, mut outbound) = mpsc::unbounded_channel::<Message>();
    let (kill, mut killed) = oneshot::channel();
    state.hub().kills.push(kill);
    loop {
        tokio::select! {
            _ = &mut killed => return,
            Some(message) = outbound.recv() => {
                if socket.send(message).await.is_err() {
                    return;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Text(frame))) => {
                    let frame: ClientFrame = serde_json::from_str(frame.as_str()).unwrap();
                    let keep = handle(&state, frame, &out);
                    state.touch();
                    if !keep {
                        return;
                    }
                }
                Some(Ok(Message::Binary(frame))) => {
                    state.hub().binary.push(frame.to_vec());
                    state.touch();
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return,
            },
        }
    }
}

fn handle(state: &Shared, frame: ClientFrame, out: &mpsc::UnboundedSender<Message>) -> bool {
    let mut hub = state.hub();
    hub.frames.push(frame.clone());
    match frame {
        ClientFrame::Req {
            id, method, params, ..
        } => {
            if hub.drop_on.contains(&method.as_str()) {
                return false;
            }
            let outcome = match method.as_str() {
                "test.malformed" => {
                    out.send(Message::Text(malformed("res", id).into()))
                        .unwrap();
                    return true;
                }
                "test.hang" => return true,
                "test.big" => Outcome::Ok(json!(big_text())),
                "test.fail" => Outcome::Err(
                    WireError::new(ErrorCode::Conflict, "another command used this id")
                        .with_reason("command_signature_mismatch"),
                ),
                _ => Outcome::Ok(params),
            };
            let json = serde_json::to_string(&ServerFrame::res(id, outcome)).unwrap();
            if json.len() > MAX_FRAME_BYTES {
                for part in parts::split_for(&json, MAX_FRAME_BYTES, None).unwrap() {
                    let _ = out.send(text(&part));
                }
            } else {
                let _ = out.send(Message::Text(json.into()));
            }
        }
        ClientFrame::Sub { id, topic, .. } => {
            assert_eq!(topic, COUNTER);
            let n = hub.published;
            let _ = out.send(text(&ServerFrame::snap(
                id,
                json!({ "n": n }),
                format!("c{n}"),
            )));
            hub.subscribers.push((id, out.clone()));
        }
        ClientFrame::Unsub { id } => hub.subscribers.retain(|(sub, _)| *sub != id),
        ClientFrame::Cancel { .. } => {}
        ClientFrame::Hello(_) => return false,
    }
    true
}

fn malformed(kind: &str, id: u64) -> String {
    format!(
        "{{\"t\":\"{kind}\",\"id\":{id},\"payload\":\"{}\\",
        "x".repeat(MAX_FRAME_BYTES)
    )
}

pub fn big_text() -> String {
    let mut text = String::from("ab");
    while text.len() < 9 * 1024 * 1024 {
        text.push_str("🙂ї€");
    }
    text
}
