use minicode_client::{
    CallError, Client, ConnectionState, Endpoint, RawRequest, RawStep, RawSubscribe,
};
use minicode_kernel::CommandId;
use serde_json::{Value, json};

use super::server::{COUNTER, TestServer, WAIT};
use super::{SchemaCheck, next, options, wait_connected};

fn counter() -> RawSubscribe {
    RawSubscribe {
        topic: COUNTER.to_owned(),
        params: json!({ "k": 1 }),
        cursor: None,
        env: None,
    }
}

fn cursor(step: Option<RawStep>) -> (&'static str, String) {
    match step {
        Some(RawStep::Snapshot { cursor, .. }) => ("snapshot", cursor),
        Some(RawStep::Event { cursor, .. }) => ("event", cursor),
        other => panic!("expected a snapshot or an event, got {other:?}"),
    }
}

#[tokio::test]
async fn a_subscription_resumes_from_its_cursor_after_a_dropped_socket() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();
    let mut subscription = client.subscribe_raw(counter()).await.unwrap();
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("snapshot", "c0".to_owned())
    );

    server.publish(0);
    server.publish(0);
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("event", "c1".to_owned())
    );
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("event", "c2".to_owned())
    );

    server.drop_connections();
    server
        .until("the second sub", |hub| hub.subs().len() == 2)
        .await;
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("snapshot", "c2".to_owned())
    );
    server.publish(0);
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("event", "c3".to_owned())
    );

    let subs = server.hub().subs();
    assert_eq!(subs[0].1, json!({ "k": 1 }));
    assert_eq!(subs[0].2, None);
    assert_eq!(subs[1].1, json!({ "k": 1 }));
    assert_eq!(subs[1].2.as_deref(), Some("c2"));
    assert_ne!(subs[0].0, subs[1].0, "a new sub takes a new id");
    assert_eq!(server.hub().hellos.len(), 2);
    wait_connected(&client).await;
    check.assert_clean();
}

#[tokio::test]
async fn a_command_lost_in_a_drop_is_uncertain_and_never_resent() {
    let server = TestServer::on_socket();
    server.hub().drop_on.push("test.send");
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();

    let error = client
        .request(RawRequest {
            method: "test.send".to_owned(),
            params: json!({ "text": "hello" }),
            command_id: Some(CommandId("cmd-1".to_owned())),
            env: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error, CallError::Disconnected { uncertain: true });

    server
        .until("the reconnect", |hub| hub.hellos.len() == 2)
        .await;
    wait_connected(&client).await;
    let echoed = client
        .request(RawRequest {
            method: "test.echo".to_owned(),
            params: json!(1),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    assert_eq!(echoed, json!(1));
    let sends: Vec<Option<String>> = server
        .hub()
        .requests()
        .into_iter()
        .filter(|(_, method, _)| method == "test.send")
        .map(|(_, _, command_id)| command_id)
        .collect();
    assert_eq!(sends, [Some("cmd-1".to_owned())]);
    check.assert_clean();
}

#[tokio::test]
async fn a_plain_call_lost_in_a_drop_is_not_uncertain() {
    let server = TestServer::on_socket();
    server.hub().drop_on.push("test.read");
    let client = Client::connect(
        Endpoint::Socket(server.socket().into()),
        options(&SchemaCheck::default()),
    )
    .await
    .unwrap();

    let error = client
        .request(RawRequest {
            method: "test.read".to_owned(),
            params: Value::Null,
            command_id: None,
            env: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error, CallError::Disconnected { uncertain: false });
}

#[tokio::test]
async fn an_io_endpoint_ends_on_disconnect() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let stream = tokio::net::UnixStream::connect(server.socket())
        .await
        .unwrap();
    let client = Client::connect(Endpoint::Io(Box::new(stream)), options(&check))
        .await
        .unwrap();
    let mut subscription = client.subscribe_raw(counter()).await.unwrap();
    assert_eq!(
        cursor(next(&mut subscription).await),
        ("snapshot", "c0".to_owned())
    );

    server.drop_connections();

    assert_eq!(next(&mut subscription).await, None);
    let mut state = client.state();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| matches!(state, ConnectionState::Closed { .. })),
    )
    .await
    .expect("the client did not report the closed connection")
    .unwrap();
    assert_eq!(
        client
            .request(RawRequest {
                method: "test.echo".to_owned(),
                params: Value::Null,
                command_id: None,
                env: None,
            })
            .await,
        Err(CallError::Disconnected { uncertain: false })
    );
    check.assert_clean();
}
