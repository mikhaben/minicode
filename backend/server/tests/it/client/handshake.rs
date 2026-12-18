use minicode_client::{Client, ConnectError, Endpoint};
use minicode_protocol::{ByeReason, ClientFrame, ServerFrame};
use serde_json::Value;

use super::server::TestServer;
use super::{SchemaCheck, options};
use crate::protocol::fixtures::{expected_welcome, read};

#[tokio::test]
async fn a_welcome_with_a_future_field_connects() {
    let server = TestServer::on_socket();
    server.hub().answer = read("welcome_future_field.json");
    let check = SchemaCheck::default();

    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();

    assert_eq!(client.welcome(), &expected_welcome());
    let hello: ClientFrame = serde_json::from_str(&server.hub().hellos[0]).unwrap();
    let ClientFrame::Hello(hello) = hello else {
        panic!("the first frame was not a hello");
    };
    assert_eq!(hello.protocol, minicode_protocol::PROTOCOL_GENERATION);
    assert_eq!(
        (hello.client.id.as_str(), hello.client.name.as_str()),
        ("client-tests", "client tests")
    );
    check.assert_clean();
}

#[tokio::test]
async fn hello_carries_features_only_when_set() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let plain = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();
    let mut opted = options(&check);
    opted.features = vec!["binary".to_owned()];
    let opted_in = Client::connect(Endpoint::Socket(server.socket().into()), opted)
        .await
        .unwrap();

    let hellos: Vec<Value> = server
        .hub()
        .hellos
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect();
    assert!(hellos[0].get("features").is_none(), "{}", hellos[0]);
    assert_eq!(hellos[1]["features"], serde_json::json!(["binary"]));
    drop((plain, opted_in));
    check.assert_clean();
}

#[tokio::test]
async fn bye_refuses_with_its_reason() {
    let server = TestServer::on_socket();
    server.hub().answer = serde_json::to_string(&ServerFrame::Bye {
        reason: ByeReason::ProtocolMismatch,
        message: "this daemon speaks protocol 1".to_owned(),
        supported: vec![1],
    })
    .unwrap();

    let refused = Client::connect(
        Endpoint::Socket(server.socket().into()),
        options(&SchemaCheck::default()),
    )
    .await
    .err()
    .unwrap();

    assert_eq!(
        refused,
        ConnectError::Refused {
            reason: ByeReason::ProtocolMismatch,
            message: "this daemon speaks protocol 1".to_owned(),
            supported: vec![1],
        }
    );
}

#[tokio::test]
async fn a_missing_socket_is_not_running() {
    let server = TestServer::on_socket();
    let missing = server.socket().with_file_name("nothing.sock");
    let error = Client::connect(Endpoint::Socket(missing), options(&SchemaCheck::default()))
        .await
        .err()
        .unwrap();
    assert_eq!(error, ConnectError::NotRunning);
}
