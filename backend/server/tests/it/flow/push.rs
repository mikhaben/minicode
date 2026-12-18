use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minicode_client::{ClientOptions, Endpoint, Step};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_notifications::NotificationsModule;
use minicode_notifications::service::{
    InsertedNotification, NewNotification, NotificationService, NotificationSink,
};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::auth::{AuthDevicesRevoke, DeviceRevokeParams};
use minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsClaim, NotificationsClaimParams,
    NotificationsTopic, NotificationsTopicParams,
};
use minicode_protocol::push::{
    PUSH_PHONE_ONLY, PushAlerts, PushPhone, PushStatus, PushStatusParams,
};
use minicode_protocol::sessions::{Block, SessionCancelParams, SessionsCancel};
use minicode_protocol::settings::{
    NotificationCategory, SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::Module;
use minicode_runtime::settings::{SettingsModule, SettingsService};
use serde_json::{Value, json};

use super::{Flow, Follower, create, idle, send};
use crate::remote::gateway::{bridged_to, gateway_desktop, until_connected};
use crate::support::daemon::{DAEMON_WAIT, Daemon, TestClient};
use crate::support::provider::FakeProvider;
use crate::support::sandbox::Sandbox;
use crate::support::{pending_approval, server_error};
use crate::transport::auth::{device_raw, pair_for, token_ticket};
use crate::transport::{Raw, req};

const SEND: &str = "/--/api/v2/push/send";
const MINIBOT: AppId = AppId::new("minibot");
const TOKEN: &str = "ExponentPushToken[first]";
const NEXT_TOKEN: &str = "ExponentPushToken[second]";
const BOT_TOKEN: &str = "ExpoPushToken[bot]";

struct Phone {
    raw: Raw,
    device_id: String,
    calls: u64,
}

impl Phone {
    async fn pair(daemon: &Daemon, key: &str, app: AppId) -> Phone {
        let paired = pair_for(daemon, key, app.as_str()).await;
        let port = daemon.endpoint().port;
        let ticket = token_ticket(port, &paired.device_token).await;
        let mut raw = device_raw(port, &ticket.ticket, None).await;
        raw.hello(key).await;
        Phone {
            raw,
            device_id: paired.device_id,
            calls: 0,
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, BackendError> {
        self.calls += 1;
        self.raw.send(&req(self.calls, method, params, None)).await;
        self.raw.res(self.calls).await.0
    }

    async fn register(&mut self, token: &str) {
        self.call("push.register", json!({ "token": token }))
            .await
            .unwrap();
    }
}

struct Rig {
    provider: FakeProvider,
    flow: Flow,
    desktop: TestClient,
}

impl Rig {
    async fn start(scenarios: &[&str]) -> Rig {
        let provider = FakeProvider::start().await;
        let base = provider.base();
        let flow = Flow::with_env(scenarios, &[("MINICODE_TEST_PROVIDER_BASE", &base)]);
        let desktop = flow.daemon.connect_desktop(None).await;
        Rig {
            provider,
            flow,
            desktop,
        }
    }

    async fn phone(&self, key: &str, token: &str) -> Phone {
        let mut phone = Phone::pair(&self.flow.daemon, key, AppId::MINICODE).await;
        phone.register(token).await;
        phone
    }

    async fn turn(&self, client: &TestClient, label: &str, text: &str) -> String {
        let project = self.flow.open_project(client).await;
        let session = create(client, &format!("create-{label}"), &project).await;
        send(client, &format!("send-{label}"), &session, text)
            .await
            .unwrap();
        until_banners(client, &session, 1).await;
        session
    }

    fn ok_ticket(&self) {
        self.answer(json!({ "status": "ok", "id": "ticket" }));
    }

    fn answer(&self, data: Value) {
        self.provider.script(SEND, 200, json!({ "data": data }));
    }

    async fn posts(&self, n: usize) -> Vec<Value> {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let bodies = self.provider.bodies(SEND);
            if bodies.len() >= n {
                return bodies
                    .iter()
                    .map(|body| serde_json::from_str(body).unwrap())
                    .collect();
            }
            assert!(
                Instant::now() < deadline,
                "{n} POSTs never arrived: {bodies:?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn status(&self, client: &TestClient) -> Vec<PushPhone> {
        client
            .call::<PushStatus>(PushStatusParams { app: None })
            .await
            .unwrap()
            .phones
    }

    async fn until_status(&self, done: impl Fn(&[PushPhone]) -> bool) -> Vec<PushPhone> {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let phones = self.status(&self.desktop).await;
            if done(&phones) {
                return phones;
            }
            assert!(Instant::now() < deadline, "the status stayed {phones:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn set_switch(&self, on: bool) {
        self.desktop
            .call::<SettingsSet>(SettingsSetParams {
                key: SettingKey::NotificationsPush,
                value: json!(on),
            })
            .await
            .unwrap();
    }

    fn rows(&self) -> Vec<(String, String)> {
        let db = rusqlite::Connection::open(self.flow.daemon.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        let mut rows = db
            .prepare("SELECT device_id, token FROM push_tokens ORDER BY updated_at, device_id")
            .unwrap();
        rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

async fn until_banners(client: &TestClient, session: &str, n: usize) {
    let mut banners = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = banners.next().await else {
            panic!("the notifications topic ended");
        };
        let of_session = data
            .iter()
            .filter(|banner| banner.session_id.as_deref() == Some(session));
        if of_session.count() >= n {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_keeps_one_row_and_only_a_phone_registers() {
    let mut rig = Rig::start(&[]).await;
    let mut phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let device = phone.device_id.clone();
    assert_eq!(rig.rows(), [(device.clone(), TOKEN.to_owned())]);
    phone.register(NEXT_TOKEN).await;
    assert_eq!(rig.rows(), [(device.clone(), NEXT_TOKEN.to_owned())]);

    let token = json!({ "token": TOKEN });
    for client in [&rig.desktop, &rig.flow.daemon.connect().await] {
        for (method, params) in [("push.register", &token), ("push.unregister", &json!({}))] {
            let refused = server_error(
                client
                    .request(minicode_client::RawRequest {
                        method: method.to_owned(),
                        params: params.clone(),
                        command_id: None,
                        env: None,
                    })
                    .await,
            );
            assert_eq!(refused.code, ErrorCode::Forbidden, "{method}");
            assert_eq!(refused.reason.as_deref(), Some(PUSH_PHONE_ONLY), "{method}");
        }
    }

    for bad in [
        "",
        "nonsense",
        "ExponentPushToken[]",
        "ExpoPushToken[a b]",
        "ExpoPushToken[a",
    ] {
        let refused = phone
            .call("push.register", json!({ "token": bad }))
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::BadRequest, "{bad:?}");
    }
    let long = format!("ExponentPushToken[{}]", "x".repeat(300));
    let refused = phone
        .call("push.register", json!({ "token": long }))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    assert!(
        refused
            .message
            .ends_with(&format!("push_token_bytes=256, asked for {}", long.len())),
        "{}",
        refused.message
    );
    assert_eq!(rig.rows(), [(device.clone(), NEXT_TOKEN.to_owned())]);

    let mut second = rig.phone("second-phone-0123456789ab", NEXT_TOKEN).await;
    assert_eq!(
        rig.rows(),
        [(second.device_id.clone(), NEXT_TOKEN.to_owned())],
        "the token moved to the device that registered it last"
    );
    second.call("push.unregister", json!({})).await.unwrap();
    assert_eq!(rig.rows(), []);

    phone.register(TOKEN).await;
    rig.flow.daemon.stop();
    rig.flow.daemon.restart();
    assert_eq!(rig.rows(), [(device, TOKEN.to_owned())]);
    rig.desktop = rig.flow.daemon.connect_desktop(None).await;
    assert_eq!(rig.status(&rig.desktop).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_from_before_the_module_gets_the_table() {
    let mut rig = Rig::start(&[]).await;
    rig.set_switch(false).await;
    rig.flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(rig.flow.daemon.data("db/host.db")).unwrap();
        db.execute_batch("DROP TABLE push_tokens; DELETE FROM _migrations WHERE module = 'push';")
            .unwrap();
    }
    rig.flow.daemon.restart();
    rig.desktop = rig.flow.daemon.connect_desktop(None).await;
    let output = rig.flow.daemon.cli(&["push", "status"]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "phone alerts: off\nno phones registered\n",
        "the settings survived"
    );
    rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    assert_eq!(rig.rows().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_is_scoped_by_app_and_carries_no_token() {
    let rig = Rig::start(&[]).await;
    let daemon = &rig.flow.daemon;
    let mine = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let mut bot = Phone::pair(daemon, "bot-phone-key-0123456789", MINIBOT).await;
    let params = json!({ "token": BOT_TOKEN, "app": "minicode" });
    bot.call("push.register", params).await.unwrap();

    let ids = |phones: &[PushPhone]| -> Vec<String> {
        phones.iter().map(|phone| phone.device_id.clone()).collect()
    };
    let listed = ids(&rig.status(&rig.desktop).await);
    assert_eq!(listed, [mine.device_id.as_str()]);
    let bot_desktop = daemon.connect_app(MINIBOT).await;
    assert_eq!(
        ids(&rig.status(&bot_desktop).await),
        [bot.device_id.clone()]
    );

    let options = ClientOptions {
        id: "terminal".to_owned(),
        kind: ClientKind::Cli,
        name: "terminal".to_owned(),
        app: None,
        device: None,
        version: None,
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    };
    let terminal = TestClient::connect(Endpoint::Socket(daemon.endpoint().socket), options)
        .await
        .unwrap();
    let every = rig.status(&terminal).await;
    assert_eq!(every.len(), 2, "{every:?}");
    let asked = terminal
        .call::<PushStatus>(PushStatusParams { app: Some(MINIBOT) })
        .await
        .unwrap();
    assert_eq!(ids(&asked.phones), [bot.device_id.as_str()]);
    let refused = rig
        .desktop
        .call::<PushStatus>(PushStatusParams { app: Some(MINIBOT) })
        .await;
    assert_eq!(server_error(refused).code, ErrorCode::Forbidden);

    let raw = terminal
        .request(minicode_client::RawRequest {
            method: "push.status".to_owned(),
            params: json!({}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let text = raw.to_string();
    for token in [TOKEN, BOT_TOKEN] {
        assert!(!text.contains(token), "push.status carries {token}: {text}");
    }
    let phones = raw["phones"].as_array().expect("a phones list");
    let mut listed: Vec<&str> = phones
        .iter()
        .map(|phone| phone["deviceId"].as_str().expect("a device id"))
        .collect();
    listed.sort_unstable();
    let mut both = [mine.device_id.as_str(), bot.device_id.as_str()];
    both.sort_unstable();
    assert_eq!(listed, both, "{text}");
    let documented = [
        "deviceId",
        "name",
        "app",
        "updatedAt",
        "alerts",
        "lastError",
    ];
    for phone in phones {
        let fields = phone.as_object().expect("a phone object");
        assert!(
            fields
                .keys()
                .all(|field| documented.contains(&field.as_str())),
            "a phone carries only its documented fields: {text}"
        );
        assert_eq!(phone["name"], "phone", "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn status_through_the_gateway_is_the_viewed_machines() {
    let rig = Rig::start(&[]).await;
    let daemon = &rig.flow.daemon;
    let remote_env = rig.desktop.welcome().environment_id.clone();
    let mine = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let mut bot = Phone::pair(daemon, "bot-phone-key-0123456789", MINIBOT).await;
    bot.register(BOT_TOKEN).await;
    let (_tools, local) = bridged_to(daemon, &remote_env);
    let desktop = gateway_desktop(&local).await;
    until_connected(&desktop).await;
    let answer = desktop
        .request(minicode_client::RawRequest {
            method: "push.status".to_owned(),
            params: json!({}),
            command_id: None,
            env: Some(remote_env),
        })
        .await
        .unwrap();
    assert_eq!(
        answer["phones"].as_array().map(Vec::len),
        Some(1),
        "{answer}"
    );
    assert_eq!(answer["phones"][0]["deviceId"], mine.device_id, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settled_turn_posts_one_alert_with_only_title_and_status() {
    let mut rig = Rig::start(&["flow/turn.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    rig.ok_ticket();
    let session = rig.turn(&rig.desktop, "1", "Say hello").await;
    let posts = rig.posts(1).await;
    assert_eq!(
        posts[0],
        json!({
            "to": TOKEN,
            "title": "Say hello",
            "body": "Finished",
            "sound": "default",
            "data": {
                "environmentId": rig.desktop.welcome().environment_id,
                "sessionId": session,
                "status": "finished",
            },
            "mutableContent": true,
            "priority": "high",
            "collapseId": session,
        })
    );
    assert!(
        !rig.provider.bodies(SEND)[0].contains("Hello, world"),
        "the reply reached the alert"
    );
    let folder = rig.flow.daemon.data("logs");
    crate::support::logs::wait_in_folder(&folder, "push.sent", |_| true);
    rig.flow.daemon.stop();
    let logs = crate::support::logs::read_folder(&folder);
    let text = logs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("PushToken"), "a token in the log");
    assert!(!text.contains("Say hello"), "a title in the log");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_says_failed_and_a_stopped_turn_posts_nothing() {
    let rig = Rig::start(&[
        "claude/04-interrupt.jsonl",
        "claude/07-rate-limit-429.jsonl",
    ])
    .await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let project = rig.flow.open_project(&rig.desktop).await;
    let stopped = create(&rig.desktop, "create-stopped", &project).await;
    let mut follower = Follower::new(&rig.desktop, &stopped).await;
    send(&rig.desktop, "send-stopped", &stopped, "Hello")
        .await
        .unwrap();
    follower
        .until("the turn shows its text", |value| {
            !super::texts(value, "assistant").is_empty()
        })
        .await;
    super::command::<SessionsCancel>(
        &rig.desktop,
        "stop",
        serde_json::to_value(SessionCancelParams {
            session_id: stopped.clone(),
            run_id: None,
            agents: None,
            app: None,
        })
        .unwrap(),
    )
    .await
    .unwrap();
    follower.until("the turn stops", idle).await;

    let failed = rig.turn(&rig.desktop, "failed", "Hello").await;
    let posts = rig.posts(1).await;
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["body"], "Failed");
    assert_eq!(posts[0]["data"]["sessionId"], failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_posts_its_status_word() {
    let rig = Rig::start(&["flow/approval.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let project = rig.flow.open_project(&rig.desktop).await;
    let session = create(&rig.desktop, "create-1", &project).await;
    let mut follower = Follower::new(&rig.desktop, &session).await;
    send(&rig.desktop, "send-1", &session, "List the files")
        .await
        .unwrap();
    follower
        .until("the permission request", |value| {
            pending_approval(value).is_some()
        })
        .await;
    let posts = rig.posts(1).await;
    assert_eq!(posts[0]["body"], "Needs your approval");
    assert_eq!(posts[0]["data"]["sessionId"], session);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_of_another_app_posts_nothing() {
    let rig = Rig::start(&["flow/turn.jsonl", "flow/turn.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let bot_desktop = rig.flow.daemon.connect_app(MINIBOT).await;
    rig.turn(&bot_desktop, "bot", "Say hello").await;
    let session = rig.turn(&rig.desktop, "mine", "Say hello").await;
    let posts = rig.posts(1).await;
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["data"]["sessionId"], session);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_inserted_while_the_switch_is_off_never_posts() {
    let rig = Rig::start(&["flow/turn.jsonl", "flow/turn.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    rig.set_switch(false).await;
    rig.turn(&rig.desktop, "off", "Say hello").await;
    rig.set_switch(true).await;
    let session = rig.turn(&rig.desktop, "on", "Say hello").await;
    let posts = rig.posts(1).await;
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["data"]["sessionId"], session);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_device_gets_no_post_and_loses_its_row() {
    let rig = Rig::start(&["flow/turn.jsonl"]).await;
    let phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let device = phone.device_id.clone();
    drop(phone);
    rig.desktop
        .call::<AuthDevicesRevoke>(DeviceRevokeParams { device_id: device })
        .await
        .unwrap();
    assert_eq!(rig.status(&rig.desktop).await, [], "gone from the status");
    assert_eq!(rig.rows().len(), 1, "kept until the next send");
    rig.turn(&rig.desktop, "1", "Say hello").await;
    let deadline = Instant::now() + DAEMON_WAIT;
    while !rig.rows().is_empty() {
        assert!(Instant::now() < deadline, "the row stayed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(rig.provider.bodies(SEND), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn tickets_reach_the_phones_row() {
    let scenarios = ["flow/turn.jsonl", "flow/turn.jsonl", "flow/turn.jsonl"];
    let rig = Rig::start(&scenarios).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    rig.answer(json!({ "status": "error", "details": { "error": "InvalidCredentials" } }));
    rig.turn(&rig.desktop, "1", "Say hello").await;
    let phones = rig
        .until_status(|phones| phones[0].last_error.is_some())
        .await;
    assert_eq!(phones[0].last_error.as_deref(), Some("InvalidCredentials"));

    rig.ok_ticket();
    rig.turn(&rig.desktop, "2", "Say hello").await;
    rig.until_status(|phones| phones[0].last_error.is_none())
        .await;

    rig.answer(json!({ "status": "error", "details": { "error": "DeviceNotRegistered" } }));
    rig.turn(&rig.desktop, "3", "Say hello").await;
    rig.until_status(<[PushPhone]>::is_empty).await;
    assert_eq!(rig.rows(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_alert_keeps_what_its_row_was_when_inserted() {
    let scenarios = [
        "flow/turn.jsonl",
        "claude/07-rate-limit-429.jsonl",
        "flow/turn.jsonl",
        "flow/turn.jsonl",
    ];
    let rig = Rig::start(&scenarios).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let mut bot = Phone::pair(&rig.flow.daemon, "bot-phone-key-0123456789", MINIBOT).await;
    bot.register(BOT_TOKEN).await;
    let bot_desktop = rig.flow.daemon.connect_app(MINIBOT).await;
    rig.provider.hold();
    let first = rig.turn(&rig.desktop, "held", "Say hello").await;
    rig.posts(1).await;

    let project = rig.flow.open_project(&rig.desktop).await;
    let session = create(&rig.desktop, "create-advancing", &project).await;
    send(&rig.desktop, "send-failing", &session, "First")
        .await
        .unwrap();
    until_banners(&rig.desktop, &session, 1).await;
    send(&rig.desktop, "send-settling", &session, "Say hello")
        .await
        .unwrap();
    until_banners(&rig.desktop, &session, 2).await;
    let bot_session = rig.turn(&bot_desktop, "bot", "Say hello").await;
    rig.provider.release();

    let posts = rig.posts(4).await;
    let seen: Vec<(&str, &str, &str)> = posts
        .iter()
        .map(|post| {
            (
                post["to"].as_str().unwrap(),
                post["data"]["sessionId"].as_str().unwrap(),
                post["body"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (TOKEN, first.as_str(), "Finished"),
            (TOKEN, session.as_str(), "Failed"),
            (TOKEN, session.as_str(), "Finished"),
            (BOT_TOKEN, bot_session.as_str(), "Finished"),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktops_claim_is_the_same_with_a_phone_registered() {
    let rig = Rig::start(&["flow/turn.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let mut banners = rig
        .desktop
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    rig.ok_ticket();
    rig.turn(&rig.desktop, "1", "Say hello").await;
    rig.posts(1).await;
    let pending: Vec<Notification> = loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = banners.next().await else {
            panic!("the notifications topic ended");
        };
        if !data.is_empty() {
            break data;
        }
    };
    let claimed = rig
        .desktop
        .call::<NotificationsClaim>(NotificationsClaimParams {
            ids: vec![pending[0].id.clone()],
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1, "{claimed:?}");
    assert_eq!(claimed[0].kind, NotificationKind::Finished);
}

#[derive(Default)]
struct Heard(Mutex<Vec<InsertedNotification>>);

impl NotificationSink for Heard {
    fn inserted(&self, event: InsertedNotification) {
        self.0.lock().unwrap().push(event);
    }
}

#[tokio::test]
async fn the_sink_hears_each_new_row_with_an_app_once() {
    let sandbox = Sandbox::new();
    let store = Store::open(
        &sandbox.root().join("host.db"),
        &[
            ModuleSchema {
                id: "settings",
                schema: SettingsModule::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "notifications",
                schema: NotificationsModule::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let settings = SettingsService::new(store.clone(), Clock::system(), Default::default());
    let heard = Arc::new(Heard::default());
    let service = NotificationService::new(
        store,
        Clock::system(),
        settings,
        minicode_harness::api::HarnessRegistry::new([]),
    )
    .with_sink(Arc::clone(&heard) as Arc<dyn NotificationSink>);
    let row = |id: &str, app: Option<AppId>| NewNotification {
        id: Some(id.to_owned()),
        kind: NotificationKind::Approval,
        session_id: Some(minicode_kernel::SessionId("session".to_owned())),
        project_id: None,
        category: NotificationCategory::AgentInput,
        title: "Title".to_owned(),
        body: None,
        occurred_at: None,
        app,
    };
    service.notify(row("once", Some(MINIBOT))).await.unwrap();
    service.notify(row("once", Some(MINIBOT))).await.unwrap();
    service.notify(row("notice", None)).await.unwrap();
    service.committed();
    let heard = heard.0.lock().unwrap();
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].row.id, "once");
    assert_eq!(heard[0].app, MINIBOT);
    assert!(!heard[0].failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_over_a_background_command_alerts_the_phone_once() {
    let rig = Rig::start(&["flow/background-wake.jsonl"]).await;
    let _phone = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    rig.ok_ticket();
    let session = rig.turn(&rig.desktop, "1", "Run it").await;
    Follower::new(&rig.desktop, &session)
        .await
        .until("the wake turn settles", |value| {
            idle(value)
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::User(user) if user.wake.is_some()))
        })
        .await;
    let posts = rig.posts(1).await;
    assert_eq!(posts[0]["body"], "Finished");
    let folder = rig.flow.daemon.data("logs");
    crate::support::logs::wait_in_folder(&folder, "push.sent", |_| true);
    assert_eq!(rig.provider.bodies(SEND).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_phone_gets_only_the_alerts_it_asked_for() {
    let rig = Rig::start(&["flow/turn.jsonl"]).await;
    let mut quiet = Phone::pair(
        &rig.flow.daemon,
        "quiet-key-0123456789abcdef",
        AppId::MINICODE,
    )
    .await;
    quiet
        .call(
            "push.register",
            json!({ "token": "ExponentPushToken[quiet]", "alerts": { "finished": false } }),
        )
        .await
        .unwrap();
    let _loud = rig.phone("loud-key-0123456789abcdefg", TOKEN).await;
    rig.ok_ticket();
    rig.turn(&rig.desktop, "1", "Say hi").await;
    let posts = rig.posts(1).await;
    assert_eq!(posts[0]["to"], TOKEN);
    let phones = rig.until_status(|phones| phones.len() == 2).await;
    let quiet = phones
        .iter()
        .find(|phone| phone.alerts != PushAlerts::default());
    assert!(quiet.is_some_and(|phone| !phone.alerts.finished && phone.alerts.attention));
    assert_eq!(rig.provider.bodies(SEND).len(), 1);
}

async fn until_offline(client: &TestClient, device_id: &str) {
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        let listed = client
            .call::<minicode_protocol::auth::AuthDevicesList>(
                minicode_protocol::backend::NoParams {},
            )
            .await
            .unwrap();
        let online = listed
            .devices
            .iter()
            .any(|device| device.device_id == device_id && device.online);
        if !online {
            return;
        }
        assert!(Instant::now() < deadline, "the device stayed online");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_nudges_the_phone_whose_app_is_closed() {
    let rig = Rig::start(&["flow/turn.jsonl"]).await;
    let _open = rig.phone("phone-key-0123456789abcdef", TOKEN).await;
    let closed = rig.phone("phone-key-fedcba9876543210", NEXT_TOKEN).await;
    let closed_id = closed.device_id.clone();
    drop(closed);
    until_offline(&rig.desktop, &closed_id).await;
    for _ in 0..3 {
        rig.ok_ticket();
    }
    rig.turn(&rig.desktop, "1", "Say hello").await;
    let deadline = Instant::now() + DAEMON_WAIT;
    let nudges = loop {
        let posts = rig.posts(0).await;
        let nudges: Vec<Value> = posts
            .into_iter()
            .filter(|post| post.get("contentAvailable").is_some())
            .collect();
        if !nudges.is_empty() {
            break nudges;
        }
        assert!(Instant::now() < deadline, "no nudge arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        nudges,
        [json!({
            "to": NEXT_TOKEN,
            "data": { "environmentId": rig.desktop.welcome().environment_id, "refresh": "widgets" },
            "contentAvailable": true,
            "priority": "normal",
        })]
    );
}
