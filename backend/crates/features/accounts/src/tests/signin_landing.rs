use super::rotation::{login, services_on, services_with_codex};
use super::*;
use crate::operations::AccountOperations;
use crate::records::{Credential, new_record};
use bytes::Bytes;
use hyper::http::Method;
use minicode_protocol::accounts::{
    AccountProvider, LimitWindow, LimitWindowKind, UsageFailure, UsageFailureReason, UsageReport,
    UsageResult, UsageSource,
};
use minicode_runtime::TopicItem;
use minicode_testkit::http::FakeHttp;

const PARKED: &str = "77777777-7777-4777-8777-777777777777";

const CODEX_USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";

const SEEDED: &str = "Codex refused the current access token (401 token_expired: seeded)";

fn signed_in_again(account: &str) -> Credential {
    Credential::CodexAuth {
        auth_json: serde_json::json!({"auth_mode": "chatgpt", "tokens": {
            "account_id": account,
            "access_token": format!("access-{account}-new"),
            "refresh_token": format!("refresh-{account}-new"),
            "id_token": "synthetic-id-token",
        }})
        .to_string(),
    }
}

fn answer(status: u16, body: serde_json::Value) -> minicode_testkit::http::Answer {
    Ok(minicode_platform::http::HttpOutcome::Response {
        status,
        body: Bytes::from(body.to_string()),
        headers: Vec::new(),
    })
}

fn healthy() -> serde_json::Value {
    serde_json::json!({
        "plan_type": "plus",
        "rate_limit": {
            "allowed": true,
            "limit_reached": false,
            "primary_window": {"used_percent": 40, "limit_window_seconds": 18_000, "reset_at": 1_791_003_600},
            "secondary_window": {"used_percent": 12, "limit_window_seconds": 604_800, "reset_at": 1_791_400_000},
        },
    })
}

fn pool_source(account: &str) -> UsageSource {
    UsageSource::Pool {
        provider: AccountProvider::Codex,
        account_id: account.to_owned(),
    }
}

async fn seed_refused(f: &Fixture, account: &str) {
    let identity = f
        .pool
        .record(Provider::Codex, account)
        .await
        .unwrap()
        .identity_key;
    let now = f.pool.now();
    let report = UsageReport {
        windows: vec![LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Weekly,
            model: None,
            label: "Weekly".into(),
            used_percent: 20.0,
            window_minutes: 10080,
            resets_at: Some(now + 3_600_000),
        }],
        resets: Vec::new(),
        failure: Some(UsageFailure {
            reason: UsageFailureReason::SignInExpired,
            message: SEEDED.into(),
        }),
        fetched_at: Some(now),
        retry_at: Some(now + 30_000),
        identity_key: Some(identity),
    };
    let json = serde_json::to_string(&report).unwrap();
    let key = format!("pool:codex:{account}");
    f.db.write(move |tx| {
        tx.execute(
            "INSERT INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT (source) DO UPDATE SET result = excluded.result, \
             fetched_at = excluded.fetched_at",
            rusqlite::params![key, json, now],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

fn shown(topic: &watch::Receiver<TopicItem>) -> Option<UsageReport> {
    match serde_json::from_value::<Option<UsageResult>>(topic.borrow().data.to_value()).unwrap() {
        Some(UsageResult::Fetch(fetch)) => Some(fetch.usage),
        _ => None,
    }
}

async fn until_shown(
    topic: &mut watch::Receiver<TopicItem>,
    wanted: impl Fn(&UsageReport) -> bool,
) -> UsageReport {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(report) = shown(topic).filter(&wanted) {
                return report;
            }
            topic.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the topic kept showing {:?}", shown(topic)))
}

async fn shown_within(
    topic: &mut watch::Receiver<TopicItem>,
    window: Duration,
) -> Vec<Option<UsageReport>> {
    let deadline = tokio::time::Instant::now() + window;
    let mut seen = vec![shown(topic)];
    while let Ok(Ok(())) = tokio::time::timeout_at(deadline, topic.changed()).await {
        seen.push(shown(topic));
    }
    seen
}

fn native_login(f: &Fixture) -> Option<String> {
    std::fs::read_to_string(f.native().join("auth.json")).ok()
}

async fn place_ids(ops: &AccountOperations, provider: Provider, account: &str) -> Vec<String> {
    ops.snapshot(provider)
        .await
        .unwrap()
        .accounts
        .into_iter()
        .find(|view| view.id == account)
        .unwrap()
        .place_ids
}

#[test]
fn a_sign_in_again_clears_the_stale_failure_for_connected_subscribers() {
    if !rooted(
        "tests::signin_landing::a_sign_in_again_clears_the_stale_failure_for_connected_subscribers",
    ) {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(Method::GET, CODEX_USAGE, answer(200, healthy()));
        let (f, ops, _, manager, _, usage) = services_on(http, Clock::system()).await;
        seed_refused(&f, PARKED).await;
        let mut topic = usage.subscribe(&pool_source(PARKED)).await.unwrap();
        assert_eq!(
            shown(&topic)
                .and_then(|report| report.failure)
                .map(|failure| failure.message),
            Some(SEEDED.to_owned())
        );
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        assert_eq!(adopted.account_id, PARKED);
        assert!(
            shown(&topic).is_none_or(|report| report.failure.is_none()),
            "a connected app kept the refused read after the sign-in: {:?}",
            shown(&topic)
        );
        let fresh = until_shown(&mut topic, |report| !report.windows.is_empty()).await;
        assert_eq!(fresh.failure, None);
        assert_eq!(fresh.windows[0].used_percent, 40.0);
        manager.stop().await;
    });
}

#[test]
fn a_sign_in_for_another_account_leaves_this_accounts_failure() {
    if !rooted("tests::signin_landing::a_sign_in_for_another_account_leaves_this_accounts_failure")
    {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, usage) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        seed_refused(&f, PARKED).await;
        let topic = usage.subscribe(&pool_source(PARKED)).await.unwrap();
        let adopted = ops
            .adopt_signin(Provider::Codex, login("C"), None)
            .await
            .unwrap();
        assert_ne!(adopted.account_id, PARKED);
        assert!(!topic.has_changed().unwrap(), "{:?}", shown(&topic));
        assert_eq!(
            shown(&topic)
                .and_then(|report| report.failure)
                .map(|failure| failure.message),
            Some(SEEDED.to_owned())
        );
        manager.stop().await;
    });
}

