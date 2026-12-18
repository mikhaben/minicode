use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{
    AccountKind, AccountMoveResult, AccountProvider, AccountView, AccountsActivate,
    AccountsActivateParams, AccountsAddToken, AccountsAddTokenParams, AccountsForget,
    AccountsForgetParams, AccountsPark, AccountsParkParams, AccountsReplaceToken,
    AccountsReplaceTokenParams, UsageFailureReason, UsageGet, UsageGetParams, UsageResult,
    UsageSource,
};
use minicode_protocol::backend::{BackendReserveUpdate, ReserveDeclined, ReserveUpdateParams};
use minicode_protocol::sessions::{ModelsList, ModelsListParams};
use serde_json::json;

use super::signin::{FakeProvider, managing};
use crate::support::daemon::{Daemon, TestClient, wait_for_file};
use crate::support::fake::Fake;
use minicode_testkit::scenario::FakeLogRecord;

const KEY_1: &str = "sk-go-key-1111";
const KEY_2: &str = "sk-go-key-2222";
const USAGE: &str = "/zen/go/v1/usage";

async fn daemon(
    provider: &FakeProvider,
    scenarios: &[&str],
    pauses: &[&str],
) -> (Daemon, TestClient, Fake) {
    daemon_catalog(provider, scenarios, pauses, None).await
}

async fn daemon_catalog(
    provider: &FakeProvider,
    scenarios: &[&str],
    pauses: &[&str],
    catalog: Option<&str>,
) -> (Daemon, TestClient, Fake) {
    let paths: Vec<String> = scenarios
        .iter()
        .map(|name| format!("accounts/opencode/{name}.jsonl"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let fake = Fake::new("opencode", &paths);
    let fake = match catalog {
        Some(catalog) => fake.with_catalog(catalog),
        None => fake,
    };
    let mut options = fake.options();
    options.env.push((
        "MINICODE_FAKE_VERSION_OPENCODE".into(),
        "opencode 2.0.26".into(),
    ));
    options
        .env
        .push(("MINICODE_TEST_PROVIDER_BASE".into(), provider.base()));
    if !pauses.is_empty() {
        options
            .env
            .push(("MINICODE_TEST_PAUSE".into(), pauses.join(",")));
    }
    let daemon = Daemon::start(options);
    let client = daemon.connect().await;
    managing(&client).await;
    (daemon, client, fake)
}

async fn add(client: &TestClient, provider: &FakeProvider, key: &str) -> AccountView {
    provider.script(USAGE, 200, json!({}));
    client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Opencode,
            token: key.into(),
        })
        .await
        .unwrap()
}

async fn activate(
    client: &TestClient,
    id: &str,
    force: bool,
) -> Result<AccountMoveResult, CallError> {
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Opencode,
            account_id: id.into(),
            place_id: "default".into(),
            force,
            keep_running: false,
        })
        .await
}

fn marked(daemon: &Daemon, id: &str) -> String {
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.query_row(
        "SELECT token_place_ids FROM account_records WHERE id = ?1",
        [id],
        |row| row.get(0),
    )
    .unwrap()
}

