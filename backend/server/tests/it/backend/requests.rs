use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use minicode_client::{CallError, RawRequest};
use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
use minicode_kernel::ClientId;
use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_platform::store::Store;
use minicode_protocol::backend::{
    ClientFocus, ClientFocusParams, ClientFocusResult, ClientReply, ClientRequestsTopic,
    ClientRespond, ClientRespondParams, FocusDeclined, NoParams, PendingClientRequest,
};
use minicode_protocol::{Attrs, ClientKind, ClientRequestKind, Method, Namespace};
use minicode_runtime::backend::Backend;
use minicode_runtime::backend::BootInfo;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::backend::presentation::Presentation;
use minicode_runtime::{
    ClientRequests, Clients, DesktopPresence, Module, ModuleContext, ModuleId, ModuleWorkers,
    Registrar, Registry, Running, WorkFence, start_modules,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{connect, event, snapshot};
use crate::support::daemon::{TestClient, TestSubscription};
use crate::support::sandbox::Sandbox;
use crate::support::test_module::WAIT;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
struct Text {
    text: String,
}

struct Prompt;

impl ClientRequestKind for Prompt {
    const NAME: &'static str = "test.prompt";
    type Params = Text;
    type Result = Text;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
struct Ask {
    text: String,
}

struct TestAsk;

impl Method for TestAsk {
    const NAME: &'static str = "test.ask";
    const ATTRS: Attrs = Attrs {
        webview: false,
        remote: false,
        command: false,
    };
    type Params = Ask;
    type Result = Vec<Text>;
}

const ANSWER_WITHIN: Duration = Duration::from_secs(60);

struct Asker(ClientRequests);

impl Module for Asker {
    const ID: ModuleId = "asker";

    fn api(api: &mut Registrar<Self>) {
        api.method::<TestAsk, _, _>(|asker, _ctx, Ask { text }| async move {
            asker
                .0
                .ask_owners::<Prompt>(Text { text }, ANSWER_WITHIN)
                .await
                .map(Option::unwrap_or_default)
        });
    }
}

struct Host {
    socket: PathBuf,
    clients: Clients,
    shutdown: CancellationToken,
    _workers: ModuleWorkers,
    _sandbox: Sandbox,
}

impl Host {
    async fn start() -> Host {
        let sandbox = Sandbox::new();
        let store = Store::open(
            &sandbox.root().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let clients = Clients::new();
        let clock = Clock::system();
        let requests = ClientRequests::new(clients.clone(), clock.clone());
        let boot = BootInfo::new("boot-1".to_owned(), "test-build".to_owned(), 1);
        boot.opened("env-local".to_owned(), Vec::new());
        let backend = Backend::new(
            boot,
            Presentation::new(),
            Vec::new(),
            minicode_runtime::storage::Storage::unmeasured(),
        );
        let asker = Arc::new(Asker(requests.clone()));
        let mut registry = Registry::new();
        Arc::clone(&backend).bind(&mut registry);
        Arc::clone(&asker).bind(&mut registry);
        let jobs = registry.take_jobs();
        let ctx = ModuleContext {
            fence: WorkFence::open(store.clone()).await.unwrap(),
            blobs: Blobs::new(store.clone(), sandbox.root(), clock.clone()),
            store,
            desktops: DesktopPresence::watch(&clients),
            clock: clock.clone(),
            data_dir: sandbox.root().to_owned(),
            namespace: Namespace::Dev,
            requests,
        };
        let modules: Vec<Arc<dyn Running>> = vec![backend, asker];
        let workers = start_modules(modules, jobs, ctx, clients.on_attach())
            .await
            .unwrap();
        let transport = Transport::new(TransportConfig {
            tcp_connections: 128,
            devices: None,
            registry: Arc::new(registry),
            clients: clients.clone(),
            namespace: Namespace::Dev,
            environment_id: "env-local".to_owned(),
            boot_id: "boot-1".to_owned(),
            build: "test-build".to_owned(),
            version: None,
            stamp: None,
            clock,
            gateway: None,
            grants: None,
        });
        let socket = sandbox.root().join("host.sock");
        let unix = bind_socket(&socket).unwrap();
        let tcp = bind_loopback(0).await.unwrap();
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
        Host {
            socket,
            clients,
            shutdown,
            _workers: workers,
            _sandbox: sandbox,
        }
    }

    async fn client(&self, id: &str, kind: ClientKind) -> TestClient {
        connect(self.socket.clone(), id, kind).await
    }

    async fn focused_desktop(&self, id: &str) -> TestClient {
        let desktop = self.client(id, ClientKind::Desktop).await;
        focus(&desktop).await;
        desktop
    }

    async fn ask(&self, text: &str) -> JoinHandle<Result<Vec<Text>, CallError>> {
        let asker = self
            .client(&format!("asker-{}", uuid::Uuid::new_v4()), ClientKind::Cli)
            .await;
        let params = serde_json::to_value(Ask {
            text: text.to_owned(),
        })
        .unwrap();
        tokio::spawn(async move {
            let answers = asker
                .request(RawRequest {
                    method: TestAsk::NAME.to_owned(),
                    params,
                    command_id: None,
                    env: None,
                })
                .await?;
            Ok(serde_json::from_value(answers).unwrap())
        })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn focus(client: &TestClient) -> ClientFocusResult {
    client
        .call::<ClientFocus>(ClientFocusParams {
            window: "main".to_owned(),
        })
        .await
        .unwrap()
}

async fn requests_of(client: &TestClient) -> TestSubscription<ClientRequestsTopic> {
    client
        .subscribe::<ClientRequestsTopic>(NoParams {})
        .await
        .unwrap()
}

async fn next(
    subscription: &mut TestSubscription<ClientRequestsTopic>,
) -> Vec<PendingClientRequest> {
    event(subscription).await.0.requests
}

async fn answer(client: &TestClient, request: &PendingClientRequest, text: &str) {
    respond(
        client,
        request,
        ClientReply::Result(json!({ "text": text })),
    )
    .await
    .unwrap();
}

async fn respond(
    client: &TestClient,
    request: &PendingClientRequest,
    reply: ClientReply,
) -> Result<(), BackendError> {
    match client
        .call::<ClientRespond>(ClientRespondParams {
            request_id: request.request_id.clone(),
            reply,
        })
        .await
    {
        Ok(_) => Ok(()),
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("client.respond didn't get an answer: {other:?}"),
    }
}

fn text(text: &str) -> Text {
    Text {
        text: text.to_owned(),
    }
}

async fn settled(ask: JoinHandle<Result<Vec<Text>, CallError>>) -> Result<Vec<Text>, BackendError> {
    match tokio::time::timeout(WAIT, ask)
        .await
        .expect("the ask settles")
        .unwrap()
    {
        Ok(answers) => Ok(answers),
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("test.ask didn't get an answer: {other:?}"),
    }
}

async fn detached(events: &mut tokio::sync::broadcast::Receiver<ClientId>, id: &str) {
    tokio::time::timeout(WAIT, async {
        loop {
            if events.recv().await.unwrap().0 == id {
                return;
            }
        }
    })
    .await
    .expect("the client detached");
}

#[tokio::test]
async fn request_survives_reconnect() {
    let host = Host::start().await;
    let desktop = host.focused_desktop("desk-1").await;
    let mut pending = requests_of(&desktop).await;
    assert!(snapshot(&mut pending).await.0.requests.is_empty());

    let ask = host.ask("open the session?").await;
    let asked = next(&mut pending).await;
    assert_eq!(
        (asked.len(), asked[0].kind.as_str(), &asked[0].params),
        (1, "test.prompt", &json!({"text": "open the session?"}))
    );

    let mut events = host.clients.on_detach();
    drop((pending, desktop));
    detached(&mut events, "desk-1").await;
    let desktop = host.client("desk-1", ClientKind::Desktop).await;
    let mut pending = requests_of(&desktop).await;
    assert_eq!(snapshot(&mut pending).await.0.requests, asked);

    answer(&desktop, &asked[0], "opened").await;
    let changed = settled(ask).await.unwrap_err();
    assert_eq!(
        (changed.code, changed.reason.as_deref()),
        (ErrorCode::Unavailable, Some("editor_owners_changed"))
    );
    assert!(next(&mut pending).await.is_empty());
}

#[tokio::test]
async fn non_target_cannot_respond() {
    let host = Host::start().await;
    let target = host.focused_desktop("desk-1").await;
    let bridge = host.client("bridge-1", ClientKind::Bridge).await;
    assert_eq!(
        focus(&bridge).await,
        ClientFocusResult {
            focused: false,
            reason: Some(FocusDeclined::NotDesktop),
        }
    );
    let other = host.client("bridge-2", ClientKind::Bridge).await;
    let mut targets = requests_of(&target).await;
    let mut outsiders = requests_of(&other).await;
    snapshot(&mut targets).await;
    snapshot(&mut outsiders).await;

    let ask = host.ask("who answers?").await;
    let asked = next(&mut targets).await;
    for outsider in [&other, &bridge] {
        let refused = respond(
            outsider,
            &asked[0],
            ClientReply::Result(json!({"text": "me"})),
        )
        .await
        .unwrap_err();
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::NotFound, Some("unknown_request"))
        );
    }

    answer(&target, &asked[0], "the target").await;
    assert_eq!(settled(ask).await.unwrap(), [text("the target")]);
    assert!(next(&mut targets).await.is_empty());
    let again = respond(
        &target,
        &asked[0],
        ClientReply::Result(json!({"text": "twice"})),
    )
    .await
    .unwrap_err();
    assert_eq!(again.reason.as_deref(), Some("unknown_request"));

    let mut events = host.clients.on_detach();
    drop((targets, target));
    detached(&mut events, "desk-1").await;
    drop(bridge);
    detached(&mut events, "bridge-1").await;
    let ask = host.ask("and you?").await;
    let own = next(&mut outsiders).await;
    assert_eq!(own.len(), 1);
    assert_ne!(own[0].request_id, asked[0].request_id);
    answer(&other, &own[0], "me").await;
    assert_eq!(settled(ask).await.unwrap(), [text("me")]);
}

#[tokio::test]
async fn all_desktops_collects_each_answer() {
    let host = Host::start().await;
    let first = host.client("desk-1", ClientKind::Desktop).await;
    let second = host.client("desk-2", ClientKind::Desktop).await;
    let mut firsts = requests_of(&first).await;
    let mut seconds = requests_of(&second).await;
    snapshot(&mut firsts).await;
    snapshot(&mut seconds).await;

    let ask = host.ask("unsaved editors?").await;
    let one = next(&mut firsts).await;
    let two = next(&mut seconds).await;
    assert_ne!(one[0].request_id, two[0].request_id);
    answer(&second, &two[0], "none here").await;
    answer(&first, &one[0], "one").await;
    assert_eq!(
        settled(ask).await.unwrap(),
        [text("one"), text("none here")]
    );
    next(&mut firsts).await;
    next(&mut seconds).await;

    let ask = host.ask("again?").await;
    let one = next(&mut firsts).await;
    let two = next(&mut seconds).await;
    let third = host.client("desk-3", ClientKind::Desktop).await;
    answer(&first, &one[0], "one").await;
    answer(&second, &two[0], "two").await;
    let changed = settled(ask).await.unwrap_err();
    assert_eq!(
        (changed.code, changed.reason.as_deref()),
        (ErrorCode::Unavailable, Some("editor_owners_changed"))
    );
    drop(third);
    assert!(next(&mut firsts).await.is_empty());

    let ask = host.ask("fail?").await;
    let one = next(&mut firsts).await;
    let declined = BackendError::new(ErrorCode::Cancelled, "the user dismissed it");
    respond(&first, &one[0], ClientReply::Error(declined.clone()))
        .await
        .unwrap();
    assert_eq!(settled(ask).await.unwrap_err(), declined);
}

#[tokio::test]
async fn an_editor_owner_of_another_app_is_asked() {
    let host = Host::start().await;
    let editor = |id: &str, app: &str, features: Vec<String>| {
        TestClient::connect(
            minicode_client::Endpoint::Socket(host.socket.clone()),
            minicode_client::ClientOptions {
                id: id.to_owned(),
                kind: ClientKind::Desktop,
                name: id.to_owned(),
                app: Some(app.parse().unwrap()),
                device: None,
                version: None,
                stamp: None,
                grant: None,
                features,
                observer: None,
            },
        )
    };
    let duty = vec![minicode_protocol::EDITOR_PREFLIGHT_FEATURE.to_owned()];
    let minicode = editor("minicode-desk", "minicode", duty.clone())
        .await
        .unwrap();
    let minibot = editor("minibot-desk", "minibot", duty).await.unwrap();
    let _bare = editor("bare-desk", "minicode", Vec::new()).await.unwrap();
    let mut minicodes = requests_of(&minicode).await;
    let mut minibots = requests_of(&minibot).await;
    snapshot(&mut minicodes).await;
    snapshot(&mut minibots).await;

    let ask = host.ask("unsaved editors?").await;
    let mine = next(&mut minicodes).await;
    let theirs = next(&mut minibots).await;
    answer(&minicode, &mine[0], "none").await;
    answer(&minibot, &theirs[0], "one").await;
    assert_eq!(settled(ask).await.unwrap(), [text("none"), text("one")]);
}
