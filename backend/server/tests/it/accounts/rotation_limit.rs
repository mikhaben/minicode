use super::rotation::{
    AFTER_PASS, codex_places_daemon, create_session, next_pass, pass_ended, reading, store,
};
use super::signin::{FakeProvider, managing_seen_by, snapshot};
use crate::flow::{Flow, Follower, command, create};
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::sessions::scripts::continues;
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;
use crate::support::logs::{of, read_folder};
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountsActivate, AccountsActivateParams,
    AccountsAddToken, AccountsAddTokenParams, AccountsRotationSet,
};
use minicode_protocol::sessions::{Block, SessionStatus, SessionsSend};
use minicode_protocol::settings::{SettingsSet, SettingsSetParams};
use serde_json::json;

async fn refused_turn_moves_the_place(
    flow: &Flow,
    client: &TestClient,
    provider: AccountProvider,
    session: &str,
    used: f64,
    reply: &str,
) {
    let name = match provider {
        AccountProvider::Codex => "codex",
        AccountProvider::Claude => "claude",
        other => panic!("no place readings for {other:?}"),
    };
    let accounts = snapshot(client, provider).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| !account.place_ids.is_empty())
        .expect("the place's login")
        .clone();
    let target = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.is_empty())
        .expect("the parked login")
        .clone();
    let now = minicode_kernel::now_ms();
    let db = store(&flow.daemon);
    for (source, result) in [
        (
            format!("place:{name}:default"),
            reading(&current.identity_key, used, now),
        ),
        (
            format!("pool:{name}:{}", target.id),
            reading(&target.identity_key, 60.0, now),
        ),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![source, result, now],
        )
        .unwrap();
    }
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider,
            enabled: true,
        })
        .await
        .unwrap();

    let mut follower = Follower::new(client, session).await;
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(client, "send", send).await.unwrap();
    let value =
        follower
            .until("the refused turn continued on the parked login", |value| {
                value.status == SessionStatus::Idle
                    && value.session.blocks.iter().any(
                        |block| matches!(&**block, Block::Assistant(said) if said.text == reply),
                    )
            })
            .await;
    assert_eq!(continues(value), 1, "the refused turn continues once");
    assert_eq!(
        value.session.usage_limit, None,
        "the continue ends the pause"
    );
    let moved = snapshot(client, provider).await;
    let bound = moved
        .places
        .iter()
        .find(|place| place.id == "default")
        .and_then(|place| place.login.as_ref())
        .map(|login| login.account_id.clone());
    assert_eq!(bound, Some(target.id), "the place holds the parked login");
}

