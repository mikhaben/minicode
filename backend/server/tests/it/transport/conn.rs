use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use minicode_client::{CallError, ConnectError, RawRequest, RawSubscribe};
use minicode_kernel::ClientId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::AccountsTopic;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
use minicode_protocol::settings::SettingsGet;
use minicode_protocol::{AppId, ByeReason, ClientFrame, EndReason, ServerFrame};
use minicode_runtime::{
    Admitted, CallContext, Gateway, Registry, RelayStream, Reply, TopicHandler, TopicItem,
    TopicStream,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use std::os::unix::fs::PermissionsExt;

use minicode_host::transport::{bind_loopback, bind_socket};

use super::{ENVIRONMENT, Read, Server, Setup, StubGateway, code, hello, req, sub, to_env};
use crate::client::SchemaCheck;
use crate::support::logs::Captured;
use crate::support::sandbox::Sandbox;
use crate::support::test_module::{TestEcho, Word};

mod gateway;
mod hello;
mod listeners;
mod peers;
mod records;
mod requests;

fn per_machine_names(registry: &mut Registry) {
    struct NotHere;

    #[async_trait::async_trait]
    impl TopicHandler for NotHere {
        async fn open(
            &self,
            _ctx: CallContext,
            _params: Value,
            _cursor: Option<String>,
        ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
            Err(BackendError::new(ErrorCode::Internal, "opened here"))
        }
    }

    registry.method::<SettingsGet, _, _>(|_, _| async {
        Err(BackendError::new(ErrorCode::Internal, "answered here"))
    });
    registry.topic::<AccountsTopic>(Arc::new(NotHere));
}

struct Recording {
    stub: StubGateway,
    forwarded: Mutex<Vec<(String, String, Value)>>,
}

#[async_trait::async_trait]
impl Gateway for Recording {
    async fn request(
        &self,
        env: &str,
        ctx: CallContext,
        method: &str,
        params: Value,
    ) -> Result<Admitted<Reply>, BackendError> {
        self.forwarded
            .lock()
            .unwrap()
            .push((env.to_owned(), method.to_owned(), params.clone()));
        self.stub.request(env, ctx, method, params).await
    }

    async fn subscribe(
        &self,
        env: &str,
        ctx: CallContext,
        topic: &str,
        params: Value,
        cursor: Option<String>,
    ) -> Result<Box<dyn RelayStream>, BackendError> {
        self.forwarded
            .lock()
            .unwrap()
            .push((env.to_owned(), topic.to_owned(), params.clone()));
        self.stub.subscribe(env, ctx, topic, params, cursor).await
    }
}

async fn ended(captured: &crate::support::logs::Captured, connection_id: &str) -> Value {
    captured
        .wait_for("connection.ended", |record| {
            record["connection_id"] == connection_id
        })
        .await
}

async fn ticket(admin: &minicode_client::Client) -> String {
    admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap()
        .ticket
}
