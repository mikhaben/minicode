use std::collections::VecDeque;
use std::io::Write;

use async_trait::async_trait;
use serde_json::Value;
use tracing_subscriber::fmt::MakeWriter;

use minicode_kernel::error::ErrorCode;
use minicode_kernel::{ClientId, ManualClock};
use minicode_platform::store::ModuleSchema;
use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::settings::SettingChange;
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::settings::{SettingsModule, SettingsService};
use minicode_runtime::{ClientInfo, Module, Via};

use super::*;

const START_MS: i64 = 1_000_000_000;
const PHONE: &str = "phone";
const TOKEN: &str = "ExponentPushToken[old]";

enum Answer {
    Outcome(HttpOutcome),
    Held(HttpOutcome),
}

struct Post {
    at: Duration,
    body: Value,
}

struct FakeHttp {
    began: Instant,
    script: Mutex<VecDeque<Answer>>,
    posts: Mutex<Vec<Post>>,
    arrived: Notify,
    release: Notify,
}

#[async_trait]
impl HttpClient for FakeHttp {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        let body = serde_json::from_slice(req.body.as_deref().unwrap()).unwrap();
        self.posts.lock().unwrap().push(Post {
            at: self.began.elapsed(),
            body,
        });
        self.arrived.notify_one();
        let answer = self.script.lock().unwrap().pop_front();
        Ok(match answer {
            Some(Answer::Outcome(outcome)) => outcome,
            Some(Answer::Held(outcome)) => {
                self.release.notified().await;
                outcome
            }
            None => ticket(serde_json::json!({ "status": "ok", "id": "t" })),
        })
    }
}

fn response(status: u16, body: Value) -> HttpOutcome {
    HttpOutcome::Response {
        status,
        body: Bytes::from(body.to_string()),
        headers: Vec::new(),
    }
}

fn ticket(data: Value) -> HttpOutcome {
    response(200, serde_json::json!({ "data": data }))
}

fn error_ticket(code: &str) -> HttpOutcome {
    ticket(serde_json::json!({ "status": "error", "details": { "error": code } }))
}

#[derive(Default)]
struct FakeDirectory {
    gone: Mutex<Vec<String>>,
    failing: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct FakeFreshness {
    stale: std::sync::atomic::AtomicBool,
    failing: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl RowFreshness for FakeFreshness {
    async fn current(&self, _: &Notification) -> Result<bool, BackendError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(BackendError::new(ErrorCode::Internal, "no sessions"));
        }
        Ok(!self.stale.load(std::sync::atomic::Ordering::SeqCst))
    }
}

#[async_trait]
impl DeviceDirectory for FakeDirectory {
    async fn name(&self, device_id: &str) -> Result<Option<String>, BackendError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(BackendError::new(ErrorCode::Internal, "no directory"));
        }
        let gone = self.gone.lock().unwrap().iter().any(|id| id == device_id);
        Ok((!gone).then(|| "the phone".to_owned()))
    }
}

async fn clock_held<T>(work: impl Future<Output = T>) -> T {
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let hold = tokio::task::spawn_blocking(move || finished.recv());
    let value = work.await;
    drop(done);
    hold.await.unwrap().unwrap_err();
    value
}

struct Harness {
    _dir: tempfile::TempDir,
    store: Store,
    clock: ManualClock,
    clients: Clients,
    settings: SettingsService,
    http: Arc<FakeHttp>,
    directory: Arc<FakeDirectory>,
    freshness: Arc<FakeFreshness>,
    service: PushService,
    stop: CancellationToken,
    job: Option<tokio::task::JoinHandle<()>>,
}

