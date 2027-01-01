use minicode_client::{CallError, RawStep, RawSubscribe};
use minicode_kernel::ManualClock;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::EndReason;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams, WebviewTicket};
use serde_json::json;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};

use super::{Server, Setup};
use crate::client::SchemaCheck;
use crate::support::schema::{SchemaRef, assert_payload};
use crate::support::test_module::{TestEcho, Word};

mod connections;
mod cookies;
mod device_auth;
mod devices_topic;
mod http;
mod pairing;
mod refusal_records;
mod relay;
mod revocation;
mod tailscale;
mod tickets;

const ORIGIN: &str = "tauri://localhost";

pub(super) struct AuthHost {
    _sandbox: crate::support::sandbox::Sandbox,
    pub(super) store: minicode_platform::store::Store,
    devices: minicode_host::internals::auth::DeviceStore,
    clients: minicode_runtime::Clients,
    pub(super) clock: ManualClock,
    pub(super) admin: minicode_client::Client,
    pub(super) port: u16,
    stop: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    db: std::path::PathBuf,
}

impl AuthHost {
    pub(super) async fn start() -> Self {
        Self::launch(crate::support::sandbox::Sandbox::new(), None).await
    }

    pub(super) async fn launch(
        sandbox: crate::support::sandbox::Sandbox,
        lan: Option<minicode_host::transport::lan::LanConfig>,
    ) -> Self {
        use minicode_host::internals::auth::{AUTH_SCHEMA, DeviceStore};
        use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
        let db = sandbox.root().join("devices.sqlite");
        let store = minicode_platform::store::Store::open(
            &db,
            &[
                minicode_platform::store::ModuleSchema {
                    id: "auth",
                    schema: AUTH_SCHEMA,
                    migrations: &[],
                },
                minicode_platform::store::ModuleSchema {
                    id: "backend",
                    schema: minicode_runtime::backend::SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        let clock = ManualClock::new(1000);
        let socket = sandbox.root().join("devices.sock");
        let unix = bind_socket(&socket).unwrap();
        let tcp = bind_loopback(0).await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let devices = DeviceStore::new(store.clone(), clock.clock());
        let clients = minicode_runtime::Clients::new();
        let mut registry = minicode_runtime::Registry::new();
        registry.method::<minicode_protocol::backend::BackendPing, _, _>(|_ctx, _params| async {
            Ok(minicode_protocol::backend::NoParams {})
        });
        let transport = Transport::new(TransportConfig {
            tcp_connections: 128,
            devices: Some(devices.clone()),
            registry: std::sync::Arc::new(registry),
            clients: clients.clone(),
            namespace: minicode_protocol::Namespace::Dev,
            environment_id: "auth-test-env".into(),
            boot_id: "auth-test-boot".into(),
            build: "auth-test".into(),
            version: None,
            stamp: None,
            clock: clock.clock(),
            gateway: None,
            grants: None,
        });
        let transport = match lan {
            Some(lan) => transport.with_lan(lan),
            None => transport,
        };
        let stop = tokio_util::sync::CancellationToken::new();
        let stopping = stop.clone();
        let task = tokio::spawn(async move { transport.serve(unix, tcp, stopping).await });
        let admin = minicode_client::Client::connect(
            minicode_client::Endpoint::Socket(socket),
            super::options("auth-admin", vec![], &SchemaCheck::default()),
        )
        .await
        .unwrap();
        Self {
            _sandbox: sandbox,
            store,
            devices,
            clients,
            clock,
            admin,
            port,
            stop,
            task,
            db,
        }
    }

    pub(super) async fn code(&self) -> minicode_protocol::auth::PairingCreated {
        self.admin
            .call::<minicode_protocol::auth::AuthPairingCreate>(
                minicode_protocol::auth::PairingCreateParams {
                    base: Some(format!("http://127.0.0.1:{}", self.port)),
                    tailscale: None,
                },
            )
            .await
            .unwrap()
    }

    pub(super) async fn pair(&self) -> minicode_protocol::auth::PairResponse {
        self.pair_kind("mobile").await
    }

    pub(super) async fn pair_kind(&self, kind: &str) -> minicode_protocol::auth::PairResponse {
        let code = self.code().await;
        let answer = http(
            self.port,
            "POST",
            "/auth/pair",
            &[("Content-Type", "application/json")],
            &json!({"code":code.code,"device":{"name":"phone","kind":kind,"app":"minicode"}})
                .to_string(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        serde_json::from_value(answer.body).unwrap()
    }

    async fn pair_web(&self, origin: &str) -> HttpAnswer {
        let code = self.code().await;
        let answer = http(
            self.port,
            "POST",
            "/auth/pair",
            &[("Content-Type", "application/json"), ("Origin", origin)],
            &json!({"code":code.code,"device":{"name":"browser","kind":"web","app":"minicode"}})
                .to_string(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        answer
    }

    pub(super) async fn finish(self) {
        drop(self.admin);
        self.stop.cancel();
        self.task.await.unwrap().unwrap();
        self.store.close().await.unwrap();
    }
}

fn device_cookie(answer: &HttpAnswer) -> &str {
    answer.headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
}

pub(crate) async fn pair_for(
    daemon: &crate::support::daemon::Daemon,
    key: &str,
    app: &str,
) -> minicode_protocol::auth::PairResponse {
    let created = daemon_code(daemon).await;
    let device = json!({"name": "phone", "kind": "mobile", "key": key, "app": app});
    let body = json!({"code": created.code, "device": device}).to_string();
    let answer = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_value(answer.body).unwrap()
}

async fn upgrade(port: u16, path: &str, origin: Option<&str>, protocols: &str) -> StatusCode {
    let mut request = format!("ws://127.0.0.1:{port}{path}")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    if let Some(origin) = origin {
        headers.insert("Origin", HeaderValue::from_str(origin).unwrap());
    }
    headers.insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(protocols).unwrap(),
    );
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((_, response)) => {
            assert_eq!(
                response.headers().get("Sec-WebSocket-Protocol").unwrap(),
                "minicode.1"
            );
            response.status()
        }
        Err(Error::Http(response)) => {
            if response.status() == StatusCode::NOT_FOUND {
                return response.status();
            }
            assert_eq!(
                response.headers().get("connection").unwrap(),
                "close",
                "{response:?}"
            );
            assert!(
                response.body().as_ref().is_none_or(Vec::is_empty),
                "{response:?}"
            );
            response.status()
        }
        Err(other) => panic!("upgrade failed: {other}"),
    }
}

fn offer(ticket: &str) -> String {
    format!("minicode.1, ticket.{ticket}")
}

async fn mint(server: &Server, check: &SchemaCheck, id: &str) -> WebviewTicket {
    let client = server.client(id, check).await;
    let value = client
        .request(minicode_client::RawRequest {
            method: "auth.ticket".to_owned(),
            params: json!({}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    assert_payload(SchemaRef::MethodResult("auth.ticket"), &value);
    serde_json::from_value(value).unwrap()
}

pub(super) struct HttpAnswer {
    pub(super) status: StatusCode,
    pub(super) headers: axum::http::HeaderMap,
    pub(super) body: serde_json::Value,
}

pub(super) async fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> HttpAnswer {
    use http_body_util::{BodyExt, Full};
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream))
            .await
            .unwrap();
    let serving = tokio::spawn(connection);
    let mut request = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header("Host", "127.0.0.1");
    for (name, value) in headers {
        request.headers_mut().unwrap().insert(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    let response = sender
        .send_request(
            request
                .body(Full::new(bytes::Bytes::copy_from_slice(body.as_bytes())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    drop(sender);
    serving.await.unwrap().unwrap();
    HttpAnswer {
        status,
        headers,
        body,
    }
}

async fn daemon_code(
    daemon: &crate::support::daemon::Daemon,
) -> minicode_protocol::auth::PairingCreated {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    daemon
        .connect()
        .await
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: Some(format!("http://127.0.0.1:{}", daemon.endpoint().port)),
            tailscale: None,
        })
        .await
        .unwrap()
}

pub(crate) async fn daemon_pair(
    daemon: &crate::support::daemon::Daemon,
) -> minicode_protocol::auth::PairResponse {
    let created = daemon_code(daemon).await;
    let body =
        json!({"code": created.code, "device": {"name": "phone", "kind": "mobile", "app": "minicode"}}).to_string();
    let answer = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_value(answer.body).unwrap()
}

pub(crate) async fn token_ticket(port: u16, token: &str) -> WebviewTicket {
    let authorization = format!("Bearer {token}");
    let answer = http(
        port,
        "POST",
        "/auth/ticket",
        &[("Authorization", &authorization)],
        "",
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_value(answer.body).unwrap()
}

pub(crate) async fn device_raw(port: u16, ticket: &str, origin: Option<&str>) -> super::Raw {
    let mut request = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&offer(ticket)).unwrap(),
    );
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(origin).unwrap());
    }
    let stream: Box<dyn super::Io> = Box::new(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap(),
    );
    let (ws, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    super::Raw {
        ws,
        parts: minicode_protocol::parts::Reassembler::new(),
    }
}

pub(crate) async fn paired_web(daemon: &crate::support::daemon::Daemon, id: &str) -> super::Raw {
    let port = daemon.endpoint().port;
    let created = daemon_code(daemon).await;
    let paired = http(
        port,
        "POST",
        "/auth/pair",
        &[
            ("Content-Type", "application/json"),
            ("Origin", &format!("http://127.0.0.1:{port}")),
        ],
        &json!({"code":created.code,"device":{"name":"browser","kind":"web","app":"minicode"}})
            .to_string(),
    )
    .await;
    assert_eq!(paired.status, StatusCode::OK, "{}", paired.body);
    let token = device_cookie(&paired).split_once('=').unwrap().1;
    let ticket = token_ticket(port, token).await;
    let mut raw = device_raw(port, &ticket.ticket, None).await;
    raw.hello(id).await;
    raw
}

pub(crate) async fn paired_mobile(daemon: &crate::support::daemon::Daemon, id: &str) -> super::Raw {
    use minicode_protocol::{ClientFrame, ClientKind, ServerFrame};
    let paired = daemon_pair(daemon).await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    let ClientFrame::Hello(mut hello) = super::hello(id) else {
        panic!("hello");
    };
    hello.client.kind = ClientKind::Mobile;
    raw.send(&ClientFrame::Hello(hello)).await;
    assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    raw
}

async fn pair_keyed(port: u16, code: &str, name: &str, key: Option<&str>) -> HttpAnswer {
    let mut device = json!({"name": name, "kind": "mobile", "app": "minicode"});
    if let Some(key) = key {
        device["key"] = json!(key);
    }
    http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code": code, "device": device}).to_string(),
    )
    .await
}

const PHONE_KEY: &str = "phone-key-0123456789AB";

fn history(
    device: &minicode_protocol::auth::DeviceView,
) -> Vec<(&'static str, Option<&'static str>)> {
    device
        .history
        .iter()
        .map(|event| {
            (
                event.event.as_str(),
                event.actor.map(|actor| actor.as_str()),
            )
        })
        .collect()
}

pub(super) async fn hello_as(
    port: u16,
    token: &str,
    id: &str,
    device: serde_json::Value,
) -> super::Raw {
    let ticket = token_ticket(port, token).await;
    let mut raw = device_raw(port, &ticket.ticket, None).await;
    raw.send_text(
        &json!({"t": "hello", "protocol": minicode_protocol::PROTOCOL_GENERATION,
            "client": {"id": id, "kind": "mobile", "name": "phone", "app": "minicode", "device": device}})
        .to_string(),
    )
    .await;
    raw
}

pub(super) async fn welcome_device(
    raw: &mut super::Raw,
) -> Option<minicode_protocol::auth::DeviceIdentity> {
    match raw.frame().await {
        minicode_protocol::ServerFrame::Welcome(welcome) => welcome.device,
        other => panic!("expected welcome, got {other:?}"),
    }
}
