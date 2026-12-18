use std::path::PathBuf;
use std::sync::Arc;

use minicode_client::{CallError, Client, Endpoint, RawRequest, RawStep, RawSubscribe};
use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Namespace;
use minicode_protocol::settings::SettingsGet;
use minicode_runtime::settings::SettingsModule;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{Clients, Registry, Running};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::open_store;
use crate::client::SchemaCheck;
use crate::support::sandbox::Sandbox;
use crate::support::schema::{SchemaRef, assert_payload};
use crate::support::test_module::WAIT;
use crate::transport::{BOOT, options};

struct Server {
    socket: PathBuf,
    shutdown: CancellationToken,
    _sandbox: Sandbox,
}

impl Server {
    async fn start() -> Server {
        let sandbox = Sandbox::new();
        let service = SettingsService::new(
            open_store(sandbox.root()),
            Clock::system(),
            crate::support::known_ids(),
        );
        let mut registry = Registry::new();
        SettingsModule::new(service).bind(&mut registry);
        let transport = Transport::new(TransportConfig {
            tcp_connections: 128,
            devices: None,
            registry: Arc::new(registry),
            clients: Clients::new(),
            namespace: Namespace::Dev,
            environment_id: "env-local".to_owned(),
            boot_id: BOOT.to_owned(),
            build: "test-build".to_owned(),
            version: None,
            stamp: None,
            clock: Clock::system(),
            gateway: None,
            grants: None,
        });
        let socket = sandbox.root().join("host.sock");
        let unix = bind_socket(&socket).unwrap();
        let tcp = bind_loopback(0).await.unwrap();
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
        Server {
            socket,
            shutdown,
            _sandbox: sandbox,
        }
    }

    async fn client(&self, id: &str, check: &SchemaCheck) -> Client {
        Client::connect(
            Endpoint::Socket(self.socket.clone()),
            options(id, Vec::new(), check),
        )
        .await
        .unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn set(client: &Client, params: Value) -> Result<Value, BackendError> {
    let result = client
        .request(RawRequest {
            method: "settings.set".to_owned(),
            params: params.clone(),
            command_id: None,
            env: None,
        })
        .await;
    match result {
        Ok(value) => {
            assert_payload(SchemaRef::MethodParams("settings.set"), &params);
            assert_payload(SchemaRef::MethodResult("settings.set"), &value);
            Ok(value)
        }
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("settings.set failed outside the server: {other}"),
    }
}

async fn next(subscription: &mut minicode_client::RawSubscription) -> (Value, String) {
    let step = tokio::time::timeout(WAIT, subscription.next())
        .await
        .expect("the subscription went quiet");
    match step {
        Some(RawStep::Snapshot { data, cursor }) => {
            assert_payload(SchemaRef::TopicSnapshot("settings"), &data);
            (data, cursor)
        }
        Some(RawStep::Event { data, cursor }) => {
            assert_payload(SchemaRef::TopicEvent("settings"), &data);
            (data, cursor)
        }
        other => panic!("expected a settings item, got {other:?}"),
    }
}

#[tokio::test]
async fn another_clients_set_reaches_the_subscriber() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let watcher = server.client("watcher", &check).await;
    let setter = server.client("setter", &check).await;

    let mut subscription = watcher
        .subscribe_raw(RawSubscribe {
            topic: "settings".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        })
        .await
        .unwrap();
    let (snapshot, cursor) = next(&mut subscription).await;
    assert_eq!(cursor, format!("{BOOT}.0"));
    assert_eq!(snapshot["revision"], 0);
    assert_eq!(snapshot["settings"]["sessions.followUpBehavior"], "steer");

    let saved = set(
        &setter,
        json!({ "key": "sessions.followUpBehavior", "value": "queue" }),
    )
    .await
    .unwrap();
    assert_eq!(
        saved,
        json!({ "saved": { "key": "sessions.followUpBehavior", "value": "queue" }, "revision": 1 })
    );

    let (event, cursor) = next(&mut subscription).await;
    assert_eq!(cursor, format!("{BOOT}.1"));
    assert_eq!(event["revision"], 1);
    assert_eq!(event["settings"]["sessions.followUpBehavior"], "queue");
    assert_eq!(event["settings"]["providers.claudeHooks"], true);
    check.assert_clean();
}

#[tokio::test]
async fn a_refused_value_names_the_key_and_path_and_changes_nothing() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let watcher = server.client("watcher", &check).await;
    let setter = server.client("setter", &check).await;
    let mut subscription = watcher
        .subscribe_raw(RawSubscribe {
            topic: "settings".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        })
        .await
        .unwrap();
    let (before, _) = next(&mut subscription).await;

