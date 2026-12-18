use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;

use minicode_client::Endpoint;
use minicode_platform::fs::ensure_private_dir;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
use minicode_protocol::backend::{BackendStop, BackendStopParams};
use minicode_protocol::{AppId, ClientKind};
use sha2::{Digest, Sha256};

use super::{assert_exit, stderr};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

fn modes(dir: &Path, found: &mut Vec<(String, u32, bool)>, links: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            links.push(path.display().to_string());
            continue;
        }
        let is_dir = meta.is_dir();
        found.push((path.display().to_string(), meta.mode() & 0o777, is_dir));
        if is_dir {
            modes(&path, found, links);
        }
    }
}

#[test]
fn every_folder_is_0700_and_every_file_0600() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    for file in [
        "server/endpoint.json",
        "server/lock",
        "server/host.sock",
        "logs/host.log",
        "db/host.db",
    ] {
        assert!(daemon.data(file).exists(), "{file} is missing");
    }
    let (mut found, mut links) = (Vec::new(), Vec::new());
    modes(&daemon.data_dir(), &mut found, &mut links);
    let cli = daemon.data("agent-cli/minicode-cli");
    assert_eq!(links, [cli.display().to_string()]);
    assert_eq!(
        std::fs::read_link(&cli).unwrap(),
        Path::new(crate::support::HOST)
    );
    for (path, mode, is_dir) in &found {
        let expected = if *is_dir { 0o700 } else { 0o600 };
        assert_eq!(*mode, expected, "{path} has mode {mode:o}");
    }
    let root = std::fs::metadata(daemon.data_dir()).unwrap().mode() & 0o777;
    assert_eq!(root, 0o700);
    daemon.stop();
}

#[test]
fn a_symlinked_db_folder_is_refused() {
    let daemon = Daemon::new(DaemonOptions::default());
    let elsewhere = daemon.sandbox().root().join("elsewhere");
    ensure_private_dir(&elsewhere).unwrap();
    ensure_private_dir(&daemon.data_dir()).unwrap();
    symlink(&elsewhere, daemon.data("db")).unwrap();

    let refused = daemon.cli(&["serve"]);
    assert_exit(&refused, 78);
    assert!(
        stderr(&refused).contains("is a symbolic link"),
        "{}",
        stderr(&refused)
    );
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
}

#[tokio::test]
async fn no_ticket_reaches_the_log() {
    const URL_SECRET: &str = "URLSECRET-4f2a";
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_LOG".to_owned(), "trace".to_owned())],
    });
    let socket = daemon.connect().await;
    let redeemed = socket
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket;
    let unused = socket
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket;
    let refused = socket
        .call::<minicode_protocol::auth::AuthPairingCreate>(
            minicode_protocol::auth::PairingCreateParams {
                base: Some(format!(
                    "https://owner:{URL_SECRET}@host.example/?token={URL_SECRET}"
                )),
                tailscale: None,
            },
        )
        .await;
    assert!(refused.is_err());
    let webview = TestClient::connect(
        Endpoint::Webview {
            port: daemon.endpoint().port,
            admission: minicode_client::Admission::Ticket(redeemed.clone()),
            origin: "tauri://localhost".to_owned(),
        },
        minicode_client::ClientOptions {
            id: "privacy-webview".to_owned(),
            kind: ClientKind::Desktop,
            name: "privacy test".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap();
    socket
        .call::<BackendStop>(BackendStopParams {})
        .await
        .unwrap();
    drop((socket, webview));
    let daemon = tokio::task::spawn_blocking(move || {
        let mut daemon = daemon;
        assert!(daemon.wait_exited().success());
        daemon
    })
    .await
    .unwrap();

    let mut log = String::new();
    for entry in std::fs::read_dir(daemon.data("logs")).unwrap() {
        log.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    let records = crate::support::logs::parse(&log);
    assert!(
        !crate::support::logs::of(&records, "connection.opened").is_empty()
            && !crate::support::logs::of(&records, "request.failed").is_empty()
            && !crate::support::logs::of(&records, "auth.ticket.completed").is_empty(),
        "the log isn't verbose:\n{log}"
    );
    assert!(!log.contains(URL_SECRET), "a URL secret reached the log");
    for ticket in [&redeemed, &unused] {
        let forms = [
            ticket.clone(),
            hex::encode(Sha256::digest(ticket.as_bytes())),
            hex::encode(ticket.as_bytes()),
        ];
        for form in forms {
            assert!(!log.contains(&form), "host.log holds {form}");
        }
    }
}
