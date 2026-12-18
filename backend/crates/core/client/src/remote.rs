use std::sync::Arc;

use rustls_platform_verifier::BuilderVerifierExt;
use tokio_rustls::rustls;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::ConnectError;
use crate::connection::{WEBVIEW_PROTOCOL, header, request as upgrade_request};

#[derive(Clone)]
pub enum Admission {
    Ticket(String),
    DeviceToken(String),
}

pub(crate) fn admit(
    request: &mut Request,
    admission: &Admission,
    origin: &str,
) -> Result<(), ConnectError> {
    let headers = request.headers_mut();
    headers.insert("Origin", header(origin, "origin")?);
    match admission {
        Admission::Ticket(ticket) => {
            headers.insert(
                "Sec-WebSocket-Protocol",
                header(&format!("{WEBVIEW_PROTOCOL}, ticket.{ticket}"), "ticket")?,
            );
        }
        Admission::DeviceToken(token) => {
            let mut authorization = header(&format!("Bearer {token}"), "device token")?;
            authorization.set_sensitive(true);
            headers.insert(
                "Sec-WebSocket-Protocol",
                HeaderValue::from_static(WEBVIEW_PROTOCOL),
            );
            headers.insert("Authorization", authorization);
        }
    }
    Ok(())
}

pub(crate) fn request(
    url: &str,
    admission: &Admission,
    origin: &str,
) -> Result<Request, ConnectError> {
    let mut request = upgrade_request(url)?;
    if !matches!(request.uri().scheme_str(), Some("ws" | "wss"))
        || request.uri().host().is_none()
        || request.uri().path_and_query().map(|path| path.as_str()) != Some("/ws")
        || request
            .uri()
            .authority()
            .is_some_and(|host| host.as_str().contains('@'))
    {
        return Err(ConnectError::Io(
            "peer URL must be ws:// or wss:// with path /ws".into(),
        ));
    }
    admit(&mut request, admission, origin)?;
    Ok(request)
}

pub(crate) fn connector(scheme: Option<&str>) -> Result<Connector, ConnectError> {
    if scheme != Some("wss") {
        return Ok(Connector::Plain);
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .and_then(|builder| builder.with_platform_verifier())
    .map_err(|error| ConnectError::Io(format!("cannot configure peer TLS: {error}")))?
    .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const URLS: [&str; 3] = [
        "ws://peer.invalid:8080/ws",
        "wss://peer.invalid/ws",
        "ws://[::1]:8080/ws",
    ];

    #[test]
    fn a_ticket_upgrade_preserves_the_origin_and_never_sends_the_device_token() {
        let ticket = Admission::Ticket("synthetic-ticket".into());
        for url in URLS {
            let request = request(url, &ticket, "tauri://localhost").expect("peer request");
            assert_eq!(request.uri().to_string(), url);
            assert_eq!(request.headers()["Origin"], "tauri://localhost");
            assert_eq!(
                request.headers()["Sec-WebSocket-Protocol"],
                "minicode.1, ticket.synthetic-ticket"
            );
            assert!(!request.headers().contains_key("Authorization"));
        }
        assert!(matches!(connector(Some("ws")), Ok(Connector::Plain)));
        assert!(matches!(connector(Some("wss")), Ok(Connector::Rustls(_))));
        for url in [
            "http://peer.invalid/ws",
            "wss://peer.invalid/other",
            "ws://user:secret@peer.invalid/ws",
        ] {
            assert!(request(url, &ticket, "tauri://localhost").is_err());
        }
    }

    #[test]
    fn a_device_token_upgrade_offers_only_minicode_1_and_bears_the_token_without_a_ticket() {
        let token = Admission::DeviceToken("synthetic-device-token".into());
        for url in URLS {
            let request = request(url, &token, "tauri://localhost").expect("peer request");
            assert_eq!(request.uri().to_string(), url);
            assert_eq!(request.headers()["Origin"], "tauri://localhost");
            assert_eq!(request.headers()["Sec-WebSocket-Protocol"], "minicode.1");
            let authorization = &request.headers()["Authorization"];
            assert_eq!(authorization, "Bearer synthetic-device-token");
            assert!(authorization.is_sensitive());
        }
        assert!(
            request(
                "ws://peer.invalid/ws",
                &Admission::DeviceToken("bad\ntoken".into()),
                "tauri://localhost"
            )
            .is_err()
        );
    }
}
