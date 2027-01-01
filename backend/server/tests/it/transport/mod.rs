pub(crate) mod auth;
mod binary;
mod commands;
mod conn;
mod deflate;
mod device_authority;
mod device_upgrade;
mod edge;
mod hardening;
mod lan;
mod listen;
mod outbound;
mod parts;
mod subscriptions;
mod traffic;
mod web;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::{FutureExt, SinkExt, StreamExt};
use minicode_client::{Client, ClientOptions, ConnectError, Endpoint};
use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::parts::Reassembler;
use minicode_protocol::{AppId, ByeReason, ClientFrame, ClientKind, Hello, HelloClient, Namespace};
use minicode_protocol::{PROTOCOL_GENERATION, ServerFrame, Welcome};
use minicode_runtime::{
    Admitted, CallContext, Clients, Gateway, GrantPolicy, GrantScope, GrantVerifier, Registry,
    RelayBudget, RelayFrame, RelayStream, Relayed, Reply,
};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::client::SchemaCheck;
use crate::support::sandbox::Sandbox;
use crate::support::schema::assert_frame;
use crate::support::test_module::{TestModule, WAIT, registry};

pub const BOOT: &str = "boot-1";
pub const ENVIRONMENT: &str = "env-local";

pub struct Setup {
    pub tcp_connections: usize,
    pub module: Arc<TestModule>,
    pub namespace: Namespace,
    pub clock: Clock,
    pub gateway: Option<Arc<dyn Gateway>>,
    pub grants: Option<Arc<dyn GrantVerifier>>,
    pub register: fn(&mut Registry),
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            tcp_connections: 128,
            module: TestModule::new(),
            namespace: Namespace::Dev,
            clock: Clock::system(),
            gateway: None,
            grants: None,
            register: |_| {},
        }
    }
}

pub struct Server {
    pub module: Arc<TestModule>,
    pub socket: PathBuf,
    pub port: u16,
    pub clients: Clients,
    pub shutdown: CancellationToken,
    pub served: Option<JoinHandle<std::io::Result<()>>>,
    _sandbox: Sandbox,
}

impl Server {
    pub async fn start() -> Server {
        Server::with(Setup::default()).await
    }

    pub async fn with(setup: Setup) -> Server {
        let sandbox = Sandbox::new();
        let socket = sandbox.root().join("host.sock");
        let module = setup.module;
        let clients = Clients::new();
        let mut registry = registry(&module);
        (setup.register)(&mut registry);
        let transport = Transport::new(TransportConfig {
            tcp_connections: setup.tcp_connections,
            devices: None,
            registry: Arc::new(registry),
            clients: clients.clone(),
            namespace: setup.namespace,
            environment_id: ENVIRONMENT.to_owned(),
            boot_id: BOOT.to_owned(),
            build: "test-build".to_owned(),
            version: None,
            stamp: None,
            clock: setup.clock,
            gateway: setup.gateway,
            grants: setup.grants,
        });
        let unix = bind_socket(&socket).unwrap();
        let tcp = bind_loopback(0).await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        let served = tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
        Server {
            module,
            socket,
            port,
            clients,
            shutdown,
            served: Some(served),
            _sandbox: sandbox,
        }
    }

    pub async fn client(&self, id: &str, check: &SchemaCheck) -> Client {
        self.connect(id, Vec::new(), check).await.unwrap()
    }

    pub async fn connect(
        &self,
        id: &str,
        features: Vec<String>,
        check: &SchemaCheck,
    ) -> Result<Client, ConnectError> {
        Client::connect(
            Endpoint::Socket(self.socket.clone()),
            options(id, features, check),
        )
        .await
    }

    pub async fn webview(
        &self,
        id: &str,
        ticket: &str,
        check: &SchemaCheck,
    ) -> Result<Client, ConnectError> {
        Client::connect(
            Endpoint::Webview {
                port: self.port,
                admission: minicode_client::Admission::Ticket(ticket.to_owned()),
                origin: "tauri://localhost".to_owned(),
            },
            options(id, Vec::new(), check),
        )
        .await
    }

