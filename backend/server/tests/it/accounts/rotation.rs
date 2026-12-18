use std::time::Duration;

use super::signin::{FakeProvider, codex_auth, codex_tokens, managing, snapshot};
use crate::flow::{Flow, Follower, command};
use crate::sessions::scripts::continues;
use crate::support::daemon::{Daemon, TestClient, wait_for_file};
use crate::support::fake::Fake;
use minicode_client::Step;
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountRotationState, AccountsPark,
    AccountsParkParams, AccountsRotationSet, AccountsTopic, AccountsTopicParams, LimitWindow,
    LimitWindowKind, UsageReport,
};
use minicode_protocol::sessions::{Block, SessionStatus, SessionsCreate, SessionsSend};
use minicode_protocol::settings::{
    SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
};
use serde_json::json;

const BEFORE_INTERRUPT: &str = "sessions.rotation.before_interrupt";

const ROTATION_WAIT: Duration = Duration::from_secs(30);

pub(super) fn reading(identity: &str, used: f64, fetched_at: i64) -> String {
    serde_json::to_string(&UsageReport {
        windows: vec![LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Weekly,
            model: None,
            label: "Weekly".into(),
            used_percent: used,
            window_minutes: 10080,
            resets_at: Some(fetched_at + 3_600_000),
        }],
        resets: Vec::new(),
        failure: None,
        fetched_at: Some(fetched_at),
        retry_at: None,
        identity_key: Some(identity.to_owned()),
    })
    .unwrap()
}

pub(super) const AFTER_PASS: &str = "accounts.rotation.after_pass";

fn after_pass(flow: &Flow, kind: &str) -> std::path::PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join(format!("pause/{AFTER_PASS}.{kind}"))
}

pub(super) async fn pass_ended(flow: &Flow) {
    crate::support::pause::wait_for(&after_pass(flow, "reached"), true).await;
}

pub(super) async fn next_pass(flow: &Flow) {
    std::fs::write(after_pass(flow, "release"), b"").unwrap();
    crate::support::pause::wait_for(&after_pass(flow, "release"), false).await;
}

pub(super) fn store(daemon: &Daemon) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(ROTATION_WAIT).unwrap();
    db
}

async fn rotation_daemon(
    provider: &FakeProvider,
    scenarios: &[&str],
) -> (Flow, TestClient, std::path::PathBuf, String) {
    codex_places_daemon(provider, scenarios, Some(BEFORE_INTERRUPT)).await
}

pub(super) async fn codex_places_daemon(
    provider: &FakeProvider,
    scenarios: &[&str],
    pause: Option<&str>,
) -> (Flow, TestClient, std::path::PathBuf, String) {
    let fake = Fake::new("codex", scenarios);
    let mut options = fake.options();
    options.env.extend([
        ("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()),
        (
            "MINICODE_FAKE_VERSION_CODEX".to_owned(),
            "codex-cli 0.125.0".to_owned(),
        ),
    ]);
    if let Some(pause) = pause {
        options
            .env
            .push(("MINICODE_TEST_PAUSE".to_owned(), pause.to_owned()));
    }
    let mut daemon = Daemon::new(options);
    let codex = daemon.sandbox().home().join(".codex");
    std::fs::create_dir(&codex).unwrap();
    let auth = codex.join("auth.json");
    std::fs::write(&auth, codex_auth(&codex_tokens("acct-1", "user-1", "r1"))).unwrap();
    daemon.launch();
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let flow = Flow {
        daemon,
        fake,
        project_dir,
    };
    let client = flow.daemon.connect().await;
    managing(&client).await;
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    let held = codex_auth(&codex_tokens("acct-2", "user-2", "r2"));
    std::fs::write(&auth, &held).unwrap();
    snapshot(&client, AccountProvider::Codex).await;
    (flow, client, auth, held)
}

pub(super) async fn create_session(flow: &Flow, client: &TestClient) -> String {
    let project = flow.open_project(client).await;
    let params = json!({ "projectId": project.id, "harness": "codex",
        "model": "codex:gpt-5.6", "runtimeMode": "supervised" });
    command::<SessionsCreate>(client, "create", params)
        .await
        .unwrap()
        .session_id
}

async fn start_turn(client: &TestClient, session: &str, follower: &mut Follower) {
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(client, "send", send).await.unwrap();
    follower
        .until("the turn streams", |value| {
            value.status == SessionStatus::Running
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::Assistant(_)))
        })
        .await;
}