fn refused(
    result: Result<impl std::fmt::Debug, CallError>,
) -> minicode_kernel::error::BackendError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_added_once_and_a_rejected_one_never() {
    let provider = FakeProvider::start().await;
    let (_daemon, client, _fake) = daemon(&provider, &["list-active"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    assert_eq!(
        (added.kind, added.key_hint.as_deref(), added.pooled),
        (AccountKind::Key, Some("1111"), true)
    );
    assert!(added.place_ids.is_empty(), "{added:?}");
    let duplicate = refused(
        client
            .call::<AccountsAddToken>(AccountsAddTokenParams {
                provider: AccountProvider::Opencode,
                token: format!(" {KEY_1} "),
            })
            .await,
    );
    assert_eq!(
        (duplicate.code, duplicate.reason.as_deref()),
        (ErrorCode::Conflict, Some("token_exists"))
    );
    provider.script(USAGE, 401, json!({}));
    let rejected = refused(
        client
            .call::<AccountsAddToken>(AccountsAddTokenParams {
                provider: AccountProvider::Opencode,
                token: KEY_2.into(),
            })
            .await,
    );
    assert_eq!(
        (rejected.code, rejected.message.as_str()),
        (ErrorCode::BadRequest, "Key rejected")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_added_while_opencode_holds_none_becomes_active() {
    let provider = FakeProvider::start().await;
    let (daemon, client, fake) = daemon(&provider, &["list-empty", "create-if-empty"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    assert_eq!(added.place_ids, ["default"], "{added:?}");
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
    assert_eq!(fake.starts().len(), 2, "{:#?}", fake.starts());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_added_while_an_external_key_arrives_stays_parked() {
    let provider = FakeProvider::start().await;
    let (daemon, client, fake) = daemon(&provider, &["list-empty", "activate-create"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    assert!(added.place_ids.is_empty(), "{added:?}");
    assert_eq!(marked(&daemon, &added.id), "[]");
    assert!(
        !fake.log().iter().any(
            |entry| matches!(entry, FakeLogRecord::Http { http, .. } if http.method == "POST")
        ),
        "automatic activation must not issue a write"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_selected_after_the_last_empty_read_stays_active() {
    let provider = FakeProvider::start().await;
    let (daemon, client, fake) = daemon(
        &provider,
        &["list-empty", "create-if-empty-external-wins"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    assert!(added.place_ids.is_empty(), "{added:?}");
    assert_eq!(marked(&daemon, &added.id), "[]");
    let posts: Vec<_> = fake
        .log()
        .into_iter()
        .filter_map(|entry| match entry {
            FakeLogRecord::Http { http, .. } if http.method == "POST" => Some(http),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].path, "/api/credential");
    assert_eq!(posts[0].body["activate"], false);
    let removed: Vec<_> = fake
        .log()
        .into_iter()
        .filter_map(|entry| match entry {
            FakeLogRecord::Http { http, .. } if http.method == "DELETE" => Some(http.path),
            _ => None,
        })
        .collect();
    assert_eq!(removed, ["/api/credential/c1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_cannot_reserve_between_key_save_and_auto_activation() {
    let provider = FakeProvider::start().await;
    let handoff = "accounts.add_token.before_activation";
    let (daemon, client, _fake) =
        daemon(&provider, &["list-empty", "create-if-empty"], &[handoff]).await;
    let adding = daemon.connect().await;
    let add = tokio::spawn(async move { add(&adding, &provider, KEY_1).await });
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{handoff}.reached")));
    let reservation = client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: "c".repeat(64),
        })
        .await
        .unwrap();
    std::fs::write(pause.join(format!("{handoff}.release")), b"").unwrap();
    let added = add.await.unwrap();
    assert_eq!(reservation.reason, Some(ReserveDeclined::RunningWork));
    assert_eq!(reservation.running.unwrap().kinds["accountOperation"], 1);
    assert_eq!(added.place_ids, ["default"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_a_rejected_key_drops_its_usage_failure() {
    use minicode_protocol::accounts::{UsageTopic, UsageTopicParams};

    let provider = FakeProvider::start().await;
    let (_daemon, client, _fake) = daemon(
        &provider,
        &["list-empty", "create-if-empty", "replace"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    assert_eq!(added.place_ids, ["default"], "{added:?}");
    provider.script(
        USAGE,
        401,
        json!({ "type": "error", "error": { "type": "AuthError", "message": "Invalid API key." } }),
    );
    let mut topic = client
        .subscribe::<UsageTopic>(UsageTopicParams {
            source: UsageSource::OpencodeGo,
        })
        .await
        .unwrap();
    until_usage(&mut topic, "the rejected key's read showed", |usage| {
        usage
            .failure
            .as_ref()
            .is_some_and(|failure| failure.reason == UsageFailureReason::SignInExpired)
    })
    .await;
    provider.script(USAGE, 200, json!({}));
    provider.script(
        USAGE,
        200,
        json!({ "usage": { "rolling": { "status": "ok", "percent": 1 } } }),
    );
    client
        .call::<AccountsReplaceToken>(AccountsReplaceTokenParams {
            provider: AccountProvider::Opencode,
            account_id: added.id.clone(),
            token: KEY_2.into(),
        })
        .await
        .unwrap();
    until_usage(
        &mut topic,
        "the replaced key's read took the rejected key's failure away",
        |usage| usage.failure.is_none() && !usage.windows.is_empty(),
    )
    .await;
}

async fn until_usage(
    topic: &mut crate::support::daemon::TestSubscription<minicode_protocol::accounts::UsageTopic>,
    phase: &str,
    wanted: impl Fn(&minicode_protocol::accounts::UsageReport) -> bool,
) {
    use minicode_client::Step;
    loop {
        let shown = match topic.next_or_quiet().await {
            Some(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data,
            Some(other) => panic!("the usage topic sent {other:?}"),
            None => panic!("usage went quiet before {phase}"),
        };
        if let Some(UsageResult::Fetch(fetch)) = shown
            && wanted(&fetch.usage)
        {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn activate_creates_the_entry_and_park_deletes_it() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) =
        daemon(&provider, &["list-active", "activate-create", "park"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    let moved = activate(&client, &added.id, false).await.unwrap();
    assert_eq!(moved.displaced, None);
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
    let parked = client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Opencode,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    assert_eq!(parked.id, added.id);
    assert!(parked.pooled && parked.place_ids.is_empty(), "{parked:?}");
    assert_eq!(marked(&daemon, &added.id), "[]");
}

#[tokio::test(flavor = "multi_thread")]
async fn activate_reuses_an_existing_entry_with_the_same_key() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) =
        daemon(&provider, &["list-active", "activate-existing"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_externally_changed_active_entry_refuses_place_changed() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) =
        daemon(&provider, &["list-active", "activate-changed"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    let error = refused(activate(&client, &added.id, false).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Conflict, Some("place_changed"))
    );
    assert_eq!(marked(&daemon, &added.id), "[]");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_server_changes_nothing() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) = daemon(
        &provider,
        &["list-active", "failing", "exits", "exits"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    let answered = refused(activate(&client, &added.id, false).await);
    assert_eq!(
        (answered.code, answered.reason.as_deref()),
        (ErrorCode::Unavailable, Some("opencode_unavailable"))
    );
    assert!(
        answered.message.contains("OpenCode") && answered.message.contains("database is locked"),
        "{}",
        answered.message
    );
    let exited = refused(activate(&client, &added.id, false).await);
    assert!(
        exited.message.contains("OpenCode server"),
        "{}",
        exited.message
    );
    assert_eq!(marked(&daemon, &added.id), "[]");
    let view = client
        .call::<AccountsForget>(AccountsForgetParams {
            provider: AccountProvider::Opencode,
            account_id: added.id.clone(),
        })
        .await;
    assert!(view.is_ok(), "the key stayed a parked account: {view:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_switch_preempts_catalog_discovery_without_force_and_rediscovers() {
    let provider = FakeProvider::start().await;
    let held = "accounts.opencode_held";
    let (daemon, client, fake) = daemon_catalog(
        &provider,
        &["list-active", "activate-empty"],
        &[held],
        Some("accounts/opencode/catalog-held.jsonl"),
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{held}.reached")),
    );
    let before = fake.catalog_starts();
    assert!(!before.is_empty());
    let mut changed = client
        .subscribe::<minicode_protocol::sessions::ModelsChangedTopic>(
            minicode_protocol::backend::NoParams {},
        )
        .await
        .unwrap();
    let _ = changed.next().await;
    activate(&client, &added.id, false).await.unwrap();
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
    for start in &before {
        crate::support::assert_tree_gone(start.pid, start.pid);
    }
    let seen: Vec<_> = before.iter().map(|start| start.pid).collect();
    fake.wait("catalog rediscovered after account switch", |log| {
        log.iter().any(|record| {
            matches!(record,
            FakeLogRecord::Started { pid, catalog: true, .. } if !seen.contains(pid))
        })
    })
    .await;
    std::fs::write(
        daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{held}.release")),
        b"",
    )
    .unwrap();
    tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, async {
        loop {
            let _ = changed.next().await;
            let list = client
                .call::<ModelsList>(ModelsListParams {
                    project_id: None,
                    harnesses: Some(vec![HarnessId::new("opencode")]),
                })
                .await
                .unwrap();
            if list.errors.is_empty()
                && list.models[&HarnessId::new("opencode")]
                    .iter()
                    .any(|model| model.name == "Fixture Model")
            {
                break;
            }
        }
    })
    .await
    .expect("rediscovered catalog pushed after account switch");
}

#[tokio::test(flavor = "multi_thread")]
async fn forgetting_an_active_key_is_refused() {
    let provider = FakeProvider::start().await;
    let (_daemon, client, _fake) = daemon(&provider, &["list-active", "activate-empty"], &[]).await;
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    let error = refused(
        client
            .call::<AccountsForget>(AccountsForgetParams {
                provider: AccountProvider::Opencode,
                account_id: added.id.clone(),
            })
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Conflict, Some("account_active"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_the_active_key_swaps_it_in_opencode() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) = daemon(
        &provider,
        &["list-active", "activate-empty", "replace"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    provider.script(USAGE, 200, json!({}));
    let replaced = client
        .call::<AccountsReplaceToken>(AccountsReplaceTokenParams {
            provider: AccountProvider::Opencode,
            account_id: added.id.clone(),
            token: KEY_2.into(),
        })
        .await
        .unwrap();
    assert_eq!(replaced.key_hint.as_deref(), Some("2222"));
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replace_that_fails_halfway_changes_neither() {
    let provider = FakeProvider::start().await;
    let (daemon, client, fake) = daemon(
        &provider,
        &["list-active", "activate-empty", "replace-delete-fails"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    provider.script(USAGE, 200, json!({}));
    let failed = refused(
        client
            .call::<AccountsReplaceToken>(AccountsReplaceTokenParams {
                provider: AccountProvider::Opencode,
                account_id: added.id.clone(),
                token: KEY_2.into(),
            })
            .await,
    );
    assert_eq!(
        (failed.code, failed.reason.as_deref()),
        (ErrorCode::Unavailable, Some("opencode_unavailable"))
    );
    let calls: Vec<String> = fake
        .log()
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Http { http, .. } if http.method != "GET" => {
                Some(format!("{} {}", http.method, http.path))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            "POST /api/credential",
            "POST /api/credential",
            "DELETE /api/credential/c1",
            "POST /api/credential/c1/activate",
            "DELETE /api/credential/c2",
        ]
    );
    let pooled = std::fs::read_to_string(
        daemon.data(&format!("accounts/opencode/{}/credential.json", added.id)),
    )
    .unwrap();
    assert!(
        pooled.contains(KEY_1) && !pooled.contains(KEY_2),
        "the pool took the new key"
    );
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_usage_reader_reads_no_auth_json() {
    let provider = FakeProvider::start().await;
    let (daemon, client, _fake) = daemon(&provider, &["list-active", "activate-empty"], &[]).await;
    let data = daemon.sandbox().home().join(".local/share/opencode");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("auth.json"),
        json!({ "opencode-go": { "type": "api", "key": "sk-go-file" } }).to_string(),
    )
    .unwrap();
    let read = || {
        client.call::<UsageGet>(UsageGetParams {
            source: UsageSource::OpencodeGo,
        })
    };
    let UsageResult::Fetch(none) = read().await.unwrap() else {
        panic!("a fetch result");
    };
    let failure = none.usage.failure.unwrap();
    assert_eq!(failure.reason, UsageFailureReason::NotSignedIn);
    assert!(provider.bodies(USAGE).is_empty());
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    provider.script(
        USAGE,
        200,
        json!({ "usage": { "rolling": { "status": "ok", "percent": 1 } } }),
    );
    let UsageResult::Fetch(read) = read().await.unwrap() else {
        panic!("a fetch result");
    };
    assert_eq!(read.usage.failure, None);
    let limits = read.usage.windows;
    assert_eq!(limits.len(), 1);
    assert_eq!(
        (limits[0].label.as_str(), limits[0].used_percent),
        ("5-hour", 1.0)
    );
    assert_eq!(provider.bodies(USAGE).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_another_program_activated_shows_as_found() {
    use minicode_client::Step;
    use minicode_protocol::accounts::{AccountsTopic, AccountsTopicParams};

    let provider = FakeProvider::start().await;
    let (_daemon, client, _fake) = daemon(&provider, &["found"], &[]).await;
    let mut topic = client
        .subscribe::<AccountsTopic>(AccountsTopicParams {
            provider: AccountProvider::Opencode,
        })
        .await
        .unwrap();
    let snapshot = match topic.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the accounts topic opened with {other:?}"),
    };
    let [account] = &snapshot.accounts[..] else {
        panic!("{:?}", snapshot.accounts);
    };
    assert_eq!(
        (
            account.kind,
            account.key_hint.as_deref(),
            account.place_ids.as_slice(),
            account.pooled
        ),
        (
            AccountKind::Key,
            Some("9999"),
            ["default".to_owned()].as_slice(),
            true
        )
    );
    let [place] = &snapshot.places[..] else {
        panic!("{:?}", snapshot.places);
    };
    assert_eq!(
        place.login.as_ref().map(|login| login.account_id.as_str()),
        Some(account.id.as_str())
    );
}

async fn opencode_snapshot(
    client: &TestClient,
    refresh: bool,
) -> minicode_protocol::accounts::AccountsSnapshot {
    use minicode_client::Step;
    use minicode_protocol::accounts::{
        AccountsKeepAlive, AccountsKeepAliveParams, AccountsTopic, AccountsTopicParams,
    };
    if refresh {
        return client
            .call::<AccountsKeepAlive>(AccountsKeepAliveParams {
                provider: AccountProvider::Opencode,
            })
            .await
            .unwrap();
    }
    let mut topic = client
        .subscribe::<AccountsTopic>(AccountsTopicParams {
            provider: AccountProvider::Opencode,
        })
        .await
        .unwrap();
    match topic.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the accounts topic opened with {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_without_opencode_gets_a_snapshot_with_the_place_unavailable() {
    let mut daemon = Daemon::new(Default::default());
    std::fs::remove_file(daemon.sandbox().root().join("harness-bin/opencode")).unwrap();
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let snapshot = opencode_snapshot(&client, false).await;
    let [place] = &snapshot.places[..] else {
        panic!("{:?}", snapshot.places);
    };
    let unavailable = place.unavailable.as_ref().expect("the place says why");
    assert_eq!(unavailable.reason, "not_installed", "{unavailable:?}");
    assert!(unavailable.message.contains("OpenCode"), "{unavailable:?}");
    assert_eq!(place.login, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_opencode_serve_leaves_the_snapshot_and_the_pool_intact() {
    let provider = FakeProvider::start().await;
    let (daemon, client, fake) = daemon(
        &provider,
        &["list-active", "activate-empty", "failing", "failing"],
        &[],
    )
    .await;
    let added = add(&client, &provider, KEY_1).await;
    activate(&client, &added.id, false).await.unwrap();
    let refreshed = opencode_snapshot(&client, true).await;
    let again = opencode_snapshot(&client, false).await;
    assert_eq!(refreshed, again);
    let [place] = &again.places[..] else {
        panic!("{:?}", again.places);
    };
    let unavailable = place.unavailable.as_ref().expect("the place says why");
    assert_eq!(unavailable.reason, "opencode_unavailable");
    assert!(
        unavailable.message.contains("database is locked"),
        "{unavailable:?}"
    );
    let [account] = &again.accounts[..] else {
        panic!("{:?}", again.accounts);
    };
    assert_eq!(
        (
            account.id.as_str(),
            account.place_ids.as_slice(),
            account.pooled
        ),
        (added.id.as_str(), ["default".to_owned()].as_slice(), true)
    );
    assert_eq!(marked(&daemon, &added.id), r#"["default"]"#);
    assert_eq!(fake.starts().len(), 4, "{:#?}", fake.starts());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_opencode_read_is_read_again_and_a_good_one_kept() {
    let provider = FakeProvider::start().await;
    let (_daemon, client, fake) = daemon(&provider, &["failing", "found"], &[]).await;
    let failed = opencode_snapshot(&client, false).await;
    assert_eq!(
        failed.places[0]
            .unavailable
            .as_ref()
            .map(|unavailable| unavailable.reason.as_str()),
        Some("opencode_unavailable")
    );
    let read = opencode_snapshot(&client, false).await;
    let [place] = &read.places[..] else {
        panic!("{:?}", read.places);
    };
    assert_eq!(place.unavailable, None);
    assert!(place.login.is_some(), "{place:?}");
    assert_eq!(opencode_snapshot(&client, false).await, read);
    assert_eq!(fake.starts().len(), 2, "{:#?}", fake.starts());
}
