use minicode_client::Step;
use minicode_kernel::Clock;
use minicode_notifications::NotificationsModule;
use minicode_notifications::service::{NewNotification, NotificationService};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::AppId;
use minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsConsumeOpen, NotificationsConsumeOpenParams,
    NotificationsOpen, NotificationsOpenParams, NotificationsTopic, NotificationsTopicParams,
};
use minicode_protocol::sessions::{Block, HostProject, HostSession, SessionsQueue};
use minicode_protocol::settings::NotificationCategory;
use minicode_runtime::Module;
use minicode_runtime::settings::{SettingsModule, SettingsService};
use serde_json::json;

use super::{Flow, Follower, command, create, idle, send, summary, texts};
use crate::support::daemon::{TestClient, TestSubscription, wait_for_file};

async fn banners(client: &TestClient) -> TestSubscription<NotificationsTopic> {
    client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap()
}

async fn claim(client: &TestClient, ids: Vec<String>) -> Vec<Notification> {
    client
        .call::<minicode_protocol::notifications::NotificationsClaim>(
            minicode_protocol::notifications::NotificationsClaimParams { ids, app: None },
        )
        .await
        .unwrap()
}

async fn until_pending(
    banners: &mut TestSubscription<NotificationsTopic>,
    done: impl Fn(&[Notification]) -> bool,
) -> Vec<Notification> {
    loop {
        let pending = match banners.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {other:?}"),
        };
        if done(&pending) {
            return pending;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_app_sees_its_own_banners_and_every_notice() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let minicode = flow.daemon.connect_desktop(None).await;
    let minibot = flow
        .daemon
        .connect_app(minicode_protocol::AppId::new("minibot"))
        .await;
    let (mut mine, mut theirs) = (banners(&minicode).await, banners(&minibot).await);
    rusqlite::Connection::open(flow.daemon.data("db/host.db"))
        .unwrap()
        .execute(
            "INSERT INTO notifications (id, kind, category, title, created_at) \
             VALUES ('notice', 'account', 'agentInput', 'Claude account needs attention', 1)",
            [],
        )
        .unwrap();
    minibot
        .call::<minicode_protocol::backend::ClientFocus>(
            minicode_protocol::backend::ClientFocusParams {
                window: "main".to_owned(),
            },
        )
        .await
        .unwrap();
    let project = flow.open_project(&minicode).await;
    let session = create(&minicode, "create-1", &project).await;
    let mut follower = Follower::new(&minicode, &session).await;
    send(&minicode, "send-1", &session, "Say hi").await.unwrap();
    follower.until("the turn settles", idle).await;
    let ids = |pending: &[Notification]| -> Vec<String> {
        pending.iter().map(|banner| banner.id.clone()).collect()
    };
    let listed = until_pending(&mut mine, |pending| pending.len() == 2).await;
    let banner = listed
        .iter()
        .find(|notification| notification.id != "notice")
        .unwrap()
        .id
        .clone();
    let bot_list = until_pending(&mut theirs, |pending| !pending.is_empty()).await;
    assert_eq!(ids(&bot_list), ["notice"]);

    assert!(claim(&minibot, vec![banner.clone()]).await.is_empty());
    let open = minibot
        .call::<NotificationsOpen>(NotificationsOpenParams {
            id: banner.clone(),
            app: None,
        })
        .await;
    let Err(minicode_client::CallError::Server(error)) = open else {
        panic!("another app's banner opened: {open:?}");
    };
    assert_eq!(error.message, format!("Notification {banner} not found"));
    let claimed = claim(&minicode, vec![banner.clone(), "notice".to_owned()]).await;
    assert_eq!(ids(&claimed).len(), 2, "{claimed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_notice_one_app_claimed_or_opened_still_reaches_the_other_app() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let minicode = flow.daemon.connect_desktop(None).await;
    let minibot = flow
        .daemon
        .connect_app(minicode_protocol::AppId::new("minibot"))
        .await;
    rusqlite::Connection::open(flow.daemon.data("db/host.db"))
        .unwrap()
        .execute_batch(
            "INSERT INTO notifications (id, kind, category, title, created_at) VALUES \
             ('claimed', 'account', 'agentInput', 'Claude account needs attention', 1), \
             ('opened', 'account', 'agentInput', 'Codex account needs attention', 2)",
        )
        .unwrap();

    assert_eq!(claim(&minicode, vec!["claimed".to_owned()]).await.len(), 1);
    minicode
        .call::<NotificationsOpen>(NotificationsOpenParams {
            id: "opened".to_owned(),
            app: None,
        })
        .await
        .unwrap();
    let consumed = minicode
        .call::<NotificationsConsumeOpen>(NotificationsConsumeOpenParams {
            app: None,
            ids: vec!["opened".to_owned()],
        })
        .await
        .unwrap();
    assert_eq!(consumed.len(), 1, "{consumed:?}");
    let mine = until_pending(&mut banners(&minicode).await, |_| true).await;
    assert!(mine.is_empty(), "{mine:?}");

    let pending = until_pending(&mut banners(&minibot).await, |_| true).await;
    let mut ids: Vec<_> = pending.iter().map(|banner| banner.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["claimed", "opened"], "{pending:?}");
    assert!(
        pending
            .iter()
            .all(|banner| banner.acknowledged_at.is_none() && banner.opened_at.is_none()),
        "{pending:?}"
    );
    let claimed = claim(&minibot, vec!["claimed".to_owned(), "opened".to_owned()]).await;
    assert_eq!(claimed.len(), 2, "{claimed:?}");
    assert!(
        claim(&minibot, vec!["claimed".to_owned()]).await.is_empty(),
        "an app claimed one account notice twice"
    );
    assert!(
        claim(&minicode, vec!["claimed".to_owned()])
            .await
            .is_empty(),
        "an app claimed one account notice twice"
    );
}

#[tokio::test]
async fn each_apps_unclaimed_banners_are_capped_apart_from_the_other_apps() {
    let sandbox = crate::support::sandbox::Sandbox::new();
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
    let service = NotificationService::new(
        store.clone(),
        Clock::system(),
        settings,
        minicode_harness::api::HarnessRegistry::new([]),
    );
    let (minicode, minibot) = (AppId::MINICODE, AppId::new("minibot"));
    let banner = |id: String, app: AppId| NewNotification {
        id: Some(id),
        kind: NotificationKind::Approval,
        session_id: None,
        project_id: None,
        category: NotificationCategory::AgentInput,
        title: "Title".to_owned(),
        body: None,
        occurred_at: None,
        app: Some(app),
    };
    for n in 0..100 {
        service
            .notify(banner(format!("a-{n:03}"), minicode))
            .await
            .unwrap();
    }
    for n in 0..100 {
        service
            .notify(banner(format!("b-{n:03}"), minibot))
            .await
            .unwrap();
    }
    let unclaimed = |app: AppId| {
        let store = store.clone();
        async move {
            store
                .read(move |conn| {
                    Ok(conn.query_row(
                        "SELECT count(*) FROM notifications WHERE app = ?1 AND acknowledged_at IS NULL",
                        [app.as_str()],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap()
        }
    };
    assert_eq!(
        unclaimed(minicode).await,
        100,
        "the other app's banners used up this app's cap"
    );
    assert_eq!(unclaimed(minibot).await, 100);

    service
        .notify(banner("a-100".to_owned(), minicode))
        .await
        .unwrap();
    assert_eq!(
        unclaimed(minicode).await,
        100,
        "the cap no longer holds within one app"
    );
    assert_eq!(unclaimed(minibot).await, 100);
    let oldest = store
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT acknowledged_at IS NOT NULL FROM notifications WHERE id = 'a-000'",
                [],
                |row| row.get::<_, bool>(0),
            )?)
        })
        .await
        .unwrap();
    assert!(oldest, "the cap kept the app's newest banners");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_opened_banner_leaves_the_pending_list() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect_desktop(None).await;
    let mut banners = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    let mut pending = match banners.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the notifications topic opened with {other:?}"),
    };
    assert!(pending.is_empty(), "{pending:?}");
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hi").await.unwrap();
    follower.until("the turn settles", idle).await;
    while pending.is_empty() {
        pending = match banners.next().await {
            Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {other:?}"),
        };
    }
    let banner = pending[0].id.clone();
    client
        .call::<NotificationsOpen>(NotificationsOpenParams {
            id: banner.clone(),
            app: None,
        })
        .await
        .unwrap();
    let consumed = client
        .call::<NotificationsConsumeOpen>(NotificationsConsumeOpenParams {
            app: None,
            ids: vec![banner.clone()],
        })
        .await
        .unwrap();
    assert_eq!(consumed.len(), 1, "{consumed:?}");
    while pending.iter().any(|notification| notification.id == banner) {
        pending = match banners.next().await {
            Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {other:?}"),
        };
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_over_a_background_command_leaves_its_banner_to_the_wake() {
    let point = "flow.background_running";
    let flow = Flow::with_env(
        &["flow/background-wake.jsonl"],
        &[("MINICODE_TEST_PAUSE", point)],
    );
    let mut turn = BackgroundTurn::send(&flow).await;
    turn.settled_over_background_work(&flow, point).await;
    let (wake, finished) = turn.banners_once_the_wake_settles().await;
    assert_eq!(finished, [wake]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_holds_the_finished_banner_until_its_turn_settles() {
    let point = "flow.first_running";
    let flow = Flow::with_env(
        &["flow/queued-turn.jsonl"],
        &[("MINICODE_TEST_PAUSE", point)],
    );
    let turn = BackgroundTurn::send_text(&flow, "First").await;
    reached(&flow, point);
    let params = json!({ "sessionId": turn.session, "text": "Second", "followUp": "queue" });
    command::<SessionsQueue>(&turn.client, "queue-1", params)
        .await
        .unwrap();
    release(&flow, point);
    let (last, finished) = turn
        .banners_once("the queued turn settles", |value| {
            idle(value) && texts(value, "assistant") == ["One.", "Two."]
        })
        .await;
    assert_eq!(finished, [last]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_holds_the_finished_banner_until_its_wake_settles() {
    let point = "flow.subagent_running";
    let flow = Flow::with_env(
        &["flow/subagent-wake.jsonl"],
        &[("MINICODE_TEST_PAUSE", point)],
    );
    let mut turn = BackgroundTurn::send(&flow).await;
    turn.settled_over_background_work(&flow, point).await;
    let (wake, finished) = turn.banners_once_the_wake_settles().await;
    assert_eq!(finished, [wake]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_held_behind_a_settlement_takes_its_finished_banner() {
    let (job, held) = ("sessions.checkpoint.settle_job", "sessions.wake.held");
    let flow = Flow::with_env(
        &["claude/40-idle-then-wake.jsonl"],
        &[("MINICODE_TEST_PAUSE", &format!("{job},{held}"))],
    );
    let turn = BackgroundTurn::send(&flow).await;
    reached(&flow, job);
    reached(&flow, held);
    release(&flow, held);
    release(&flow, job);
    let (wake, finished) = turn.banners_once_the_wake_settles().await;
    assert_eq!(finished, [wake]);
}

struct BackgroundTurn {
    client: TestClient,
    project: HostProject,
    session: String,
    follower: Follower,
    banners: TestSubscription<NotificationsTopic>,
    pending: Vec<Notification>,
}

impl BackgroundTurn {
    async fn send(flow: &Flow) -> BackgroundTurn {
        BackgroundTurn::send_text(flow, "Run sleep in the background").await
    }

    async fn send_text(flow: &Flow, text: &str) -> BackgroundTurn {
        let client = flow.daemon.connect_desktop(None).await;
        let mut banners = client
            .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
            .await
            .unwrap();
        let pending = match banners.next().await {
            Step::Snapshot { data, .. } => data,
            other => panic!("the notifications topic opened with {other:?}"),
        };
        let project = flow.open_project(&client).await;
        let session = create(&client, "create-1", &project).await;
        let follower = Follower::new(&client, &session).await;
        send(&client, "send-1", &session, text).await.unwrap();
        BackgroundTurn {
            client,
            project,
            session,
            follower,
            banners,
            pending,
        }
    }

    async fn settled_over_background_work(&mut self, flow: &Flow, point: &str) -> String {
        self.follower
            .until("the turn settles over its background task", |value| {
                idle(value) && !value.session.background_tasks.is_empty()
            })
            .await;
        reached(flow, point);
        let first = self.banner().await;
        release(flow, point);
        first
    }

    async fn banner(&self) -> String {
        let turn = summary(&self.client, &self.project, &self.session)
            .await
            .latest_turn
            .expect("the session's latest turn")
            .run_id;
        format!("finished:{}:{turn}", self.session)
    }

    async fn banners_once_the_wake_settles(self) -> (String, Vec<String>) {
        self.banners_once("the wake turn settles", |value| {
            idle(value)
                && value.session.background_tasks.is_empty()
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::User(user) if user.wake.is_some()))
        })
        .await
    }

    async fn banners_once(
        mut self,
        what: &str,
        done: impl Fn(&HostSession) -> bool,
    ) -> (String, Vec<String>) {
        self.follower.until(what, done).await;
        let latest = self.banner().await;
        let mut pending = self.pending;
        while !pending.iter().any(|notification| notification.id == latest) {
            pending = match self.banners.next().await {
                Step::Event { data, .. } => data,
                other => panic!("the notifications topic went on with {other:?}"),
            };
        }
        let finished = pending
            .into_iter()
            .filter(|notification| notification.kind == NotificationKind::Finished)
            .map(|notification| notification.id)
            .collect();
        (latest, finished)
    }
}

fn release(flow: &Flow, point: &str) {
    let pause = flow.daemon.sandbox().root().join("pause");
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
}

fn reached(flow: &Flow, point: &str) {
    let pause = flow.daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
}
