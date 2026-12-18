use minicode_client::{Client, Endpoint};

use super::server::TestServer;
use super::{SchemaCheck, options};

#[tokio::test]
async fn the_ticket_and_origin_travel_in_headers() {
    let (server, port) = TestServer::on_loopback().await;
    let check = SchemaCheck::default();

    let client = Client::connect(
        Endpoint::Webview {
            port,
            admission: minicode_client::Admission::Ticket("tkt-abc".to_owned()),
            origin: "tauri://localhost".to_owned(),
        },
        options(&check),
    )
    .await
    .unwrap();

    let upgrade = server.hub().upgrades[0].clone();
    assert_eq!(upgrade.uri, "/ws");
    assert_eq!(upgrade.origin.as_deref(), Some("tauri://localhost"));
    assert_eq!(
        upgrade.protocols.as_deref(),
        Some("minicode.1, ticket.tkt-abc")
    );
    drop(client);
    check.assert_clean();
}