async fn rotation_at_the_stop(flow: &Flow, client: &TestClient) -> String {
    let accounts = snapshot(client, AccountProvider::Codex).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| !account.place_ids.is_empty())
        .expect("the place's login");
    let target = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.is_empty())
        .expect("the parked login");
    let now = minicode_kernel::now_ms();
    let db = store(&flow.daemon);
    let rows = [
        (
            "place:codex:default".to_owned(),
            reading(&current.identity_key, 100.0, now),
        ),
        (
            format!("pool:codex:{}", target.id),
            reading(&target.identity_key, 20.0, now),
        ),
    ];
    for (source, result) in &rows {
        db.execute(
            "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![source, result, now],
        )
        .unwrap();
    }
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: true,
        })
        .await
        .unwrap();
    wait_for_file(
        &flow
            .daemon
            .sandbox()
            .root()
            .join(format!("pause/{BEFORE_INTERRUPT}.reached")),
    );
    current.identity_key.clone()
}

fn release_the_stop(flow: &Flow) {
    std::fs::write(
        flow.daemon
            .sandbox()
            .root()
            .join(format!("pause/{BEFORE_INTERRUPT}.release")),
        "",
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_usage_read_leaves_the_turn_on_the_old_account_with_nothing_blocked() {
    let provider = FakeProvider::start().await;
    let (flow, client, auth, held) = rotation_daemon(
        &provider,
        &[
            "accounts/rotation-stopped.jsonl",
            "../it/accounts/fixtures/usage-failed.jsonl",
            "accounts/rotation-resumed.jsonl",
        ],
    )
    .await;
    let session = create_session(&flow, &client).await;
    let mut follower = Follower::new(&client, &session).await;
    start_turn(&client, &session, &mut follower).await;
    let mut topic = client
        .subscribe::<AccountsTopic>(AccountsTopicParams {
            provider: AccountProvider::Codex,
        })
        .await
        .unwrap();
    let identity = rotation_at_the_stop(&flow, &client).await;

    store(&flow.daemon)
        .execute(
            "UPDATE account_usage SET result = ?1 WHERE source = 'place:codex:default'",
            [reading(
                &identity,
                100.0,
                minicode_kernel::now_ms() - 5 * 60 * 1000 - 1,
            )],
        )
        .unwrap();
    release_the_stop(&flow);

    let value = follower
        .until("the stopped turn continued and settled", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Assistant(reply) if reply.text == "Picking up")
                })
        })
        .await;
    assert_eq!(continues(value), 1, "the turn continues once");
    assert_eq!(
        std::fs::read_to_string(&auth).unwrap(),
        held,
        "the place still holds the old account"
    );

    let settled = async {
        loop {
            let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = topic.next().await
            else {
                panic!("the accounts topic sent something else");
            };
            let view = data.rotation.expect("the rotation view");
            assert_ne!(
                view.state,
                AccountRotationState::Blocked,
                "a passing failure showed Blocked: {view:?}"
            );
            if view.state == AccountRotationState::Observing && view.error.is_none() {
                return;
            }
        }
    };
    tokio::time::timeout(ROTATION_WAIT, settled)
        .await
        .expect("the rotation view never cleared");
    let fake_runs = flow.fake.starts().len();
    assert_eq!(fake_runs, 3, "the turn, the failed read, the continue");
    let mut daemon = flow.daemon;
    daemon.stop();
}

