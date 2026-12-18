mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore, SecretStore};
use minicode_connection::peers::{PeerIdentity, PeerPorts, Peers};
use support::options;
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(10);

struct PairingServer {
    port: u16,
    hits: Arc<AtomicUsize>,
}

fn answer(path: &str, environment: &str) -> (u16, String) {
    match path {
        "/auth/pair" => (
            200,
            format!(
                r#"{{"deviceId":"device-1","deviceToken":"synthetic-token","environmentId":"{environment}","hostName":"studio","name":"Studio"}}"#
            ),
        ),
        "/auth/ticket" => (200, r#"{"ticket":"synthetic-ticket"}"#.into()),
        _ => (404, r#"{"reason":"not_found","message":"no route"}"#.into()),
    }
}

fn pairing_server() -> PairingServer {
    pairing_server_reporting("env-studio")
}

fn pairing_server_reporting(environment: &'static str) -> PairingServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().expect("its address").port();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().expect("a reader"));
            let mut first = String::new();
            if reader.read_line(&mut first).is_err() {
                continue;
            }
            let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            if path.starts_with("/auth/") {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            let (status, json) = answer(&path, environment);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                json.len()
            );
        }
    });
    PairingServer { port, hits }
}

fn identity() -> PeerIdentity {
    PeerIdentity {
        name: "Mini".into(),
        icon: None,
        updated_at: 0,
    }
}

fn until(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(started.elapsed() < WAIT, "timed out");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn peers(
    cx: &mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    root: &TempDir,
) -> (Entity<Peers>, Entity<Machines>) {
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    let ports = PeerPorts {
        store: PeerStore::new(
            root.path().join("peers.json"),
            Box::new(MemorySecrets::default()),
        ),
        key: DeviceKey::new(root.path().join("device-key")),
        app: "minibot",
    };
    let handle = runtime.handle().clone();
    let watched = machines.clone();
    let peers = cx.new(|cx| Peers::new(ports, watched, handle, cx));
    (peers, machines)
}

#[gpui::test]
async fn pairing_a_link_saves_the_machine_and_connects_to_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let root = tempfile::tempdir().expect("a temp root");
    let server = pairing_server();
    let (peers, machines) = peers(cx, &runtime, &root);
    let link = format!("http://127.0.0.1:{}/pair#code=ABC123", server.port);
    let paired = peers
        .update(cx, |peers, cx| peers.pair(link, identity(), cx))
        .await;
    assert_eq!(paired, Ok(()));
    until(cx, |cx| {
        peers.read_with(cx, |peers, _| !peers.rows.is_empty())
    });
    let peer = peers.read_with(cx, |peers, _| peers.rows[0].clone());
    assert_eq!(peer.name, "Studio");
    assert_eq!(peer.base_url, format!("http://127.0.0.1:{}", server.port));
    assert!(peer.paired());
    let id = MachineId("env-studio".into());
    assert!(
        machines.read_with(cx, |machines, _| machines.status(&id).is_some()),
        "the paired machine has a connection"
    );
    until(cx, |_| server.hits.load(Ordering::SeqCst) >= 2);
    let disconnected = peers
        .update(cx, |peers, cx| peers.disconnect(&id, cx))
        .await;
    assert_eq!(disconnected, Ok(()));
    until(cx, |cx| {
        peers.read_with(cx, |peers, _| {
            peers.rows.first().is_some_and(|peer| !peer.paired())
        })
    });
    assert_eq!(
        peers.read_with(cx, |peers, _| peers.rows[0].state.clone()),
        "disconnected"
    );
    assert!(
        machines.read_with(cx, |machines, _| machines.status(&id).is_none()),
        "a disconnected machine keeps no connection"
    );
}

#[gpui::test]
async fn an_invalid_link_is_refused_before_any_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let root = tempfile::tempdir().expect("a temp root");
    let server = pairing_server();
    let (peers, _) = peers(cx, &runtime, &root);
    let link = format!("http://127.0.0.1:{}/pairing#code=ABC123", server.port);
    let paired = peers
        .update(cx, |peers, cx| peers.pair(link, identity(), cx))
        .await;
    assert_eq!(paired, Err("Enter a valid host pairing link".into()));
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
}

fn own_the_local_service(machines: &Entity<Machines>, cx: &mut TestAppContext) {
    let source = Arc::new(ConnectInfo {
        url: "ws://127.0.0.1:1/ws".into(),
        ticket: "00".into(),
    });
    machines.update(cx, |machines, cx| {
        machines.connect_local_fixture(source, cx)
    });
}

#[gpui::test]
async fn pairing_a_host_with_the_reserved_environment_fails_and_changes_nothing(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let root = tempfile::tempdir().expect("a temp root");
    let server = pairing_server_reporting("local");
    let (peers, machines) = peers(cx, &runtime, &root);
    own_the_local_service(&machines, cx);
    let link = format!("http://127.0.0.1:{}/pair#code=ABC123", server.port);
    let refused = peers
        .update(cx, |peers, cx| peers.pair(link, identity(), cx))
        .await
        .expect_err("the reserved environment is refused");
    assert!(refused.contains("environment ID \"local\""), "{refused}");
    until(cx, |cx| peers.read_with(cx, |peers, _| peers.loaded));
    assert!(peers.read_with(cx, |peers, _| peers.rows.is_empty()));
    assert!(!root.path().join("peers.json").exists());
    assert!(machines.read_with(cx, |machines, _| {
        machines.owns_local_service(&MachineId::local())
    }));
    assert_eq!(
        server.hits.load(Ordering::SeqCst),
        1,
        "no ticket is requested"
    );
}

#[gpui::test]
async fn a_stored_machine_with_the_reserved_environment_is_a_problem_and_never_connects(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let root = tempfile::tempdir().expect("a temp root");
    let path = root.path().join("peers.json");
    let stored = r#"{"version":1,"peers":[
        {"deviceId":"d-1","environmentId":"local","name":"Studio","baseUrl":"https://studio.invalid","state":"paired"},
        {"deviceId":"d-2","environmentId":"env-attic","name":"Attic","baseUrl":"https://attic.invalid","state":"disconnected"}
    ]}"#;
    std::fs::write(&path, stored).expect("a stored peer");
    let secrets = MemorySecrets::default();
    secrets
        .save(&[("d-1".to_owned(), "synthetic-token".to_owned())].into())
        .expect("its token");
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    own_the_local_service(&machines, cx);
    let ports = PeerPorts {
        store: PeerStore::new(path.clone(), Box::new(secrets)),
        key: DeviceKey::new(root.path().join("device-key")),
        app: "minicode",
    };
    let watched = machines.clone();
    let handle = runtime.handle().clone();
    let peers = cx.new(|cx| Peers::new(ports, watched, handle, cx));
    until(cx, |cx| peers.read_with(cx, |peers, _| peers.loaded));
    peers.read_with(cx, |peers, _| {
        assert_eq!(peers.rows.len(), 1);
        assert_eq!(peers.rows[0].name, "Attic");
        assert_eq!(peers.problems.len(), 1);
        for part in ["Studio (studio.invalid)", "environment ID \"local\""] {
            assert!(peers.problems[0].contains(part), "{}", peers.problems[0]);
        }
    });
    assert!(machines.read_with(cx, |machines, _| {
        machines.owns_local_service(&MachineId::local())
    }));
    assert_eq!(
        std::fs::read_to_string(&path).expect("the peer store"),
        stored,
        "the stored machine is kept as it was"
    );
}