    pub async fn raw(&self) -> Raw {
        let stream = tokio::net::UnixStream::connect(&self.socket).await.unwrap();
        Raw::over(Box::new(stream)).await
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

pub fn options(id: &str, features: Vec<String>, check: &SchemaCheck) -> ClientOptions {
    ClientOptions {
        id: id.to_owned(),
        kind: ClientKind::Desktop,
        name: format!("transport test {id}"),
        app: Some(AppId::MINICODE),
        device: None,
        version: None,
        stamp: None,
        features,
        observer: Some(check.observer()),
        grant: None,
    }
}

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "a test reader's frames are read one at a time"
)]
pub enum Read {
    Frame(ServerFrame),
    Binary,
    Closed(Option<u16>),
}

pub struct Raw {
    pub ws: WebSocketStream<Box<dyn Io>>,
    parts: Reassembler,
}

impl Raw {
    pub async fn over(stream: Box<dyn Io>) -> Raw {
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/ws", stream)
            .await
            .unwrap();
        Raw {
            ws,
            parts: Reassembler::new(),
        }
    }

    pub async fn send(&mut self, frame: &ClientFrame) {
        self.send_text(&serde_json::to_string(frame).unwrap()).await;
    }

    pub async fn send_text(&mut self, text: &str) {
        self.ws.send(Message::text(text)).await.unwrap();
    }

    pub async fn feed(&mut self, frame: &ClientFrame) {
        let text = serde_json::to_string(frame).unwrap();
        self.ws.feed(Message::text(text)).await.unwrap();
    }

    pub async fn hello(&mut self, id: &str) -> Welcome {
        self.send(&hello(id)).await;
        match self.frame().await {
            ServerFrame::Welcome(welcome) => welcome,
            other => panic!("expected welcome, got {other:?}"),
        }
    }

    pub async fn read(&mut self) -> Read {
        loop {
            let message = tokio::time::timeout(WAIT, self.ws.next())
                .await
                .expect("the server went quiet");
            let text = match message {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(Message::Binary(_))) => return Read::Binary,
                Some(Ok(Message::Close(frame))) => {
                    return Read::Closed(frame.map(|frame| frame.code.into()));
                }
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => return Read::Closed(None),
            };
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            assert_frame(&value);
            let frame: ServerFrame = serde_json::from_value(value).unwrap();
            let ServerFrame::Part(part) = frame else {
                return Read::Frame(frame);
            };
            if let Some(json) = self.parts.push(part).unwrap() {
                let value: Value = serde_json::from_str(&json).unwrap();
                assert_frame(&value);
                return Read::Frame(serde_json::from_value(value).unwrap());
            }
        }
    }

    pub async fn frame(&mut self) -> ServerFrame {
        match self.read().await {
            Read::Frame(frame) => frame,
            other => panic!("expected a text frame, got {other:?}"),
        }
    }

    pub async fn bye(&mut self) -> (ByeReason, String, Option<u16>) {
        let ServerFrame::Bye {
            reason,
            message,
            supported,
        } = self.frame().await
        else {
            panic!("expected bye");
        };
        assert_eq!(supported, vec![PROTOCOL_GENERATION]);
        let Read::Closed(code) = self.read().await else {
            panic!("expected the close after bye");
        };
        (reason, message, code)
    }

    pub async fn res(&mut self, id: u64) -> (Result<Value, BackendError>, Vec<ServerFrame>) {
        let mut before = Vec::new();
        loop {
            match self.frame().await {
                ServerFrame::Res {
                    id: answered,
                    outcome,
                    ..
                } if answered == id => {
                    let outcome = match outcome {
                        minicode_protocol::Outcome::Ok(value) => Ok(value),
                        minicode_protocol::Outcome::Err(error) => Err(error),
                    };
                    return (outcome, before);
                }
                other => before.push(other),
            }
        }
    }
}

pub fn hello(id: &str) -> ClientFrame {
    ClientFrame::Hello(Hello {
        protocol: PROTOCOL_GENERATION,
        client: HelloClient {
            id: id.to_owned(),
            kind: ClientKind::Desktop,
            name: "raw".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
        },
        grant: None,
        features: Vec::new(),
        dial: None,
    })
}

pub fn req(id: u64, method: &str, params: Value, command_id: Option<&str>) -> ClientFrame {
    ClientFrame::Req {
        id,
        method: method.to_owned(),
        params,
        command_id: command_id.map(str::to_owned),
        env: None,
        have: None,
    }
}