#[test]
fn a_failure_still_true_after_the_sign_in_keeps_showing() {
    if !rooted("tests::signin_landing::a_failure_still_true_after_the_sign_in_keeps_showing") {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(
            Method::GET,
            CODEX_USAGE,
            answer(
                401,
                serde_json::json!({"error": {"code": "token_expired", "message": "still refused"}}),
            ),
        );
        let (f, ops, _, manager, _, usage) = services_on(http, Clock::system()).await;
        seed_refused(&f, PARKED).await;
        let mut topic = usage.subscribe(&pool_source(PARKED)).await.unwrap();
        ops.adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        let again = until_shown(&mut topic, |report| {
            report
                .failure
                .as_ref()
                .is_some_and(|failure| failure.message != SEEDED)
        })
        .await;
        let failure = again.failure.unwrap();
        assert_eq!(failure.reason, UsageFailureReason::SignInExpired);
        assert!(
            failure.message.contains("still refused"),
            "{}",
            failure.message
        );
        manager.stop().await;
    });
}

#[test]
fn a_sign_in_while_another_login_is_active_ends_parked() {
    if !rooted("tests::signin_landing::a_sign_in_while_another_login_is_active_ends_parked") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        let before = native_login(&f);
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        assert_eq!((adopted.reason, adopted.error), (None, None));
        assert_eq!(native_login(&f), before);
        assert!(place_ids(&ops, Provider::Codex, PARKED).await.is_empty());
        manager.stop().await;
    });
}

#[test]
fn a_sign_in_beside_a_codex_api_key_leaves_the_key_unchanged() {
    if !rooted("tests::signin_landing::a_sign_in_beside_a_codex_api_key_leaves_the_key_unchanged") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        let native = r#"{"auth_mode":"apikey","OPENAI_API_KEY":"fixture-api-key"}"#;
        std::fs::write(f.native().join("auth.json"), native).unwrap();
        let added = ops
            .adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        assert!(added.error.is_none());
        assert!(place_ids(&ops, Provider::Codex, PARKED).await.is_empty());
        assert_eq!(native_login(&f).as_deref(), Some(native));
        manager.stop().await;
    });
}

