use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_client::{Admission, ClientOptions, Endpoint};
use minicode_host::transport::lan::{
    LanConfig, LanListener, LanNetwork, SYNTHETIC_LAN_FILE, SyntheticLan,
};
use minicode_kernel::error::ErrorCode;
use minicode_platform::lan::LanInterface;
use minicode_protocol::auth::{
    AuthDevicesRevoke, AuthTicket, AuthTicketParams, DeviceRevokeParams,
};
use minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
};
use minicode_protocol::{AppId, ByeReason, ClientKind, LanRoute, Method, Welcome};
use minicode_runtime::TopicItem;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, watch};
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, StatusCode};

use super::auth::{AuthHost, daemon_pair, token_ticket};
use super::{Io, Raw, WAIT, req};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::logs::Captured;
use crate::support::sandbox::Sandbox;
use crate::support::server_error;

const PEER: &str = "192.168.50.20";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn home() -> Value {
    json!({
        "interfaces": [{"name": "en0", "address": "192.168.50.10", "prefix": 24}],
        "peer": PEER,
    })
}

fn allowed(on: bool) -> TopicItem {
    TopicItem {
        data: json!({"settings": {"connections.allowLocal": on}}).into(),
        cursor: String::new(),
    }
}

struct LanHost {
    host: AuthHost,
    logs: Captured,
    folder: PathBuf,
    settings: watch::Sender<TopicItem>,
}

impl LanHost {
    async fn start(network: Value, on: bool) -> LanHost {
        LanHost::start_on(network, on, |synthetic| Arc::new(synthetic)).await
    }

    async fn start_on(
        network: Value,
        on: bool,
        wrap: impl FnOnce(SyntheticLan) -> Arc<dyn LanNetwork>,
    ) -> LanHost {
        let logs = Captured::install();
        let sandbox = Sandbox::new();
        let folder = sandbox.root().to_owned();
        std::fs::write(folder.join(SYNTHETIC_LAN_FILE), network.to_string()).unwrap();
        let (settings, watched) = watch::channel(allowed(on));
        let config = LanConfig {
            settings: watched,
            network: wrap(SyntheticLan::in_folder(folder.clone())),
            identity: folder.join("lan-identity.json"),
            recheck: Duration::from_millis(20),
        };
        LanHost {
            host: AuthHost::launch(sandbox, Some(config)).await,
            logs,
            folder,
            settings,
        }
    }

    fn allow(&self, on: bool) {
        self.settings.send_replace(allowed(on));
    }

    fn set_network(&self, network: &Value) {
        let staged = self.folder.join("lan.staged");
        std::fs::write(&staged, network.to_string()).unwrap();
        std::fs::rename(staged, self.folder.join(SYNTHETIC_LAN_FILE)).unwrap();
    }

    async fn listening(&self, interface: &str) -> u16 {
        let record = self
            .logs
            .wait_for("lan.listening", |record| record["interface"] == interface)
            .await;
        u16::try_from(record["port"].as_u64().unwrap()).unwrap()
    }

    async fn advertised(&self, token: &str) -> Option<Box<LanRoute>> {
        self.welcomed(token).await.lan
    }

    async fn consent(&self, token: &str) -> (bool, bool) {
        let welcome = self.welcomed(token).await;
        assert!(welcome.capabilities.is_sorted(), "{welcome:?}");
        (names_consent(&welcome), welcome.lan.is_some())
    }

    async fn welcomed(&self, token: &str) -> Welcome {
        let stream = TcpStream::connect(("127.0.0.1", self.host.port))
            .await
            .unwrap();
        let mut raw = upgrade(Box::new(stream), &token_headers(&bearer(token)))
            .await
            .unwrap();
        raw.hello("loopback-phone").await
    }
}

fn names_consent(welcome: &Welcome) -> bool {
    welcome
        .capabilities
        .iter()
        .any(|name| name == "lan-enabled-v1")
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

fn token_headers(authorization: &str) -> [(&str, &str); 2] {
    [
        ("Sec-WebSocket-Protocol", "minicode.1"),
        ("Authorization", authorization),
    ]
}

async fn upgrade(stream: Box<dyn Io>, headers: &[(&str, &str)]) -> Result<Raw, StatusCode> {
    let mut request = "ws://localhost/ws".into_client_request().unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((ws, _)) => Ok(Raw {
            ws,
            parts: minicode_protocol::parts::Reassembler::new(),
        }),
        Err(Error::Http(response)) => Err(response.status()),
        Err(other) => panic!("upgrade failed: {other}"),
    }
}