pub fn sub(id: u64, topic: &str, params: Value, cursor: Option<&str>) -> ClientFrame {
    ClientFrame::Sub {
        id,
        topic: topic.to_owned(),
        params,
        cursor: cursor.map(str::to_owned),
        env: None,
        have: None,
    }
}

pub fn to_env(mut frame: ClientFrame, env: &str) -> ClientFrame {
    if let ClientFrame::Req { env: to, .. } | ClientFrame::Sub { env: to, .. } = &mut frame {
        *to = Some(env.to_owned());
    }
    frame
}

pub fn with_have(mut frame: ClientFrame, have: &str) -> ClientFrame {
    if let ClientFrame::Req { have: to, .. } | ClientFrame::Sub { have: to, .. } = &mut frame {
        *to = Some(have.to_owned());
    }
    frame
}

pub fn code(result: &Result<Value, BackendError>) -> (ErrorCode, Option<&str>) {
    let error = result.as_ref().expect_err("expected an error");
    (error.code, error.reason.as_deref())
}

pub struct StubGateway {
    pub module: Arc<TestModule>,
    pub cursors: Mutex<Vec<Option<String>>>,
}

#[async_trait]
impl Gateway for StubGateway {
    async fn request(
        &self,
        env: &str,
        ctx: CallContext,
        method: &str,
        params: Value,
    ) -> Result<Admitted<Reply>, BackendError> {
        if method != "test.record" {
            return Ok(Admitted::Done(Reply::Value(
                json!({ "forwarded": method, "env": env }),
            )));
        }
        assert!(ctx.command_id.is_some(), "a forwarded command lost its id");
        let label = params["label"].as_str().unwrap().to_owned();
        self.module.note(format!("gateway:{label}:writing"));
        self.module
            .gate(&format!("written:{label}"))
            .notified()
            .await;
        self.module.note(format!("gateway:{label}:written"));
        let module = Arc::clone(&self.module);
        Ok(Admitted::Effect(
            async move {
                module.gate(&format!("remote:{label}")).notified().await;
                Ok(Reply::Value(json!({ "label": label })))
            }
            .boxed(),
        ))
    }

    async fn subscribe(
        &self,
        _env: &str,
        _ctx: CallContext,
        _topic: &str,
        _params: Value,
        cursor: Option<String>,
    ) -> Result<Box<dyn RelayStream>, BackendError> {
        self.cursors.lock().unwrap().push(cursor.clone());
        let frames = vec![
            ServerFrame::snap(1, json!({ "received": cursor }), "remote-boot.7".to_owned()),
            ServerFrame::evt(1, json!({ "n": 8 }), "remote-boot.8".to_owned()),
        ];
        Ok(Box::new(RemoteStream {
            frames: frames.into(),
            budget: Arc::new(Unbounded::default()),
        }))
    }
}

struct RemoteStream {
    frames: std::collections::VecDeque<ServerFrame>,
    budget: Arc<Unbounded>,
}

#[async_trait]
impl RelayStream for RemoteStream {
    async fn next(&mut self) -> Option<Relayed> {
        let Some(frame) = self.frames.pop_front() else {
            return futures::future::pending().await;
        };
        let text = serde_json::to_string(&frame).unwrap();
        Some(Relayed {
            bytes: text.len(),
            frame: RelayFrame::Text(text),
        })
    }

    fn budget(&self) -> Arc<dyn RelayBudget> {
        self.budget.clone()
    }
}

#[derive(Default)]
struct Unbounded {
    changed: Notify,
}

impl RelayBudget for Unbounded {
    fn transfer(&self, _received: usize, _queued: usize) -> Result<(), usize> {
        Ok(())
    }

    fn written(&self, _bytes: usize) {}

    fn held_since(&self) -> Option<Instant> {
        None
    }

    fn hold_changed(&self) -> &Notify {
        &self.changed
    }
}

pub struct TestGrants;

struct EchoOnly;

impl GrantPolicy for EchoOnly {
    fn allows_method(&self, name: &str) -> bool {
        name == "test.echo"
    }

    fn allows_topic(&self, _name: &str) -> bool {
        false
    }
}

impl GrantVerifier for TestGrants {
    fn verify(&self, grant: &str) -> Result<GrantScope, BackendError> {
        if grant != "scoped" {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "the grant is unknown or expired",
            ));
        }
        Ok(GrantScope {
            token: grant.to_owned(),
            policy: Arc::new(EchoOnly),
        })
    }
}
