use minicode_client::{CallError, Client, Endpoint, RawRequest};
use minicode_kernel::error::BackendError;
use minicode_protocol::{
    Attrs, ClientFrame, ErrorCode, MAX_FRAME_BYTES, Method, Outcome, ServerFrame,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::server::{TestServer, big_text};
use super::{SchemaCheck, options};

#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
struct Echoed {
    word: String,
}

struct Echo;
impl Method for Echo {
    const NAME: &'static str = "test.echo";
    const ATTRS: Attrs = Attrs {
        webview: true,
        remote: true,
        command: false,
    };
    type Params = Echoed;
    type Result = Echoed;
}

fn raw(method: &str) -> RawRequest {
    RawRequest {
        method: method.to_owned(),
        params: Value::Null,
        command_id: None,
        env: None,
    }
}

#[tokio::test]
async fn typed_calls_and_server_errors() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();

    let echoed = client
        .call::<Echo>(Echoed {
            word: "hi".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(echoed.word, "hi");

    let error = client.request(raw("test.fail")).await.unwrap_err();
    assert_eq!(
        error,
        CallError::Server(
            BackendError::new(ErrorCode::Conflict, "another command used this id")
                .with_reason("command_signature_mismatch")
        )
    );
    check.assert_clean();
}

#[tokio::test]
async fn a_part_split_result_is_reassembled() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();

    let result = client.request(raw("test.big")).await.unwrap();

    let id = server.hub().requests()[0].0;
    let frame =
        serde_json::to_string(&ServerFrame::res(id, Outcome::Ok(json!(big_text())))).unwrap();
    assert!(
        !frame.is_char_boundary(MAX_FRAME_BYTES),
        "the answer must put a character across the first cut"
    );
    assert_eq!(result, json!(big_text()));
    assert_eq!(check.reassembled(), 1);
    check.assert_clean();
}

#[tokio::test]
async fn dropping_a_pending_call_sends_cancel() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();

    tokio::select! {
        _ = client.request(raw("test.hang")) => panic!("test.hang is never answered"),
        () = server.until("the hanging request", |hub| {
            hub.requests().iter().any(|(_, method, _)| method == "test.hang")
        }) => {}
    }

    let id = server.hub().requests()[0].0;
    server
        .until("the cancel", |hub| {
            hub.frames.contains(&ClientFrame::Cancel { id })
        })
        .await;
    check.assert_clean();
}
