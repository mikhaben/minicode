use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsActivateParams, AccountsPark, AccountsParkParams,
    AccountsSignInCancel, AccountsSignInCancelParams, AccountsSignInCode, AccountsSignInCodeParams,
    AccountsSignInStart, AccountsSignInStartParams, AccountsSignInTopic, AccountsSignInTopicParams,
    AccountsSnapshot, AccountsTopic, AccountsTopicParams, ManagerState, SignInFlow, SignInProgress,
    SignInState,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::login::request;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient, wait_for_file};
pub(super) use crate::support::provider::FakeProvider;
mod recovery;

fn jwt(claims: Value) -> String {
    format!(
        "e30.{}.sig",
        URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes())
    )
}

pub(crate) fn codex_tokens(account: &str, user: &str, refresh: &str) -> Value {
    let exp = minicode_kernel::now_ms() / 1000 + 86_400;
    let auth = json!({ "chatgpt_account_id": account, "chatgpt_user_id": user });
    json!({
        "access_token": jwt(json!({ "exp": exp, "https://api.openai.com/auth": auth })),
        "refresh_token": refresh,
        "id_token": jwt(json!({ "email": format!("{user}@example.com"), "https://api.openai.com/auth": auth })),
        "expires_in": 86_400,
    })
}

pub(crate) fn codex_auth(tokens: &Value) -> String {
    json!({
        "OPENAI_API_KEY": null,
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": tokens["access_token"],
            "refresh_token": tokens["refresh_token"],
            "id_token": tokens["id_token"],
        },
        "last_refresh": "2026-10-12T00:00:00Z",
    })
    .to_string()
}

fn daemon(provider: &FakeProvider, pauses: &[&str]) -> Daemon {
    let mut env = vec![("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base())];
    if !pauses.is_empty() {
        env.push(("MINICODE_TEST_PAUSE".to_owned(), pauses.join(",")));
    }
    Daemon::new(DaemonOptions { env })
}

pub(crate) async fn managing(client: &TestClient) {
    managing_seen_by(client, AccountProvider::Codex).await;
}

pub(crate) async fn managing_seen_by(client: &TestClient, provider: AccountProvider) {
    let manage = json!({ "key": "accounts.manageCredentials", "value": true });
    client
        .request(request("settings.set", manage))
        .await
        .unwrap();
    let mut accounts = client
        .subscribe::<AccountsTopic>(AccountsTopicParams { provider })
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = accounts.next().await else {
            panic!("the accounts topic sent something else");
        };
        if data.manager.status == ManagerState::Managing {
            return;
        }
    }
}

pub(crate) async fn snapshot(client: &TestClient, provider: AccountProvider) -> AccountsSnapshot {
    let mut accounts = client
        .subscribe::<AccountsTopic>(AccountsTopicParams { provider })
        .await
        .unwrap();
    match accounts.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("the accounts topic opened with {other:?}"),
    }
}

fn claude_records(daemon: &Daemon) -> Vec<(String, String, bool)> {
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let mut rows = db
        .prepare("SELECT id, identity_key FROM account_records WHERE provider = 'claude'")
        .unwrap();
    rows.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })
    .unwrap()
    .map(|row| {
        let (id, key) = row.unwrap();
        let pooled = daemon
            .data(&format!("accounts/claude/{id}/credential.json"))
            .exists();
        (id, key, pooled)
    })
    .collect()
}

async fn settled(client: &TestClient, provider: AccountProvider) -> SignInProgress {
    let mut topic = client
        .subscribe::<AccountsSignInTopic>(AccountsSignInTopicParams { provider })
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = topic.next().await else {
            panic!("the sign-in topic sent something else");
        };
        if let Some(progress) = data
            && !matches!(
                progress.state,
                SignInState::Waiting | SignInState::Exchanging | SignInState::Adopting
            )
        {
            return progress;
        }
    }
}

async fn start(
    client: &TestClient,
    provider: AccountProvider,
    flow: SignInFlow,
) -> Result<SignInProgress, CallError> {
    client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider,
            flow,
            account_id: None,
        })
        .await
}

fn query(url: &str, name: &str) -> String {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap()
}

