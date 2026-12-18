pub mod accounts;
pub mod client_requests;
pub mod connectivity;
#[cfg(feature = "testing")]
pub mod fake_service;
pub mod identity;
pub mod leases;
pub mod link;
pub mod local;
pub mod local_plugins;
pub mod machines;
pub mod model_catalogs;
pub mod payload;
pub mod peers;
mod recovery;
pub mod terminal_input;
pub mod terminals;
#[cfg(feature = "testing")]
pub mod testing;

use minicode_client::{Admission, Client, ClientOptions, ConnectError, Endpoint};
use minicode_protocol::ByeReason;

pub use minicode_client;
pub use minicode_desktop_service;
pub use minicode_peer_store;
pub use minicode_protocol;

const WEBVIEW_ORIGIN: &str = "tauri://localhost";
const UNIX_SCHEME: &str = "unix://";

pub fn local_socket_url(data_dir: &std::path::Path) -> String {
    format!(
        "{UNIX_SCHEME}{}",
        data_dir.join("server/host.sock").display()
    )
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectFailure {
    #[error(
        "connect_url takes a ticketed ws:// or wss:// endpoint with path /ws, or unix://<socket path>, not {0}"
    )]
    UnsupportedUrl(String),
    #[error("the host refused this client's ticket or device: {0}")]
    Unpaired(String),
    #[error("the host refused this client's origin or subprotocol: {0}")]
    Forbidden(String),
    #[error(transparent)]
    Connect(ConnectError),
}

pub fn loopback_port(url: &str) -> Result<u16, ConnectFailure> {
    url.strip_prefix("ws://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/ws"))
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| ConnectFailure::UnsupportedUrl(url.to_owned()))
}

fn upgrade_refused_with(message: &str, status: &str) -> bool {
    message.starts_with("websocket upgrade failed:")
        && message.contains(&format!("HTTP error: {status}"))
}

fn classify(error: ConnectError) -> ConnectFailure {
    match error {
        ConnectError::Io(message) if upgrade_refused_with(&message, "401") => {
            ConnectFailure::Unpaired(message)
        }
        ConnectError::Io(message) if upgrade_refused_with(&message, "403") => {
            ConnectFailure::Forbidden(message)
        }
        ConnectError::Refused {
            reason: ByeReason::Revoked,
            message,
            ..
        } => ConnectFailure::Unpaired(message),
        other => ConnectFailure::Connect(other),
    }
}

pub async fn connect_url(
    url: &str,
    ticket: &str,
    options: ClientOptions,
) -> Result<Client, ConnectFailure> {
    connect(url, Admission::Ticket(ticket.to_owned()), options).await
}

pub async fn connect_with_device_token(
    url: &str,
    token: &str,
    options: ClientOptions,
) -> Result<Client, ConnectFailure> {
    connect(url, Admission::DeviceToken(token.to_owned()), options).await
}

async fn connect(
    url: &str,
    admission: Admission,
    options: ClientOptions,
) -> Result<Client, ConnectFailure> {
    if let Some(path) = url.strip_prefix(UNIX_SCHEME) {
        return connect_socket(path, options).await;
    }
    let endpoint = match loopback_port(url) {
        Ok(port) => Endpoint::Webview {
            port,
            admission,
            origin: WEBVIEW_ORIGIN.to_owned(),
        },
        Err(_) if url.starts_with("ws://") || url.starts_with("wss://") => Endpoint::Remote {
            url: url.to_owned(),
            admission,
            origin: WEBVIEW_ORIGIN.to_owned(),
        },
        Err(error) => return Err(error),
    };
    Client::connect(endpoint, options).await.map_err(classify)
}

async fn connect_socket(path: &str, options: ClientOptions) -> Result<Client, ConnectFailure> {
    let stream = tokio::net::UnixStream::connect(path)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                ConnectFailure::Connect(ConnectError::NotRunning)
            }
            _ => ConnectFailure::Connect(ConnectError::Io(format!("{path}: {error}"))),
        })?;
    Client::connect(Endpoint::Io(Box::new(stream)), options)
        .await
        .map_err(classify)
}

pub fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("minicode-connection")
        .enable_all()
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_unix_url_without_a_listening_daemon_reads_as_not_running() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = local_socket_url(dir.path());
        assert!(url.starts_with("unix://") && url.ends_with("/server/host.sock"));
        let options = ClientOptions {
            id: "unix-test".into(),
            kind: minicode_protocol::ClientKind::Desktop,
            name: "unix test".into(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        };
        let failure = connect_url(&url, "", options).await.err();
        assert!(matches!(
            failure,
            Some(ConnectFailure::Connect(ConnectError::NotRunning))
        ));
    }

    #[test]
    fn loopback_port_takes_only_the_mock_and_webview_shape() {
        assert_eq!(loopback_port("ws://127.0.0.1:57480/ws").ok(), Some(57480));
        for url in [
            "ws://localhost:57480/ws",
            "ws://127.0.0.1:57480",
            "ws://127.0.0.1:0/ws",
            "wss://127.0.0.1:57480/ws",
            "ws://127.0.0.1:99999/ws",
        ] {
            assert!(loopback_port(url).is_err(), "{url}");
        }
    }

    #[test]
    fn an_http_401_upgrade_is_unpaired_and_other_io_is_not() {
        let refused =
            ConnectError::Io("websocket upgrade failed: HTTP error: 401 Unauthorized".to_owned());
        assert!(matches!(classify(refused), ConnectFailure::Unpaired(_)));
        let forbidden =
            ConnectError::Io("websocket upgrade failed: HTTP error: 403 Forbidden".to_owned());
        assert!(matches!(classify(forbidden), ConnectFailure::Forbidden(_)));
        let down = ConnectError::Io("cannot connect to 127.0.0.1:1: refused".to_owned());
        assert!(matches!(classify(down), ConnectFailure::Connect(_)));
    }
}