    let refusals = [
        (
            json!({ "key": "notifications.projects", "value": { "p1": { "disabled": 1 } } }),
            "setting notifications.projects at value.p1.disabled: ",
        ),
        (
            json!({ "value": { "p1": { "disabled": 1 } }, "key": "notifications.projects" }),
            "setting notifications.projects at value.p1.disabled: ",
        ),
        (
            json!({ "key": "providers.binaryPaths", "value": { "claude": 42 } }),
            "setting providers.binaryPaths at value.claude: ",
        ),
        (
            json!({ "key": "providers.binaryPaths", "value": { "cursor": "/x/cursor" } }),
            "setting providers.binaryPaths at value: ",
        ),
        (
            json!({ "key": "notifications.catalog", "value": [{ "id": "a", "name": "a", "detail": "", "kind": "local" }] }),
            "setting notifications.catalog at value[0]: ",
        ),
        (
            json!({ "key": "agents.disableBuiltinSubagents", "value": "yes" }),
            "setting agents.disableBuiltinSubagents at value: ",
        ),
    ];
    for (params, names) in &refusals {
        let error = set(&setter, params.clone()).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest, "{params}");
        assert!(
            error.message.starts_with(names),
            "{params}: {}",
            error.message
        );
        assert!(
            !error.message[names.len()..].trim().is_empty(),
            "{params}: the refusal gives no reason after `{names}`"
        );
    }
    let unknown_key = set(&setter, json!({ "key": "editor.theme", "value": "dark" }))
        .await
        .unwrap_err();
    assert_eq!(unknown_key.code, ErrorCode::BadRequest);
    assert!(
        unknown_key
            .message
            .starts_with("settings.set params at key: "),
        "{}",
        unknown_key.message
    );
    set(
        &setter,
        json!({ "key": "agents.disableBuiltinSubagents", "value": true }),
    )
    .await
    .unwrap();
    let (event, _) = next(&mut subscription).await;
    assert_eq!(event["revision"], 1);
    for key in [
        "notifications.projects",
        "providers.binaryPaths",
        "notifications.catalog",
    ] {
        assert_eq!(
            event["settings"][key], before["settings"][key],
            "a refused {key} left its value as it was"
        );
    }
    check.assert_clean();
}

#[tokio::test]
async fn get_answers_the_requested_keys_with_their_defaults() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("reader", &check).await;
    set(
        &client,
        json!({ "key": "models.defaults", "value": {
            "defaultHarness": "codex",
            "defaultModels": { "claude": "opus" },
        } }),
    )
    .await
    .unwrap();

    let result = client
        .call::<SettingsGet>(
            serde_json::from_value(json!({
                "keys": ["providers.claudeHooks", "models.defaults", "inbox.scope"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let result = serde_json::to_value(result).unwrap();
    assert_payload(SchemaRef::MethodResult("settings.get"), &result);
    assert_eq!(
        result,
        json!({ "values": [
            { "key": "providers.claudeHooks", "value": true },
            { "key": "models.defaults", "value": {
                "defaultHarness": "codex",
                "defaultModels": { "claude": "opus" },
                "defaultModelSettings": {},
            } },
            { "key": "inbox.scope", "value": null },
        ] })
    );

    let newer = client
        .call::<SettingsGet>(
            serde_json::from_value(json!({
                "keys": ["agents.disableBuiltinSubagents", "editor.theme", "inbox.scope"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let newer = serde_json::to_value(newer).unwrap();
    assert_payload(SchemaRef::MethodResult("settings.get"), &newer);
    assert_eq!(
        newer,
        json!({ "values": [
            { "key": "agents.disableBuiltinSubagents", "value": false },
            { "key": "inbox.scope", "value": null },
        ] })
    );

    let malformed = client
        .request(RawRequest {
            method: "settings.get".to_owned(),
            params: json!({ "keys": ["agents.disableBuiltinSubagents", 7] }),
            command_id: None,
            env: None,
        })
        .await;
    let Err(CallError::Server(error)) = malformed else {
        panic!("expected a refusal, got {malformed:?}");
    };
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(
        error.message.starts_with("settings.get params at keys"),
        "{}",
        error.message
    );
    check.assert_clean();
}