#[test]
fn a_sign_in_with_an_empty_default_ends_active() {
    if !rooted("tests::signin_landing::a_sign_in_with_an_empty_default_ends_active") {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(Method::GET, CODEX_USAGE, answer(200, healthy()));
        let (f, ops, _, manager, _, usage) = services_on(http, Clock::system()).await;
        std::fs::remove_file(f.native().join("auth.json")).unwrap();
        let mut topic = usage.subscribe(&pool_source(PARKED)).await.unwrap();
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        let seen = shown_within(&mut topic, Duration::from_secs(3)).await;
        assert!(
            seen.iter().flatten().all(|report| report.failure.is_none()),
            "the activated login's pool usage showed a failure: {seen:?}"
        );
        assert!(seen.last().is_some_and(Option::is_none), "{seen:?}");
        assert_eq!(
            (adopted.account_id.as_str(), adopted.reason, adopted.error),
            (PARKED, None, None)
        );
        assert!(
            native_login(&f).is_some_and(|login| login.contains("refresh-B-new")),
            "{:?}",
            native_login(&f)
        );
        assert_eq!(place_ids(&ops, Provider::Codex, PARKED).await, ["default"]);
        ops.adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        let repaired = shown_within(&mut topic, Duration::from_secs(3)).await;
        assert!(
            repaired.iter().all(Option::is_none),
            "the repaired active login woke the pool: {repaired:?}"
        );
        let added = ops
            .adopt_signin(Provider::Codex, login("C"), None)
            .await
            .unwrap();
        assert!(
            place_ids(&ops, Provider::Codex, &added.account_id)
                .await
                .is_empty()
        );
        manager.stop().await;
    });
}

#[test]
fn a_refused_activation_ends_parked_with_its_reason() {
    if !rooted("tests::signin_landing::a_refused_activation_ends_parked_with_its_reason") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        std::fs::remove_file(f.native().join("auth.json")).unwrap();
        let mut running = f.lease(&f.native()).unwrap().unwrap();
        started(&mut running);
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("B"), Some(PARKED.into()))
            .await
            .unwrap();
        assert_eq!(adopted.reason.as_deref(), Some("account_in_use"));
        assert!(
            adopted
                .error
                .as_deref()
                .is_some_and(|message| message.contains("running session")),
            "{:?}",
            adopted.error
        );
        assert_eq!(native_login(&f), None);
        assert!(place_ids(&ops, Provider::Codex, PARKED).await.is_empty());
        Box::new(running).exited();
        manager.stop().await;
    });
}

async fn refresher(
    f: &Fixture,
    ops: &AccountOperations,
    manager: &CredentialManager,
) -> crate::oauth::Refresher {
    crate::oauth::Refresher::new(crate::oauth::RefreshDeps {
        pool: f.pool.clone(),
        lock: ops.lock().clone(),
        manager: manager.clone(),
        reconciler: Reconciler::new(f.pool.clone()),
        fence: minicode_runtime::WorkFence::open(f.db.clone())
            .await
            .unwrap(),
        events: crate::AccountEvents::new(),
        notices: Arc::new(|_| async {}.boxed()),
    })
}

async fn active_in_default_without_its_login(
    f: &Fixture,
    ops: &AccountOperations,
    manager: &CredentialManager,
) -> String {
    refresher(f, ops, manager)
        .await
        .heartbeat_step(Provider::Codex)
        .await;
    let account = ops
        .snapshot(Provider::Codex)
        .await
        .unwrap()
        .accounts
        .into_iter()
        .find(|view| view.place_ids == ["default"])
        .expect("the heartbeat records the login in default")
        .id;
    std::fs::remove_file(f.native().join("auth.json")).unwrap();
    account
}

#[test]
fn a_refused_activation_after_place_changed_says_why_it_was_not_activated() {
    if !rooted(
        "tests::signin_landing::a_refused_activation_after_place_changed_says_why_it_was_not_activated",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        let account = active_in_default_without_its_login(&f, &ops, &manager).await;
        let mut running = f.lease(&f.native()).unwrap().unwrap();
        started(&mut running);
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("A"), Some(account.clone()))
            .await
            .unwrap();
        assert_eq!(adopted.reason.as_deref(), Some("account_in_use"));
        assert!(
            adopted
                .error
                .as_deref()
                .is_some_and(|message| message.contains("running session")),
            "{:?}",
            adopted.error
        );
        assert_eq!(native_login(&f), None);
        assert!(place_ids(&ops, Provider::Codex, &account).await.is_empty());
        Box::new(running).exited();
        manager.stop().await;
    });
}