async fn rotation_off(client: &TestClient) {
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: false,
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_off_after_the_stop_continues_the_turn_once_on_the_old_account() {
    let provider = FakeProvider::start().await;
    let (flow, client, auth, held) = rotation_daemon(
        &provider,
        &[
            "accounts/rotation-stopped.jsonl",
            "accounts/rotation-resumed.jsonl",
        ],
    )
    .await;
    let session = create_session(&flow, &client).await;
    let mut follower = Follower::new(&client, &session).await;
    start_turn(&client, &session, &mut follower).await;
    rotation_at_the_stop(&flow, &client).await;
    rotation_off(&client).await;
    release_the_stop(&flow);
    let value = follower
        .until("the stopped turn continued and settled", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Assistant(reply) if reply.text == "Picking up")
                })
        })
        .await;
    assert_eq!(continues(value), 1, "the turn continues once");
    assert_eq!(std::fs::read_to_string(&auth).unwrap(), held);
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_off_after_the_stop_with_a_third_account_bound_sends_nothing() {
    let provider = FakeProvider::start().await;
    let (flow, client, auth, _) =
        rotation_daemon(&provider, &["accounts/rotation-stopped.jsonl"]).await;
    let session = create_session(&flow, &client).await;
    let mut follower = Follower::new(&client, &session).await;
    start_turn(&client, &session, &mut follower).await;
    rotation_at_the_stop(&flow, &client).await;
    let third = codex_auth(&codex_tokens("acct-3", "user-3", "r3"));
    std::fs::write(&auth, &third).unwrap();
    rotation_off(&client).await;
    release_the_stop(&flow);
    follower
        .until("the stopped turn settled", |value| {
            value.status != SessionStatus::Running
        })
        .await;
    let db = store(&flow.daemon);
    let blocked = async {
        loop {
            let stage: Option<String> = db
                .query_row(
                    "SELECT json_extract(body,'$.rotationContinuation.stage') FROM sessions WHERE id = ?1",
                    [&session],
                    |row| row.get(0),
                )
                .unwrap();
            if stage.as_deref() == Some("blocked") {
                return;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(ROTATION_WAIT, blocked)
        .await
        .expect("the continuation never blocked");
    let current = Follower::new(&client, &session).await;
    assert_eq!(continues(&current.value), 0);
    let requests = crate::support::fake::stdin(&flow.fake.log());
    let sent = |method: &str| {
        requests
            .iter()
            .filter(|line| line["method"] == method)
            .count()
    };
    assert_eq!(
        (sent("thread/start"), sent("turn/start")),
        (1, 1),
        "nothing was sent"
    );
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_control_actions_merge_and_generic_setting_writes_are_refused() {
    let daemon = Daemon::start(Default::default());
    let a = daemon.connect().await;
    let b = daemon.connect().await;
    super::signin::managing(&a).await;
    let (codex, opencode) = tokio::join!(
        a.call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: true
        }),
        b.call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Opencode,
            enabled: true
        })
    );
    assert!(codex.unwrap().rotation.unwrap().enabled);
    assert!(opencode.unwrap().rotation.unwrap().enabled);
    let saved = a
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::AccountsAutoRotate],
        })
        .await
        .unwrap();
    assert_eq!(
        saved.values[0].value().unwrap(),
        json!({"antigravity":false,"claude":false,"codex":true,"opencode":true})
    );
    for key in [
        SettingKey::AccountsAutoRotate,
        SettingKey::AccountsRotationExcluded,
    ] {
        let error = a
            .call::<SettingsSet>(SettingsSetParams {
                key,
                value: json!([]),
            })
            .await
            .unwrap_err();
        assert!(format!("{error:?}").contains("use_rotation_set"));
    }
    let invalid = a
        .call::<AccountsRotationSet>(AccountRotationSetParams::Account {
            provider: AccountProvider::Codex,
            account_id: "no-such-account".into(),
            included: false,
        })
        .await;
    assert!(invalid.is_err());
    let disabled = a
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: false,
        })
        .await
        .unwrap();
    assert_eq!(disabled.rotation.unwrap().state, AccountRotationState::Off);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_rotation_saves_its_own_flag() {
    let daemon = Daemon::start(Default::default());
    let client = daemon.connect().await;
    super::signin::managing(&client).await;
    let snapshot = client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Antigravity,
            enabled: true,
        })
        .await
        .unwrap();
    assert!(snapshot.rotation.is_some_and(|rotation| rotation.enabled));
    let saved = client
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::AccountsAutoRotate],
        })
        .await
        .unwrap();
    assert_eq!(
        saved.values[0].value().unwrap(),
        json!({"antigravity":true,"claude":false,"codex":false,"opencode":false})
    );
}