impl Harness {
    async fn idle(script: Vec<Answer>) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[
                ModuleSchema {
                    id: "settings",
                    schema: SettingsModule::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "push",
                    schema: crate::SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        let clock = ManualClock::new(START_MS);
        let settings = SettingsService::new(store.clone(), clock.clock(), Default::default());
        let clients = Clients::new();
        let http = Arc::new(FakeHttp {
            began: Instant::now(),
            script: Mutex::new(script.into()),
            posts: Mutex::default(),
            arrived: Notify::new(),
            release: Notify::new(),
        });
        let directory = Arc::new(FakeDirectory::default());
        let service = PushService::new(PushDeps {
            store: store.clone(),
            clock: clock.clock(),
            settings: settings.subscribe().await.unwrap().1,
            http: Arc::clone(&http) as Arc<dyn HttpClient>,
            clients: clients.clone(),
            directory: Arc::clone(&directory) as Arc<dyn DeviceDirectory>,
        });
        service
            .register(
                PHONE.to_owned(),
                AppId::MINICODE,
                TOKEN.to_owned(),
                PushAlerts::default(),
            )
            .await
            .unwrap();
        Harness {
            _dir: dir,
            store,
            clock,
            clients,
            settings,
            http,
            directory,
            freshness: Arc::default(),
            service,
            stop: CancellationToken::new(),
            job: None,
        }
    }

    async fn start(script: Vec<Answer>) -> Harness {
        let mut harness = Harness::idle(script).await;
        harness.run();
        harness
    }

    fn run(&mut self) {
        let (service, stop) = (self.service.clone(), self.stop.clone());
        let freshness = Arc::clone(&self.freshness) as Arc<dyn RowFreshness>;
        self.job = Some(tokio::spawn(async move {
            service.run("environment".to_owned(), freshness, stop).await;
        }));
    }

    fn finished(&self, session: &str) {
        self.service.enqueue(PushEvent {
            row: Notification {
                id: format!("finished:{session}"),
                kind: NotificationKind::Finished,
                session_id: Some(session.to_owned()),
                project_id: None,
                category: None,
                title: "Title".to_owned(),
                body: None,
                created_at: self.clock.clock().now_ms(),
                acknowledged_at: None,
                opened_at: None,
                open_consumed_at: None,
            },
            app: AppId::MINICODE,
            failed: false,
            background_running: false,
            alert_text: None,
        });
    }

    fn desktop(&self, app: AppId, focused_at: i64) -> ClientId {
        let id = ClientId(format!("desktop-{app}"));
        self.clients
            .add(ClientInfo {
                id: id.clone(),
                kind: ClientKind::Desktop,
                name: "desktop".to_owned(),
                app: Some(app),
                features: Vec::new(),
                connected_at: 1,
                focused_at: None,
                window: None,
                via: Via::Socket,
                device: None,
            })
            .unwrap();
        self.clients.focus(&id, "main".to_owned(), focused_at);
        id
    }

    async fn set_switch(&self, on: bool) {
        clock_held(self.settings.set(SettingChange::NotificationsPush(on)))
            .await
            .unwrap();
    }

    async fn posted(&self, n: usize) {
        while self.http.posts.lock().unwrap().len() < n {
            self.http.arrived.notified().await;
        }
    }

    fn posts(&self) -> Vec<(u64, String)> {
        self.http
            .posts
            .lock()
            .unwrap()
            .iter()
            .map(|post| {
                (
                    post.at.as_secs(),
                    post.body["to"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    async fn drain(&self) {
        tokio::time::sleep(Duration::from_secs(600)).await;
    }

    async fn row(&self) -> Option<(String, Option<String>)> {
        self.store
            .read(|conn| {
                use rusqlite::OptionalExtension;
                Ok(conn
                    .query_row(
                        "SELECT token, last_error FROM push_tokens WHERE device_id = 'phone'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?)
            })
            .await
            .unwrap()
    }

    async fn until_row(&self, expected: Option<(&str, Option<&str>)>) {
        let expected = expected.map(|(token, error)| (token.to_owned(), error.map(str::to_owned)));
        for _ in 0..10_000 {
            if self.row().await == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(self.row().await, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn a_recent_focus_delays_the_post_until_it_is_two_minutes_old() {
    let harness = Harness::start(Vec::new()).await;
    harness.desktop(AppId::MINICODE, START_MS - 60_000);
    harness.finished("s1");
    harness.posted(1).await;
    assert_eq!(harness.posts(), [(60, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_row_that_went_stale_while_it_waited_never_posts() {
    let harness = Harness::start(Vec::new()).await;
    harness.desktop(AppId::MINICODE, START_MS - 60_000);
    harness.finished("s1");
    harness
        .freshness
        .stale
        .store(true, std::sync::atomic::Ordering::SeqCst);
    harness.drain().await;
    assert_eq!(harness.posts(), []);
}

#[tokio::test(start_paused = true)]
async fn a_failed_freshness_read_still_posts() {
    let harness = Harness::start(Vec::new()).await;
    harness.desktop(AppId::MINICODE, START_MS - 60_000);
    harness.finished("s1");
    harness
        .freshness
        .failing
        .store(true, std::sync::atomic::Ordering::SeqCst);
    harness.posted(1).await;
    assert_eq!(harness.posts(), [(60, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_newer_row_replaces_its_sessions_waiting_row_only() {
    let harness = Harness::start(Vec::new()).await;
    harness.desktop(AppId::MINICODE, START_MS - 60_000);
    harness.finished("s1");
    harness.finished("s2");
    tokio::time::sleep(Duration::from_secs(1)).await;
    harness.finished("s1");
    harness.drain().await;
    let mut sessions: Vec<String> = harness
        .http
        .posts
        .lock()
        .unwrap()
        .iter()
        .map(|post| post.body["data"]["sessionId"].as_str().unwrap().to_owned())
        .collect();
    sessions.sort();
    assert_eq!(sessions, ["s1", "s2"]);
}

#[tokio::test(start_paused = true)]
async fn a_toggle_turned_off_stops_the_retry() {
    let harness = with_a_retry_due().await;
    let off = PushAlerts {
        finished: false,
        ..PushAlerts::default()
    };
    let register =
        harness
            .service
            .register(PHONE.to_owned(), AppId::MINICODE, TOKEN.to_owned(), off);
    clock_held(register).await.unwrap();
    harness.drain().await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_focus_after_the_insert_means_no_post_ever() {
    let harness = Harness::start(Vec::new()).await;
    let desktop = harness.desktop(AppId::MINICODE, START_MS - 60_000);
    harness.finished("s1");
    for seconds in [10, 40, 70, 100] {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let now = START_MS + seconds * 1000;
        harness.clients.focus(&desktop, "main".to_owned(), now);
    }
    harness.drain().await;
    assert_eq!(harness.posts(), []);
}

#[tokio::test(start_paused = true)]
async fn another_apps_focus_does_not_delay_the_post() {
    let harness = Harness::start(Vec::new()).await;
    harness.desktop(AppId::new("minibot"), START_MS - 1_000);
    harness.finished("s1");
    harness.posted(1).await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn network_failures_retry_twice_on_the_schedule() {
    let failures = [
        HttpOutcome::Declined("no route".to_owned()),
        HttpOutcome::Ambiguous("cut off".to_owned()),
        response(429, Value::Null),
        response(503, Value::Null),
        error_ticket("MessageRateExceeded"),
    ];
    for failure in failures {
        let script = (0..4).map(|_| Answer::Outcome(failure.clone())).collect();
        let harness = Harness::start(script).await;
        harness.finished("s1");
        harness.drain().await;
        let token = || TOKEN.to_owned();
        assert_eq!(
            harness.posts(),
            [(0, token()), (5, token()), (35, token())],
            "{failure:?}"
        );
        assert_eq!(harness.row().await, Some((token(), None)), "{failure:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn other_failures_are_not_retried() {
    for failure in [
        response(400, serde_json::json!({ "errors": [] })),
        response(200, serde_json::json!({ "nothing": true })),
    ] {
        let harness = Harness::start(vec![Answer::Outcome(failure.clone())]).await;
        harness.finished("s1");
        harness.drain().await;
        assert_eq!(harness.posts(), [(0, TOKEN.to_owned())], "{failure:?}");
        assert_eq!(
            harness.row().await,
            Some((TOKEN.to_owned(), None)),
            "{failure:?}"
        );
    }
}

async fn with_a_retry_due() -> Harness {
    let failure = HttpOutcome::Declined("no route".to_owned());
    let harness = Harness::start(vec![Answer::Outcome(failure)]).await;
    harness.finished("s1");
    harness.posted(1).await;
    harness
}

#[tokio::test(start_paused = true)]
async fn the_switch_turned_off_stops_a_pending_retry() {
    let harness = with_a_retry_due().await;
    harness.set_switch(false).await;
    harness.drain().await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_row_inserted_while_the_switch_is_off_never_posts() {
    let mut harness = Harness::idle(Vec::new()).await;
    harness.set_switch(false).await;
    harness.finished("off");
    harness.set_switch(true).await;
    harness.finished("on");
    harness.run();
    harness.posted(1).await;
    harness.drain().await;
    let posts = harness.http.posts.lock().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].body["data"]["sessionId"], "on");
}

#[tokio::test(start_paused = true)]
async fn an_unregister_stops_a_pending_retry() {
    let harness = with_a_retry_due().await;
    clock_held(harness.service.unregister(PHONE.to_owned()))
        .await
        .unwrap();
    harness.drain().await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_device_removed_before_the_retry_gets_no_post_and_loses_its_row() {
    let harness = with_a_retry_due().await;
    harness
        .directory
        .gone
        .lock()
        .unwrap()
        .push(PHONE.to_owned());
    harness.until_row(None).await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_replaced_token_gets_the_retry_only_while_the_switch_is_on() {
    const NEW: &str = "ExponentPushToken[new]";
    let replace = async |harness: &Harness| {
        let register = harness.service.register(
            PHONE.to_owned(),
            AppId::MINICODE,
            NEW.to_owned(),
            PushAlerts::default(),
        );
        clock_held(register).await.unwrap();
    };
    let harness = with_a_retry_due().await;
    replace(&harness).await;
    harness.posted(2).await;
    assert_eq!(
        harness.posts(),
        [(0, TOKEN.to_owned()), (5, NEW.to_owned())]
    );

    let harness = with_a_retry_due().await;
    replace(&harness).await;
    harness.set_switch(false).await;
    harness.drain().await;
    assert_eq!(harness.posts(), [(0, TOKEN.to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_failed_lookup_neither_posts_nor_deletes() {
    let harness = Harness::start(Vec::new()).await;
    harness
        .directory
        .failing
        .store(true, std::sync::atomic::Ordering::SeqCst);
    harness.finished("s1");
    harness.drain().await;
    assert_eq!(harness.posts(), []);
    assert_eq!(harness.row().await, Some((TOKEN.to_owned(), None)));
}

#[tokio::test(start_paused = true)]
async fn a_late_ticket_leaves_a_replaced_token_alone() {
    const NEW: &str = "ExponentPushToken[new]";
    for code in ["DeviceNotRegistered", "InvalidCredentials"] {
        let harness = Harness::start(vec![Answer::Held(error_ticket(code))]).await;
        harness.finished("s1");
        harness.posted(1).await;
        harness
            .service
            .register(
                PHONE.to_owned(),
                AppId::MINICODE,
                NEW.to_owned(),
                PushAlerts::default(),
            )
            .await
            .unwrap();
        harness.http.release.notify_one();
        harness.finished("s2");
        harness.posted(2).await;
        harness.until_row(Some((NEW, None))).await;
        assert_eq!(harness.posts()[1].1, NEW, "{code}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_ticket_error_is_the_phones_last_error_until_an_ok_ticket() {
    let harness = Harness::start(vec![
        Answer::Outcome(error_ticket("InvalidCredentials")),
        Answer::Outcome(error_ticket("SomethingNew")),
    ])
    .await;
    harness.finished("s1");
    harness
        .until_row(Some((TOKEN, Some("InvalidCredentials"))))
        .await;
    harness.finished("s2");
    harness.until_row(Some((TOKEN, Some("SomethingNew")))).await;
    harness.finished("s3");
    harness.until_row(Some((TOKEN, None))).await;
}

#[tokio::test(start_paused = true)]
async fn one_phones_failure_does_not_stop_the_others_post() {
    let refused = response(400, Value::Null);
    let harness = Harness::start(vec![Answer::Outcome(refused)]).await;
    harness
        .service
        .register(
            "phone-2".to_owned(),
            AppId::MINICODE,
            "ExpoPushToken[two]".to_owned(),
            PushAlerts::default(),
        )
        .await
        .unwrap();
    harness.finished("s1");
    harness.posted(2).await;
    let mut tokens: Vec<String> = harness.posts().into_iter().map(|(_, to)| to).collect();
    tokens.sort();
    assert_eq!(tokens, ["ExpoPushToken[two]", TOKEN]);
}

#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<u8>>>);

impl Write for Logged {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Logged {
    type Writer = Logged;

    fn make_writer(&'a self) -> Logged {
        self.clone()
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_its_oldest_and_logs_the_count() {
    let mut harness = Harness::idle(Vec::new()).await;
    let logged = Logged::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logged.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        for row in 0..=PUSH_QUEUE {
            harness.finished(&format!("s{row}"));
        }
    });
    let log = String::from_utf8(logged.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("push.queue_dropped"), "{log}");
    assert!(log.contains("dropped=1"), "{log}");
    harness.run();
    harness.posted(PUSH_QUEUE).await;
    harness.drain().await;
    let posts = harness.http.posts.lock().unwrap();
    assert_eq!(posts.len(), PUSH_QUEUE);
    assert_eq!(posts[0].body["data"]["sessionId"], "s1");
}

#[tokio::test(start_paused = true)]
async fn a_stop_during_a_request_ends_the_job_at_once() {
    let held = Answer::Held(response(200, Value::Null));
    let mut harness = Harness::start(vec![held]).await;
    harness.finished("s1");
    harness.posted(1).await;
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_request_has_the_contract_shape() {
    let alert = Alert {
        device_id: PHONE.to_owned(),
        app: AppId::MINICODE,
        title: "Title".to_owned(),
        body: "Finished".to_owned(),
        status: "finished",
        opens: super::super::decide::Opens::Session("s1".to_owned()),
        class: super::super::decide::AlertClass::Finished,
    };
    let request = request(&alert, TOKEN, "environment");
    assert_eq!(request.url, "https://exp.host/--/api/v2/push/send");
    assert_eq!(request.scheme, SchemePolicy::HttpsOnly);
    assert_eq!(request.timeout, Duration::from_secs(15));
    assert_eq!(request.max_bytes, Some(64 * 1024));
    let body: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "to": TOKEN,
            "title": "Title",
            "body": "Finished",
            "sound": "default",
            "data": { "environmentId": "environment", "sessionId": "s1", "status": "finished" },
            "mutableContent": true,
            "priority": "high",
            "collapseId": "s1",
        })
    );
}

impl Harness {
    fn body(&self, n: usize) -> (u64, Value) {
        let posts = self.http.posts.lock().unwrap();
        (posts[n].at.as_secs(), posts[n].body.clone())
    }

    fn attach_phone(&self, device: &str) -> u64 {
        self.clients
            .add(ClientInfo {
                id: ClientId(format!("mobile-{device}")),
                kind: ClientKind::Mobile,
                name: "phone".to_owned(),
                app: Some(AppId::MINICODE),
                features: Vec::new(),
                connected_at: 1,
                focused_at: None,
                window: None,
                via: Via::Socket,
                device: Some(device.to_owned()),
            })
            .unwrap()
            .incarnation
    }
}

#[tokio::test(start_paused = true)]
async fn a_change_nudges_at_once_with_data_only() {
    let mut harness = Harness::start(Vec::new()).await;
    harness.service.nudge(AppId::MINICODE);
    harness.posted(1).await;
    assert_eq!(
        harness.body(0),
        (
            0,
            serde_json::json!({
                "to": TOKEN,
                "data": { "environmentId": "environment", "refresh": "widgets" },
                "contentAvailable": true,
                "priority": "normal",
            })
        )
    );
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn changes_inside_the_window_nudge_once_when_it_ends() {
    let mut harness = Harness::start(Vec::new()).await;
    harness.service.nudge(AppId::MINICODE);
    harness.posted(1).await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(60)).await;
        harness.service.nudge(AppId::MINICODE);
    }
    harness.posted(2).await;
    tokio::time::sleep(Duration::from_secs(3 * 1200)).await;
    assert_eq!(
        harness.posts(),
        [(0, TOKEN.to_owned()), (1200, TOKEN.to_owned())]
    );
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn another_app_or_the_switch_off_nudges_nobody() {
    let mut harness = Harness::start(Vec::new()).await;
    harness.service.nudge(AppId::new("minibot"));
    harness.set_switch(false).await;
    harness.service.nudge(AppId::MINICODE);
    harness.drain().await;
    harness.set_switch(true).await;
    harness.service.nudge(AppId::MINICODE);
    harness.posted(1).await;
    assert_eq!(harness.posts().len(), 1);
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_phone_whose_app_is_attached_is_skipped() {
    let mut harness = Harness::start(Vec::new()).await;
    harness
        .service
        .register(
            "phone-2".to_owned(),
            AppId::MINICODE,
            "ExponentPushToken[two]".to_owned(),
            PushAlerts::default(),
        )
        .await
        .unwrap();
    let _ = harness.attach_phone(PHONE);
    harness.service.nudge(AppId::MINICODE);
    harness.posted(1).await;
    tokio::time::sleep(Duration::from_secs(3 * 1200)).await;
    assert_eq!(harness.posts(), [(0, "ExponentPushToken[two]".to_owned())]);
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_refused_nudge_still_starts_the_window() {
    let mut harness =
        Harness::start(vec![Answer::Outcome(error_ticket("InvalidCredentials"))]).await;
    harness.service.nudge(AppId::MINICODE);
    harness.posted(1).await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(60)).await;
        harness.service.nudge(AppId::MINICODE);
    }
    harness.posted(2).await;
    assert_eq!(
        harness.posts(),
        [(0, TOKEN.to_owned()), (1200, TOKEN.to_owned())]
    );
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_nudge_skipped_for_an_attached_app_goes_when_the_window_ends() {
    let mut harness = Harness::start(Vec::new()).await;
    let incarnation = harness.attach_phone(PHONE);
    harness.service.nudge(AppId::MINICODE);
    tokio::time::sleep(Duration::from_secs(60)).await;
    harness
        .clients
        .remove(&ClientId(format!("mobile-{PHONE}")), incarnation);
    harness.posted(1).await;
    assert_eq!(harness.posts(), [(1200, TOKEN.to_owned())]);
    harness.stop.cancel();
    harness.job.take().unwrap().await.unwrap();
}