#[test]
fn a_sign_in_again_after_place_changed_ends_active_in_the_empty_default() {
    if !rooted(
        "tests::signin_landing::a_sign_in_again_after_place_changed_ends_active_in_the_empty_default",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        let account = active_in_default_without_its_login(&f, &ops, &manager).await;
        let adopted = ops
            .adopt_signin(Provider::Codex, signed_in_again("A"), Some(account.clone()))
            .await
            .unwrap();
        assert_eq!((adopted.reason, adopted.error), (None, None));
        assert!(
            native_login(&f).is_some_and(|login| login.contains("refresh-A-new")),
            "{:?}",
            native_login(&f)
        );
        assert_eq!(
            place_ids(&ops, Provider::Codex, &account).await,
            ["default"]
        );
        manager.stop().await;
    });
}

#[test]
fn the_heartbeat_still_activates_nothing() {
    if !rooted("tests::signin_landing::the_heartbeat_still_activates_nothing") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, _) =
            services_on(Arc::new(FakeHttp::default()), Clock::system()).await;
        let refresher = refresher(&f, &ops, &manager).await;
        refresher.heartbeat_step(Provider::Codex).await;
        assert_eq!(
            ops.snapshot(Provider::Codex)
                .await
                .unwrap()
                .accounts
                .iter()
                .filter(|view| view.place_ids == ["default"])
                .count(),
            1
        );
        std::fs::remove_file(f.native().join("auth.json")).unwrap();
        for _ in 0..=crate::sweep::ABSENT_SWEEPS_TO_ADOPT {
            refresher.heartbeat_step(Provider::Codex).await;
        }
        assert_eq!(native_login(&f), None);
        let snapshot = ops.snapshot(Provider::Codex).await.unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .all(|view| view.place_ids.is_empty()),
            "{:?}",
            snapshot.accounts
        );
        manager.stop().await;
    });
}

async fn claude_services() -> (Fixture, AccountOperations, CredentialManager) {
    let harness: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
        native: Arc::from(minicode_integrations::claude::harness()),
        writes: Arc::default(),
    });
    let (f, ops, _, manager, _, _) =
        services_with_codex(Arc::new(FakeHttp::default()), Clock::system(), harness).await;
    f.folder(".claude");
    (f, ops, manager)
}

fn claude_keychain(f: &Fixture) -> Option<String> {
    std::fs::read_to_string(f.home.join(".claude/keychain.json")).ok()
}

#[test]
fn a_claude_sign_in_with_an_empty_default_ends_active() {
    if !rooted("tests::signin_landing::a_claude_sign_in_with_an_empty_default_ends_active") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, manager) = claude_services().await;
        let adopted = ops
            .adopt_signin(Provider::Claude, claude_login(CLAUDE_ACCOUNT), None)
            .await
            .unwrap();
        assert_eq!(adopted.reason, None);
        assert!(
            claude_keychain(&f).is_some_and(|login| login.contains("refresh-b")),
            "{:?}",
            claude_keychain(&f)
        );
        assert_eq!(
            place_ids(&ops, Provider::Claude, &adopted.account_id).await,
            ["default"]
        );
        manager.stop().await;
    });
}

#[test]
fn a_claude_sign_in_beside_an_assigned_setup_token_ends_parked() {
    if !rooted("tests::signin_landing::a_claude_sign_in_beside_an_assigned_setup_token_ends_parked")
    {
        return;
    }
    runtime().block_on(async {
        let (f, ops, manager) = claude_services().await;
        let token = Credential::Token {
            token: "sk-ant-oat01-synthetic".into(),
            identity: None,
            expires_at: None,
        };
        let mut assigned = new_record(
            uuid::Uuid::new_v4().to_string(),
            Provider::Claude,
            &token,
            0,
        )
        .unwrap();
        assigned.token_place_ids = vec![NATIVE_PLACE.to_owned()];
        f.pool.save_parked(&assigned, Some(&token)).await.unwrap();
        let adopted = ops
            .adopt_signin(Provider::Claude, claude_login(CLAUDE_ACCOUNT), None)
            .await
            .unwrap();
        assert_eq!(adopted.reason, None);
        assert_eq!(claude_keychain(&f), None);
        assert!(
            place_ids(&ops, Provider::Claude, &adopted.account_id)
                .await
                .is_empty()
        );
        manager.stop().await;
    });
}