async fn callback(url: &str, code: &str) {
    let redirect = url::Url::parse(&query(url, "redirect_uri")).unwrap();
    let target = format!(
        "{}?code={code}&state={}",
        redirect.path(),
        query(url, "state")
    );
    let mut stream = TcpStream::connect(("127.0.0.1", redirect.port().unwrap()))
        .await
        .unwrap();
    stream
        .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
}

fn script_claude(provider: &FakeProvider) {
    provider.script(
        "/v1/oauth/token",
        200,
        json!({ "access_token": "claude-access", "refresh_token": "claude-refresh",
            "expires_in": 28_800, "scope": "user:inference user:profile" }),
    );
    provider.script(
        "/api/oauth/profile",
        200,
        json!({ "account": { "uuid": "acc-1", "email_address": "c@example.com" },
            "organization": { "uuid": "org-1" } }),
    );
}

async fn claude_code_signin(client: &TestClient) -> SignInProgress {
    let started = start(client, AccountProvider::Claude, SignInFlow::Code)
        .await
        .unwrap();
    assert_eq!(started.state, SignInState::Waiting);
    let url = started.url.clone().unwrap();
    assert_eq!(
        query(&url, "redirect_uri"),
        "https://console.anthropic.com/oauth/code/callback"
    );
    client
        .call::<AccountsSignInCode>(AccountsSignInCodeParams {
            signin_id: started.signin_id.clone(),
            code: format!("the-code#{}", query(&url, "state")),
        })
        .await
        .unwrap();
    started
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_code_flow_parks_a_login() {
    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let mut daemon = daemon(&provider, &[]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let started = claude_code_signin(&client).await;
    let done = settled(&client, AccountProvider::Claude).await;
    assert_eq!(done.state, SignInState::Succeeded, "{done:?}");
    assert_eq!(done.signin_id, started.signin_id);
    let [exchange] = &provider.bodies("/v1/oauth/token")[..] else {
        panic!("one exchange");
    };
    let exchange: Value = serde_json::from_str(exchange).unwrap();
    assert_eq!(exchange["grant_type"], "authorization_code");
    assert_eq!(exchange["code"], "the-code");
    assert_eq!(
        exchange["state"],
        query(started.url.as_deref().unwrap(), "state")
    );
    let id = done.account_id.clone().unwrap();
    assert_eq!(
        claude_records(&daemon),
        [(id, "acc-1/org-1".to_owned(), true)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_device_flow_activates_a_login_into_an_empty_default() {
    let provider = FakeProvider::start().await;
    provider.script(
        "/api/accounts/deviceauth/usercode",
        200,
        json!({ "user_code": "ABCD-1234", "device_auth_id": "dev-1", "interval": 3 }),
    );
    provider.script("/api/accounts/deviceauth/token", 403, json!({}));
    provider.script(
        "/api/accounts/deviceauth/token",
        200,
        json!({ "authorization_code": "auth-1", "code_verifier": "openai-verifier" }),
    );
    provider.script("/oauth/token", 200, codex_tokens("acct-1", "user-1", "r1"));
    let mut daemon = daemon(&provider, &[]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Device)
        .await
        .unwrap();
    assert_eq!(started.user_code.as_deref(), Some("ABCD-1234"));
    assert_eq!(
        started.url.as_deref(),
        Some("https://auth.openai.com/codex/device")
    );
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(done.state, SignInState::Succeeded, "{done:?}");
    let [exchange] = &provider.bodies("/oauth/token")[..] else {
        panic!("one exchange");
    };
    assert!(exchange.contains("code=auth-1"), "{exchange}");
    assert!(
        exchange.contains("code_verifier=openai-verifier"),
        "{exchange}"
    );
    assert!(
        exchange.contains("redirect_uri=https%3A%2F%2Fauth.openai.com%2Fdeviceauth%2Fcallback"),
        "{exchange}"
    );
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [account] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(account.identity_key, "acct-1/user-1");
    assert_eq!(
        (
            account.place_ids.as_slice(),
            account.pooled,
            done.reason.as_deref()
        ),
        (["default".to_owned()].as_slice(), false, None)
    );
    assert_eq!(place_refresh(&daemon), "r1");
}

fn place_refresh(daemon: &Daemon) -> String {
    let auth = std::fs::read_to_string(daemon.sandbox().home().join(".codex/auth.json")).unwrap();
    let auth: Value = serde_json::from_str(&auth).unwrap();
    auth["tokens"]["refresh_token"].as_str().unwrap().to_owned()
}

async fn active_codex(provider: &FakeProvider, pauses: &[&str]) -> (Daemon, TestClient, String) {
    provider.script("/oauth/token", 200, codex_tokens("acct-1", "user-1", "r1"));
    let mut daemon = daemon(provider, pauses);
    let codex = daemon.sandbox().home().join(".codex");
    std::fs::create_dir(&codex).unwrap();
    std::fs::write(
        codex.join("auth.json"),
        codex_auth(&codex_tokens("acct-1", "user-1", "r0")),
    )
    .unwrap();
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let parked = client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Codex,
            account_id: parked.id.clone(),
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    assert_eq!(place_refresh(&daemon), "r0");
    (daemon, client, parked.id)
}

async fn repaired(daemon: &Daemon, client: &TestClient, id: &str) {
    let accounts = snapshot(client, AccountProvider::Codex).await.accounts;
    let [account] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(account.id, id);
    assert_eq!(account.place_ids, ["default"]);
    assert!(!account.pooled, "the old chain was parked");
    assert_eq!(place_refresh(daemon), "r1");
}

#[tokio::test(flavor = "multi_thread")]
async fn repair_of_an_active_login_keeps_the_new_chain() {
    let provider = FakeProvider::start().await;
    let (daemon, client, id) = active_codex(&provider, &[]).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (
            done.state,
            done.account_id.as_deref(),
            done.reason.as_deref()
        ),
        (SignInState::Succeeded, Some(id.as_str()), None),
        "{done:?}"
    );
    repaired(&daemon, &client, &id).await;
}

async fn killed_at(provider: &FakeProvider, point: &str) -> (Daemon, TestClient, String) {
    let (mut daemon, client, id) = active_codex(provider, &[point]).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    drop(client);
    daemon.kill9();
    daemon.restart();
    let client = daemon.connect().await;
    managing(&client).await;
    (daemon, client, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_after_written_finishes_the_repair() {
    let provider = FakeProvider::start().await;
    let (daemon, client, id) = killed_at(&provider, "accounts.signin.after_written").await;
    repaired(&daemon, &client, &id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_at_each_repair_step_keeps_one_consistent_login() {
    for (point, chain) in [
        ("accounts.signin.after_exchange", "r0"),
        ("accounts.signin.after_secret", "r0"),
        ("accounts.signin.after_slot", "r1"),
    ] {
        let provider = FakeProvider::start().await;
        let (daemon, client, id) = killed_at(&provider, point).await;
        let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
        let [account] = &accounts[..] else {
            panic!("{point}: {accounts:?}");
        };
        assert_eq!(
            (
                account.id.as_str(),
                account.place_ids.as_slice(),
                account.pooled
            ),
            (id.as_str(), ["default".to_owned()].as_slice(), false),
            "{point}"
        );
        assert_eq!(place_refresh(&daemon), chain, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_after_a_new_secret_keeps_the_account() {
    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let point = "accounts.signin.after_secret";
    let mut daemon = daemon(&provider, &[point]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    claude_code_signin(&client).await;
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    drop(client);
    daemon.kill9();
    daemon.restart();
    let client = daemon.connect().await;
    managing(&client).await;
    let records = claude_records(&daemon);
    let [(_, key, pooled)] = &records[..] else {
        panic!("{records:?}");
    };
    assert_eq!((key.as_str(), *pooled), ("acc-1/org-1", true));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_externally_changed_place_keeps_the_new_login_parked() {
    let provider = FakeProvider::start().await;
    let point = "accounts.signin.after_exchange";
    let (daemon, client, id) = active_codex(&provider, &[point]).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
    std::fs::write(
        daemon.sandbox().home().join(".codex/auth.json"),
        codex_auth(&codex_tokens("acct-2", "user-2", "other")),
    )
    .unwrap();
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (
            done.state,
            done.account_id.as_deref(),
            done.reason.as_deref()
        ),
        (
            SignInState::Succeeded,
            Some(id.as_str()),
            Some("place_changed")
        ),
        "{done:?}"
    );
    assert_eq!(place_refresh(&daemon), "other");
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let account = accounts.iter().find(|account| account.id == id).unwrap();
    assert!(
        account.pooled && account.place_ids.is_empty(),
        "{account:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_place_keeps_the_new_login_parked() {
    let provider = FakeProvider::start().await;
    let (daemon, client, id) = active_codex(&provider, &[]).await;
    let auth = daemon.sandbox().home().join(".codex/auth.json");
    std::fs::write(&auth, "{ not json").unwrap();
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (
            done.state,
            done.account_id.as_deref(),
            done.reason.as_deref()
        ),
        (
            SignInState::Succeeded,
            Some(id.as_str()),
            Some("place_unreadable")
        ),
        "{done:?}"
    );
    assert!(
        daemon
            .data(&format!("accounts/codex/{id}/credential.json"))
            .exists(),
        "the new login wasn't parked"
    );
    assert_eq!(std::fs::read_to_string(&auth).unwrap(), "{ not json");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fenced_folder_keeps_the_new_login_parked() {
    let provider = FakeProvider::start().await;
    let (mut daemon, client, id) = active_codex(&provider, &[]).await;
    drop(client);
    daemon.kill9();
    let auth = daemon.sandbox().home().join(".codex/auth.json");
    let readable = std::fs::read_to_string(&auth).unwrap();
    let row = json!([{ "type": "written", "placeId": "default", "accountId": id,
        "fingerprint": { "accessSha": null, "refreshSha": "unsettled" } }]);
    let places = json!([{ "placeId": "default",
        "path": daemon.sandbox().home().join(".codex").display().to_string() }]);
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    db.execute(
        "INSERT INTO account_operations \
         (op_id, kind, provider, state, places, entries, created_at, updated_at) \
         VALUES ('op-unsettled', 'move', 'codex', 'pending', ?1, ?2, 0, 0)",
        [places.to_string(), row.to_string()],
    )
    .unwrap();
    drop(db);
    std::fs::write(&auth, "{ not json").unwrap();
    daemon.restart();
    let client = daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Opencode).await;
    std::fs::write(&auth, &readable).unwrap();
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (
            done.state,
            done.account_id.as_deref(),
            done.reason.as_deref()
        ),
        (
            SignInState::Succeeded,
            Some(id.as_str()),
            Some("recovery_pending")
        ),
        "{done:?}"
    );
    assert!(
        daemon
            .data(&format!("accounts/codex/{id}/credential.json"))
            .exists(),
        "the new login wasn't parked"
    );
    assert_eq!(place_refresh(&daemon), "r0");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_changed_before_the_repair_write_is_left_as_it_is() {
    let provider = FakeProvider::start().await;
    let point = "accounts.signin.after_written";
    let (daemon, client, id) = active_codex(&provider, &[point]).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
    std::fs::write(
        daemon.sandbox().home().join(".codex/auth.json"),
        codex_auth(&codex_tokens("acct-2", "user-2", "other")),
    )
    .unwrap();
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (done.state, done.reason.as_deref()),
        (SignInState::Succeeded, Some("place_changed")),
        "{done:?}"
    );
    assert_eq!(place_refresh(&daemon), "other");
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let account = accounts.iter().find(|account| account.id == id).unwrap();
    assert!(account.pooled, "{account:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_leaves_a_repair_whose_folder_moved_on() {
    let provider = FakeProvider::start().await;
    let point = "accounts.signin.after_written";
    let (mut daemon, client, id) = active_codex(&provider, &[point]).await;
    let started = start(&client, AccountProvider::Codex, SignInFlow::Loopback)
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{point}.reached")),
    );
    drop(client);
    daemon.kill9();
    std::fs::write(
        daemon.sandbox().home().join(".codex/auth.json"),
        codex_auth(&codex_tokens("acct-1", "user-1", "r9")),
    )
    .unwrap();
    daemon.restart();
    let client = daemon.connect().await;
    managing(&client).await;
    assert_eq!(place_refresh(&daemon), "r9");
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let [account] = &accounts[..] else {
        panic!("{accounts:?}");
    };
    assert_eq!(
        (account.id.as_str(), account.place_ids.as_slice()),
        (id.as_str(), ["default".to_owned()].as_slice())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_whose_account_left_lands_as_a_new_account() {
    let provider = FakeProvider::start().await;
    let (daemon, client, id) = active_codex(&provider, &[]).await;
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Codex,
            flow: SignInFlow::Loopback,
            account_id: Some(id.clone()),
        })
        .await
        .unwrap();
    let work = daemon.sandbox().home().join("codex-work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("config.toml"), "").unwrap();
    let change = json!({ "harness": "codex", "path": work.display().to_string() });
    client
        .request(request("providers.setDataFolder", change))
        .await
        .unwrap();
    callback(started.url.as_deref().unwrap(), "loop-code").await;
    let done = settled(&client, AccountProvider::Codex).await;
    assert_eq!(
        (done.state, done.reason.as_deref()),
        (SignInState::Succeeded, Some("unknown_account")),
        "{done:?}"
    );
    let landed = done.account_id.clone().unwrap();
    assert_ne!(landed, id);
    let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
    let account = accounts
        .iter()
        .find(|account| account.id == landed)
        .unwrap();
    assert_eq!(account.place_ids, ["default"], "{account:?}");
    let auth = std::fs::read_to_string(work.join("auth.json")).unwrap();
    assert!(
        auth.contains("r1"),
        "the new data folder holds another login"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_before_exchange_writes_nothing() {
    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let mut daemon = daemon(&provider, &[]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let started = start(&client, AccountProvider::Claude, SignInFlow::Code)
        .await
        .unwrap();
    let cancelled = client
        .call::<AccountsSignInCancel>(AccountsSignInCancelParams {
            signin_id: started.signin_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(cancelled.state, SignInState::Cancelled);
    assert_eq!(
        settled(&client, AccountProvider::Claude).await.state,
        SignInState::Cancelled
    );
    assert!(provider.bodies("/v1/oauth/token").is_empty());
    assert!(claude_records(&daemon).is_empty());
    start(&client, AccountProvider::Claude, SignInFlow::Code)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_exchange_is_refused() {
    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let point = "accounts.signin.after_exchange";
    let mut daemon = daemon(&provider, &[point]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let started = claude_code_signin(&client).await;
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
    let Err(CallError::Server(refused)) = client
        .call::<AccountsSignInCancel>(AccountsSignInCancelParams {
            signin_id: started.signin_id.clone(),
        })
        .await
    else {
        panic!("a cancel after the exchange was accepted");
    };
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("signin_committing"))
    );
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    assert_eq!(
        settled(&client, AccountProvider::Claude).await.state,
        SignInState::Succeeded
    );
    assert_eq!(claude_records(&daemon).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_waits_for_a_sign_in_that_spent_its_code() {
    use minicode_protocol::backend::{
        BackendReleaseUpdate, BackendReserveUpdate, NoParams, ReserveDeclined, ReserveUpdateParams,
    };

    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let point = "accounts.signin.after_exchange";
    let mut daemon = daemon(&provider, &[point]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let build = ReserveUpdateParams {
        build_id: "a".repeat(64),
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !client
            .call::<BackendReserveUpdate>(build.clone())
            .await
            .unwrap()
            .reserved
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the daemon's startup work ends");
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();
    claude_code_signin(&client).await;
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
    let reserved = client.call::<BackendReserveUpdate>(build).await.unwrap();
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    assert_eq!(
        settled(&client, AccountProvider::Claude).await.state,
        SignInState::Succeeded,
        "{reserved:?}"
    );
    assert_eq!(
        (reserved.reserved, reserved.reason),
        (false, Some(ReserveDeclined::RunningWork))
    );
    assert_eq!(claude_records(&daemon).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_start_is_refused() {
    let provider = FakeProvider::start().await;
    let mut daemon = daemon(&provider, &[]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    start(&client, AccountProvider::Claude, SignInFlow::Code)
        .await
        .unwrap();
    let Err(CallError::Server(refused)) =
        start(&client, AccountProvider::Claude, SignInFlow::Loopback).await
    else {
        panic!("a second sign-in started");
    };
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("signin_running"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_is_refused_to_a_paired_device() {
    let daemon = Daemon::start(DaemonOptions::default());
    let mut phone = crate::transport::auth::paired_mobile(&daemon, "phone-signin").await;
    phone
        .send(&crate::transport::req(
            1,
            "accounts.signin.start",
            json!({ "provider": "claude", "flow": "loopback" }),
            None,
        ))
        .await;
    let error = phone.res(1).await.0.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("loopback_not_local"))
    );
}