#[derive(Debug, Default)]
struct Seen(Mutex<Option<String>>);

impl ServerCertVerifier for Seen {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().unwrap() = Some(hex::encode(Sha256::digest(leaf)));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, signed, &algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, signed, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn tls(port: u16) -> std::io::Result<(Box<dyn Io>, String)> {
    let seen = Arc::new(Seen::default());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(seen.clone())
        .with_no_client_auth();
    let stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let name = ServerName::from("192.168.50.10".parse::<IpAddr>().unwrap());
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await?;
    let pin = seen.0.lock().unwrap().clone().unwrap();
    Ok((Box::new(stream), pin))
}

async fn session(port: u16, token: &str, id: &str) -> Raw {
    let (stream, _) = tls(port).await.unwrap();
    let mut raw = upgrade(stream, &token_headers(&bearer(token)))
        .await
        .unwrap();
    raw.hello(id).await;
    raw
}

async fn answers(raw: &mut Raw, id: u64) {
    raw.send(&req(id, "backend.ping", json!({}), None)).await;
    raw.res(id).await.0.unwrap();
}

async fn ends_silently(mut stream: impl Io) {
    let mut byte = [0];
    let read = tokio::time::timeout(WAIT, stream.read(&mut byte))
        .await
        .expect("the stream stayed open");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
}

#[tokio::test]
async fn a_paired_phone_learns_the_route_and_speaks_over_its_pinned_tls() {
    let mut network = home();
    network["hostName"] = json!("studio-mac.local");
    let lan = LanHost::start(network, true).await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let desktop = lan.host.pair_kind("desktop").await;
    let route = lan.advertised(&phone.device_token).await.unwrap();
    assert_eq!(
        (route.host.as_str(), route.port),
        ("studio-mac.local", port)
    );
    assert_eq!(lan.advertised(&desktop.device_token).await, None);
    assert_eq!(lan.host.admin.welcome().lan, None);

    let (stream, pin) = tls(port).await.unwrap();
    assert_eq!(pin, route.cert_sha256);
    let mut raw = upgrade(stream, &token_headers(&bearer(&phone.device_token)))
        .await
        .unwrap();
    let welcome = raw.hello("phone").await;
    assert_eq!(
        welcome.environment_id,
        lan.host.admin.welcome().environment_id
    );
    assert_eq!(welcome.lan, Some(route));
    answers(&mut raw, 1).await;
    let connection = welcome.connection_id.unwrap();
    let opened = lan
        .logs
        .wait_for("connection.opened", |record| {
            record["connection_id"] == connection.as_str()
        })
        .await;
    assert_eq!(
        (&opened["via"], &opened["device_id"]),
        (&json!("lan"), &json!(phone.device_id.as_str()))
    );
    drop(raw);
    lan.host.finish().await;
}

#[tokio::test]
async fn the_listener_takes_only_a_paired_mobile_token_on_its_one_path() {
    let lan = LanHost::start(home(), true).await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let desktop = lan.host.pair_kind("desktop").await;
    let bound = token_ticket(lan.host.port, &phone.device_token)
        .await
        .ticket;
    let local = lan
        .host
        .admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket;
    let bound = format!("minicode.1, ticket.{bound}");
    let local = format!("minicode.1, ticket.{local}");
    let paired = bearer(&phone.device_token);
    let unpaired = bearer("UNPAIREDTOKEN-synthetic");
    let other_kind = bearer(&desktop.device_token);
    let cookie = format!("minicode-device={}", phone.device_token);
    let protocol = ("Sec-WebSocket-Protocol", "minicode.1");
    let refusals = [
        (vec![protocol], 401, "token_missing"),
        (
            vec![protocol, ("Cookie", cookie.as_str())],
            401,
            "token_missing",
        ),
        (
            vec![("Sec-WebSocket-Protocol", bound.as_str())],
            401,
            "token_missing",
        ),
        (
            vec![
                ("Sec-WebSocket-Protocol", local.as_str()),
                ("Origin", "tauri://localhost"),
            ],
            401,
            "token_missing",
        ),
        (token_headers(&unpaired).to_vec(), 401, "token_invalid"),
        (
            vec![("Authorization", paired.as_str())],
            403,
            "subprotocol_missing",
        ),
        (
            vec![
                ("Sec-WebSocket-Protocol", bound.as_str()),
                ("Authorization", paired.as_str()),
            ],
            401,
            "ticket_with_token",
        ),
        (
            token_headers(&other_kind).to_vec(),
            403,
            "device_not_mobile",
        ),
    ];
    for (headers, status, reason) in refusals {
        let (stream, _) = tls(port).await.unwrap();
        assert_eq!(
            upgrade(stream, &headers).await.err(),
            Some(StatusCode::from_u16(status).unwrap()),
            "{headers:?}"
        );
        lan.logs
            .wait_for("connection.refused", |record| {
                record["reason"] == reason && record["via"] == "lan"
            })
            .await;
    }
    for (request, status) in [
        ("POST /auth/pair", "404"),
        ("POST /auth/ticket", "404"),
        ("GET /", "404"),
        ("POST /ws", "405"),
    ] {
        let (mut stream, _) = tls(port).await.unwrap();
        let text = format!(
            "{request} HTTP/1.1\r\nHost: x\r\nAuthorization: {paired}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(text.as_bytes()).await.unwrap();
        let mut answer = vec![0; 12];
        stream.read_exact(&mut answer).await.unwrap();
        assert_eq!(
            String::from_utf8(answer).unwrap(),
            format!("HTTP/1.1 {status}"),
            "{request}"
        );
    }
    let mut plain = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    plain
        .write_all(b"GET /ws HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(WAIT, plain.read_to_end(&mut answer))
        .await
        .expect("plain HTTP stayed open");
    assert!(!answer.starts_with(b"HTTP"), "{answer:?}");
    lan.host.finish().await;
}

#[tokio::test]
async fn a_peer_from_another_network_is_dropped_before_tls() {
    let mut network = home();
    network["peer"] = json!("203.0.113.9");
    let lan = LanHost::start(network, true).await;
    let port = lan.listening("en0").await;
    ends_silently(TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await;
    lan.logs
        .wait_for("listener.peer_refused", |record| {
            record["error_kind"] == "other_network"
        })
        .await;
    lan.host.finish().await;
}

#[tokio::test]
async fn turning_it_off_ends_every_local_connection_and_keeps_the_others() {
    let lan = LanHost::start(home(), true).await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let token = phone.device_token.as_str();
    let loopback = TcpStream::connect(("127.0.0.1", lan.host.port))
        .await
        .unwrap();
    let mut saved = upgrade(Box::new(loopback), &token_headers(&bearer(token)))
        .await
        .unwrap();
    saved.hello("saved-path").await;
    let mut attached = session(port, token, "attached").await;
    let (stream, _) = tls(port).await.unwrap();
    let mut silent = upgrade(stream, &token_headers(&bearer(token)))
        .await
        .unwrap();
    let (secured, _) = tls(port).await.unwrap();
    let handshaking = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

    lan.allow(false);
    for raw in [&mut attached, &mut silent] {
        let (reason, _, code) = raw.bye().await;
        assert_eq!((reason, code), (ByeReason::Shutdown, Some(1001)));
    }
    ends_silently(secured).await;
    ends_silently(handshaking).await;
    lan.logs
        .wait_for("lan.closed", |record| record["reason"] == "off")
        .await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    answers(&mut saved, 1).await;
    assert_eq!(lan.advertised(token).await, None);
    drop(saved);
    lan.host.finish().await;
}

#[tokio::test]
async fn quick_toggles_leave_the_last_choice_in_force() {
    let lan = LanHost::start(home(), false).await;
    let phone = lan.host.pair().await;
    for _ in 0..20 {
        lan.allow(true);
        tokio::task::yield_now().await;
        lan.allow(false);
        tokio::task::yield_now().await;
    }
    lan.allow(true);
    let route = loop {
        if let Some(route) = lan.advertised(&phone.device_token).await {
            break route;
        }
    };
    let mut raw = session(route.port, &phone.device_token, "last").await;
    lan.allow(false);
    assert_eq!(raw.bye().await.0, ByeReason::Shutdown);
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    lan.host.finish().await;
    assert_eq!(
        lan.logs.of("lan.listening").len(),
        lan.logs.of("lan.closed").len()
    );
    for record in lan.logs.of("lan.listening") {
        let port = u16::try_from(record["port"].as_u64().unwrap()).unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }
}

#[tokio::test]
async fn a_lost_interface_ends_only_its_own_sessions() {
    let mut network = home();
    let wired = json!({"name": "en7", "address": "192.168.50.11", "prefix": 24});
    network["interfaces"]
        .as_array_mut()
        .unwrap()
        .push(wired.clone());
    let lan = LanHost::start(network.clone(), true).await;
    let wifi_port = lan.listening("en0").await;
    let wired_port = lan.listening("en7").await;
    let phone = lan.host.pair().await;
    let mut over_wifi = session(wifi_port, &phone.device_token, "over-wifi").await;
    let mut over_wire = session(wired_port, &phone.device_token, "over-wire").await;
    network["interfaces"] = json!([wired]);
    lan.set_network(&network);
    assert_eq!(over_wifi.bye().await.0, ByeReason::Shutdown);
    answers(&mut over_wire, 1).await;
    let route = lan.advertised(&phone.device_token).await.unwrap();
    assert_eq!(
        (route.host.as_str(), route.port),
        ("192.168.50.11", wired_port)
    );
    network["interfaces"] = json!([]);
    lan.set_network(&network);
    assert_eq!(over_wire.bye().await.0, ByeReason::Shutdown);
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    lan.host.finish().await;
}

#[tokio::test]
async fn unreadable_interfaces_end_the_sessions_and_the_route_until_they_read_again() {
    let lan = LanHost::start(home(), true).await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let mut raw = session(port, &phone.device_token, "phone").await;
    lan.set_network(&json!("unreadable"));
    assert_eq!(raw.bye().await.0, ByeReason::Shutdown);
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    lan.logs
        .wait_for("lan.failed", |record| record["stage"] == "interfaces")
        .await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    lan.set_network(&home());
    let again = lan
        .logs
        .wait_for("lan.listening", |record| record["port"] != port)
        .await;
    let again = u16::try_from(again["port"].as_u64().unwrap()).unwrap();
    answers(&mut session(again, &phone.device_token, "again").await, 1).await;
    lan.host.finish().await;
}

struct Stuck {
    synthetic: SyntheticLan,
    reached: Arc<Notify>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

#[async_trait::async_trait]
impl LanNetwork for Stuck {
    fn interfaces(&self) -> std::io::Result<Vec<LanInterface>> {
        if self.synthetic.host_name().as_deref() == Some("stuck.local") {
            self.reached.notify_one();
            let _ = self.release.lock().unwrap().recv_timeout(WAIT);
        }
        self.synthetic.interfaces()
    }

    fn host_name(&self) -> Option<String> {
        self.synthetic.host_name()
    }

    async fn bind(
        &self,
        interface: &LanInterface,
        port: u16,
    ) -> std::io::Result<Box<dyn LanListener>> {
        if interface.name == "en7" {
            self.reached.notify_one();
            std::future::pending::<()>().await;
        }
        self.synthetic.bind(interface, port).await
    }
}

async fn off_while_stuck(network: Value) {
    let reached = Arc::new(Notify::new());
    let signal = Arc::clone(&reached);
    let (release, held) = std::sync::mpsc::channel();
    let lan = LanHost::start_on(home(), true, |synthetic| {
        Arc::new(Stuck {
            synthetic,
            reached: signal,
            release: Mutex::new(held),
        })
    })
    .await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let mut raw = session(port, &phone.device_token, "phone").await;
    lan.set_network(&network);
    reached.notified().await;
    lan.allow(false);
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    assert_eq!(raw.bye().await.0, ByeReason::Shutdown);
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    lan.host.finish().await;
    assert_eq!(lan.logs.of("lan.listening").len(), 1);
    drop(release);
}

#[tokio::test]
async fn turning_it_off_does_not_wait_for_a_stuck_bind() {
    let mut network = home();
    let wired = json!({"name": "en7", "address": "192.168.50.11", "prefix": 24});
    network["interfaces"].as_array_mut().unwrap().push(wired);
    off_while_stuck(network).await;
}

#[tokio::test]
async fn turning_it_off_does_not_wait_for_a_stuck_interface_read() {
    let mut network = home();
    network["hostName"] = json!("stuck.local");
    off_while_stuck(network).await;
}

#[tokio::test]
async fn a_paired_phone_is_told_of_the_consent_while_no_route_is_served() {
    const OFF: (bool, bool) = (false, false);
    const WITHOUT_ROUTE: (bool, bool) = (true, false);
    const WITH_ROUTE: (bool, bool) = (true, true);
    let lan = LanHost::start(home(), false).await;
    let phone = lan.host.pair().await;
    let desktop = lan.host.pair_kind("desktop").await;
    let token = phone.device_token.as_str();
    assert_eq!(lan.consent(token).await, OFF);

    lan.allow(true);
    let port = lan.listening("en0").await;
    assert_eq!(lan.consent(token).await, WITH_ROUTE);
    assert_eq!(lan.consent(&desktop.device_token).await, OFF);
    let local = lan
        .host
        .admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket;
    let stream = TcpStream::connect(("127.0.0.1", lan.host.port))
        .await
        .unwrap();
    let offer = format!("minicode.1, ticket.{local}");
    let headers = [
        ("Sec-WebSocket-Protocol", offer.as_str()),
        ("Origin", "tauri://localhost"),
    ];
    let mut unpaired = upgrade(Box::new(stream), &headers).await.unwrap();
    assert!(!names_consent(&unpaired.hello("local-desktop").await));

    let mut network = home();
    network["interfaces"] = json!([]);
    lan.set_network(&network);
    lan.logs
        .wait_for("lan.closed", |record| record["reason"] == "interface_gone")
        .await;
    assert_eq!(lan.consent(token).await, WITHOUT_ROUTE);

    let mut network = home();
    network["refuseBind"] = json!(true);
    lan.set_network(&network);
    lan.logs
        .wait_for("lan.failed", |record| record["stage"] == "bind")
        .await;
    assert_eq!(lan.consent(token).await, WITHOUT_ROUTE);
    lan.allow(false);
    assert_eq!(lan.consent(token).await, OFF);

    lan.set_network(&home());
    lan.allow(true);
    lan.logs
        .wait_for("lan.listening", |record| record["port"] != port)
        .await;
    assert_eq!(lan.consent(token).await, WITH_ROUTE);
    lan.allow(false);
    assert_eq!(lan.consent(token).await, OFF);
    assert_eq!(lan.consent(&desktop.device_token).await, OFF);
    drop(unpaired);
    lan.host.finish().await;
}

#[tokio::test]
async fn a_refused_bind_advertises_nothing_and_is_tried_again() {
    let mut network = home();
    network["refuseBind"] = json!(true);
    let lan = LanHost::start(network, true).await;
    let phone = lan.host.pair().await;
    lan.logs
        .wait_for("lan.failed", |record| {
            record["stage"] == "bind"
                && record["interface"] == "en0"
                && record["error_kind"] == "AddrInUse"
        })
        .await;
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    lan.set_network(&home());
    let port = lan.listening("en0").await;
    answers(&mut session(port, &phone.device_token, "phone").await, 1).await;
    assert_eq!(lan.logs.of("lan.failed").len(), 1);
    lan.host.finish().await;
}

#[tokio::test]
async fn revoking_a_phone_ends_its_local_session_and_refuses_its_token() {
    let lan = LanHost::start(home(), true).await;
    let port = lan.listening("en0").await;
    let phone = lan.host.pair().await;
    let other = lan.host.pair().await;
    let mut raw = session(port, &phone.device_token, "revoked").await;
    let mut kept = session(port, &other.device_token, "kept").await;
    lan.host
        .admin
        .call::<AuthDevicesRevoke>(DeviceRevokeParams {
            device_id: phone.device_id.clone(),
        })
        .await
        .unwrap();
    let (reason, _, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::Revoked, Some(4401)));
    let (stream, _) = tls(port).await.unwrap();
    assert_eq!(
        upgrade(stream, &token_headers(&bearer(&phone.device_token)))
            .await
            .err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    answers(&mut kept, 1).await;
    drop(kept);
    lan.host.finish().await;
}

#[tokio::test]
async fn an_expired_or_damaged_certificate_is_replaced_and_an_exposed_one_is_refused() {
    let lan = LanHost::start(home(), true).await;
    let first = lan.listening("en0").await;
    let file = lan.folder.join("lan-identity.json");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let (_, old) = tls(first).await.unwrap();

    lan.host.clock.set_ms(1000 + 366 * DAY_MS);
    let phone = lan.host.pair().await;
    lan.logs
        .wait_for("lan.closed", |record| {
            record["reason"] == "identity_expired"
        })
        .await;
    let renewed = loop {
        if let Some(route) = lan.advertised(&phone.device_token).await {
            break route;
        }
    };
    assert_ne!(renewed.cert_sha256, old);
    assert_eq!(tls(renewed.port).await.unwrap().1, renewed.cert_sha256);

    std::fs::write(&file, b"{\"certificate\":\"not base64\"").unwrap();
    lan.host.clock.set_ms(1000 + 2 * 366 * DAY_MS);
    lan.logs
        .wait_for("lan.identity_replaced", |record| {
            record["error_kind"] == "identity_decode"
        })
        .await;
    lan.logs
        .wait_for("lan.listening", |record| {
            record["port"] != first && record["port"] != renewed.port
        })
        .await;

    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    lan.host.clock.set_ms(1000 + 3 * 366 * DAY_MS);
    lan.logs
        .wait_for("lan.failed", |record| {
            record["stage"] == "identity" && record["error_kind"] == "identity_not_private"
        })
        .await;
    let phone = lan.host.pair().await;
    assert_eq!(lan.advertised(&phone.device_token).await, None);
    lan.host.finish().await;
}

async fn allow_locally(client: &TestClient, on: bool) -> Result<(), minicode_client::CallError> {
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::ConnectionsAllowLocal,
            value: json!(on),
        })
        .await
        .map(drop)
}

async fn ticketed(daemon: &Daemon, admission: Admission, kind: ClientKind, id: &str) -> TestClient {
    TestClient::connect(
        Endpoint::Webview {
            port: daemon.endpoint().port,
            admission,
            origin: "tauri://localhost".to_owned(),
        },
        ClientOptions {
            kind,
            app: Some(AppId::MINICODE),
            ..super::options(id, Vec::new(), &Default::default())
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn only_this_machines_desktop_turns_it_on_and_a_restart_keeps_the_choice_and_certificate() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    std::fs::write(
        daemon.sandbox().root().join(SYNTHETIC_LAN_FILE),
        home().to_string(),
    )
    .unwrap();
    daemon.launch();
    let phone = daemon_pair(&daemon).await;
    let paired = Admission::DeviceToken(phone.device_token.clone());
    let refused = [
        daemon
            .connect_as(ClientKind::Cli, AppId::MINICODE, Vec::new())
            .await,
        daemon
            .connect_as(ClientKind::Bridge, AppId::MINICODE, Vec::new())
            .await,
        daemon
            .connect_as(ClientKind::Mobile, AppId::MINICODE, Vec::new())
            .await,
        ticketed(&daemon, paired, ClientKind::Desktop, "paired").await,
    ];
    for client in &refused {
        let error = server_error(allow_locally(client, true).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Forbidden, Some("local_desktop_only"))
        );
    }
    let ticket = refused[0]
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket;
    let desktop = ticketed(
        &daemon,
        Admission::Ticket(ticket),
        ClientKind::Desktop,
        "desktop",
    )
    .await;
    let value = desktop
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::ConnectionsAllowLocal],
        })
        .await
        .unwrap()
        .values;
    assert_eq!(value, [SettingChange::ConnectionsAllowLocal(false)]);
    if minicode_platform::host_os() == minicode_platform::HostOs::Linux {
        let error = server_error(allow_locally(&desktop, true).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Unsupported, Some("macos_required"))
        );
        return;
    }
    allow_locally(&desktop, true).await.unwrap();
    let first = learned(&daemon, &phone.device_token).await;
    drop((desktop, refused));

    daemon.stop();
    assert!(TcpStream::connect(("127.0.0.1", first.port)).await.is_err());
    daemon.restart();
    let second = learned(&daemon, &phone.device_token).await;
    assert_eq!(second.cert_sha256, first.cert_sha256);
    let mut raw = session(second.port, &phone.device_token, "after-restart").await;
    raw.send(&req(1, SettingsGet::NAME, json!({"keys": []}), None))
        .await;
    raw.res(1).await.0.unwrap();
}

async fn learned(daemon: &Daemon, token: &str) -> LanRoute {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let stream = TcpStream::connect(("127.0.0.1", daemon.endpoint().port))
            .await
            .unwrap();
        let mut raw = upgrade(Box::new(stream), &token_headers(&bearer(token)))
            .await
            .unwrap();
        if let Some(route) = raw.hello("learning").await.lan {
            return *route;
        }
        assert!(std::time::Instant::now() < deadline, "no route advertised");
    }
}