async fn codex_refusal_moves_the_place(scenario: &str, used: f64) {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(
        &provider,
        &[scenario, "accounts/rotation-resumed.jsonl"],
        None,
    )
    .await;
    let session = create_session(&flow, &client).await;
    refused_turn_moves_the_place(
        &flow,
        &client,
        AccountProvider::Codex,
        &session,
        used,
        "Picking up",
    )
    .await;
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_the_reading_does_not_show_yet_still_moves_the_place() {
    codex_refusal_moves_the_place("accounts/rotation-limited.jsonl", 50.0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_after_a_spent_reading_continues_on_the_parked_login() {
    codex_refusal_moves_the_place("accounts/rotation-limited-read.jsonl", 50.0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_refusal_moves_the_folder_to_a_parked_token_and_continues() {
    let provider = FakeProvider::start().await;
    provider.script("/v1/messages", 200, json!({}));
    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _log) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let flow = Flow::with_fake(
        Fake::new_in(
            "claude",
            &[
                "accounts/rotation-limited-claude.jsonl",
                "flow/continue.jsonl",
            ],
            tools.path(),
        ),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Claude).await;
    client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: "sk-ant-oat01-fixture-token".into(),
        })
        .await
        .unwrap();
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    refused_turn_moves_the_place(
        &flow,
        &client,
        AccountProvider::Claude,
        &session,
        50.0,
        "3, 4, 5.",
    )
    .await;
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_place_login_moves_to_a_fresh_pooled_login_with_no_session() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(&provider, &[], None).await;
    let accounts = snapshot(&client, AccountProvider::Codex).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| !account.place_ids.is_empty())
        .expect("the place's login")
        .clone();
    let target = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.is_empty())
        .expect("the pooled login")
        .clone();
    let now = minicode_kernel::now_ms();
    let db = store(&flow.daemon);
    db.execute("UPDATE account_records SET parked_at = NULL", [])
        .unwrap();
    for (source, result) in [
        (
            "place:codex:default".to_owned(),
            reading(&current.identity_key, 100.0, now),
        ),
        (
            format!("pool:codex:{}", target.id),
            reading(&target.identity_key, 39.0, now),
        ),
    ] {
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
    let mut topic = client
        .subscribe::<minicode_protocol::accounts::AccountsTopic>(
            minicode_protocol::accounts::AccountsTopicParams {
                provider: AccountProvider::Codex,
            },
        )
        .await
        .unwrap();
    let moved = async {
        loop {
            let (minicode_client::Step::Snapshot { data, .. }
            | minicode_client::Step::Event { data, .. }) = topic.next().await
            else {
                panic!("the accounts topic sent something else");
            };
            let bound = data
                .places
                .iter()
                .find(|place| place.id == "default")
                .and_then(|place| place.login.as_ref())
                .map(|login| login.account_id.clone());
            if bound.as_deref() == Some(target.id.as_str()) {
                return;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), moved)
        .await
        .expect("the place never moved to the pooled login");
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_login_whose_peer_is_active_in_pi_stays_and_logs_why_once() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(&provider, &[], Some(AFTER_PASS)).await;
    std::fs::create_dir_all(flow.daemon.sandbox().home().join(".pi/agent")).unwrap();
    let accounts = snapshot(&client, AccountProvider::Codex).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.iter().any(|place| place == "default"))
        .expect("the place's login")
        .clone();
    let peer = accounts
        .accounts
        .iter()
        .find(|account| account.id != current.id)
        .expect("the other login")
        .clone();
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Codex,
            account_id: peer.id.clone(),
            place_id: "@pi".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    let now = minicode_kernel::now_ms();
    let db = store(&flow.daemon);
    for (source, result) in [
        (
            "place:codex:default".to_owned(),
            reading(&current.identity_key, 100.0, now),
        ),
        (
            format!("pool:codex:{}", peer.id),
            reading(&peer.identity_key, 39.0, now),
        ),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![source, result, now],
        )
        .unwrap();
    }
    let parked: Vec<Option<i64>> = db
        .prepare("SELECT parked_at FROM account_records WHERE provider = 'codex'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        parked,
        [None, None],
        "both logins are active, as the owner's are"
    );
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: true,
        })
        .await
        .unwrap();

    let logs = flow.daemon.data("logs");
    let stalled = async {
        loop {
            let records = read_folder(&logs);
            if !of(&records, "accounts.rotation_stalled").is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), stalled)
        .await
        .expect("no record says why rotation didn't switch");
    pass_ended(&flow).await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: serde_json::from_value(json!("accounts.labels")).unwrap(),
            value: json!({ format!("account:{}", peer.id): "Developer" }),
        })
        .await
        .unwrap();
    next_pass(&flow).await;
    pass_ended(&flow).await;
    let still = snapshot(&client, AccountProvider::Codex).await;
    let bound = still
        .places
        .iter()
        .find(|place| place.id == "default")
        .and_then(|place| place.login.as_ref())
        .map(|login| login.account_id.clone());
    assert_eq!(
        bound,
        Some(current.id.clone()),
        "the place keeps its spent login"
    );
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: false,
        })
        .await
        .unwrap();
    next_pass(&flow).await;
    let mut daemon = flow.daemon;
    daemon.stop();
    let records = read_folder(&daemon.data("logs"));
    let stalls = of(&records, "accounts.rotation_stalled");
    assert_eq!(
        stalls.len(),
        1,
        "one record per state, not per pass: {stalls:#?}"
    );
    let stall = &stalls[0];
    assert_eq!(stall["provider"], "codex");
    assert_eq!(stall["place_id"], "default");
    assert_eq!(stall["from_account_id"], current.id.as_str());
    assert_eq!(stall["reason"], "exhausted");
    assert_eq!(
        stall["candidates"],
        format!("{}:active_elsewhere", peer.id).as_str()
    );
}
