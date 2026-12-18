use async_trait::async_trait;
use futures::SinkExt;
use minicode_client::{Client, Endpoint, RawRequest, RawSubscribe};
use minicode_kernel::error::{BackendError, ErrorCode, LimitInfo};
use minicode_protocol::binary::{self, BinaryFrame};
use minicode_protocol::{ClientFrame, EndReason, ServerFrame};
use minicode_remote::gateway::{LinkAnswer, LinkStream};
use minicode_runtime::{Admitted, CallContext, Gateway, RelayStream, Reply};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;

use super::server::{COUNTER, TestServer};
use super::{SchemaCheck, options};
use crate::transport::{Server, Setup, sub};

struct Bridge {
    client: Client,
}
#[async_trait]
impl Gateway for Bridge {
    async fn request(
        &self,
        _env: &str,
        _ctx: CallContext,
        _method: &str,
        _params: Value,
    ) -> Result<Admitted<Reply>, BackendError> {
        let begun = self
            .client
            .begin(RawRequest {
                method: "test.malformed".to_owned(),
                params: json!({}),
                command_id: None,
                env: None,
            })
            .await
            .unwrap();
        Ok(Admitted::Done(Reply::Relay(Box::new(LinkAnswer::new(
            begun,
            "fake remote".to_owned(),
        )))))
    }
    async fn subscribe(
        &self,
        _env: &str,
        _ctx: CallContext,
        _topic: &str,
        params: Value,
        cursor: Option<String>,
    ) -> Result<Box<dyn RelayStream>, BackendError> {
        let relay = self
            .client
            .subscribe_relay(RawSubscribe {
                topic: COUNTER.to_owned(),
                params,
                cursor,
                env: None,
            })
            .unwrap();
        Ok(Box::new(LinkStream::new(
            relay,
            "fake remote".to_owned(),
            None,
        )))
    }
}

#[tokio::test]
async fn malformed_remote_frames_end_only_their_subscription_or_request() {
    let upstream = TestServer::on_socket();
    let mut opts = options(&SchemaCheck::default());
    opts.observer = None;
    let bridge = Client::connect_link(Endpoint::Socket(upstream.socket().to_owned()), opts)
        .await
        .unwrap();
    let downstream = Server::with(Setup {
        gateway: Some(Arc::new(Bridge { client: bridge })),
        ..Setup::default()
    })
    .await;
    let mut raw = downstream.raw().await;
    raw.hello("malformed-remote").await;
    raw.send(&ClientFrame::Sub {
        id: 1,
        topic: "test.value".to_owned(),
        params: json!({}),
        cursor: None,
        env: Some("env-remote".to_owned()),
        have: None,
    })
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));
    upstream.malformed_event();
    let ServerFrame::End {
        id: 1,
        reason: EndReason::Failed,
        error: Some(error),
        ..
    } = raw.frame().await
    else {
        panic!("expected the invalid frame end")
    };
    assert_eq!(error.reason.as_deref(), Some("invalid_frame"));

    raw.send(&ClientFrame::Req {
        id: 2,
        method: "test.echo".to_owned(),
        params: json!({"word":"ignored"}),
        command_id: None,
        env: Some("env-remote".to_owned()),
        have: None,
    })
    .await;
    let (response, _) = raw.res(2).await;
    let error = response.unwrap_err();
    assert_eq!(error.reason.as_deref(), Some("invalid_frame"));
    assert!(
        error.uncertain,
        "a malformed remote answer does not prove the effect was refused"
    );

    raw.send(&crate::transport::req(
        3,
        "test.echo",
        json!({"word":"sibling"}),
        None,
    ))
    .await;
    assert_eq!(raw.res(3).await.0.unwrap(), json!({"word":"sibling"}));
}

#[tokio::test]
async fn remote_overflow_preserves_end_error_across_gateway() {
    let upstream = TestServer::on_socket();
    let check = SchemaCheck::default();
    let bridge = Client::connect_link(
        Endpoint::Socket(upstream.socket().to_owned()),
        options(&check),
    )
    .await
    .unwrap();
    let downstream = Server::with(Setup {
        gateway: Some(Arc::new(Bridge { client: bridge })),
        ..Setup::default()
    })
    .await;
    let mut raw = downstream.raw().await;
    raw.hello("phone").await;
    let ClientFrame::Sub {
        id,
        topic,
        params,
        cursor,
        ..
    } = sub(1, "test.value", json!({}), None)
    else {
        unreachable!()
    };
    raw.send(&ClientFrame::Sub {
        id,
        topic,
        params,
        cursor,
        env: Some("env-remote".to_owned()),
        have: None,
    })
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));
    let expected = BackendError {
        limit: Some(Box::new(LimitInfo {
            name: "subscriber_bytes".to_owned(),
            max: 16 * 1024 * 1024,
            actual: 17 * 1024 * 1024,
        })),
        ..BackendError::new(
            ErrorCode::LimitExceeded,
            "subscriber_bytes=16777216, asked for 17825792",
        )
    };
    upstream.end(EndReason::Overflow, expected.clone());
    let ServerFrame::End {
        id,
        reason,
        resume_cursor,
        error,
    } = raw.frame().await
    else {
        panic!("expected end")
    };
    assert_eq!(
        (id, reason, resume_cursor.as_deref()),
        (1, EndReason::Overflow, Some("remote-boot.7"))
    );
    assert_eq!(error, Some(expected));
    check.assert_clean();
}

#[tokio::test]
async fn terminal_input_crosses_the_gateway_with_its_sequence() {
    let upstream = TestServer::on_socket();
    let check = SchemaCheck::default();
    let bridge = Client::connect_link(
        Endpoint::Socket(upstream.socket().to_owned()),
        options(&check),
    )
    .await
    .unwrap();
    let downstream = Server::with(Setup {
        gateway: Some(Arc::new(Bridge { client: bridge })),
        ..Setup::default()
    })
    .await;
    let mut raw = downstream.raw().await;
    raw.hello("desktop").await;
    raw.send(&ClientFrame::Sub {
        id: 1,
        topic: "test.value".to_owned(),
        params: json!({}),
        cursor: None,
        env: Some("env-remote".to_owned()),
        have: None,
    })
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));
    let unit = binary::encode(&BinaryFrame::TerminalInput {
        sub: 1,
        seq: 7,
        bytes: b"ls\r",
    });
    raw.ws.send(Message::binary(unit)).await.unwrap();
    upstream
        .until("the forwarded unit", |hub| !hub.binary.is_empty())
        .await;
    let sub = upstream.hub().subs()[0].0;
    let forwarded = upstream.hub().binary[0].clone();
    assert_eq!(
        binary::decode(&forwarded).unwrap(),
        BinaryFrame::TerminalInput {
            sub,
            seq: 7,
            bytes: b"ls\r"
        }
    );
    raw.send(&crate::transport::req(
        2,
        "test.echo",
        json!({"word":"still open"}),
        None,
    ))
    .await;
    assert_eq!(raw.res(2).await.0.unwrap(), json!({"word":"still open"}));
    check.assert_clean();
}
