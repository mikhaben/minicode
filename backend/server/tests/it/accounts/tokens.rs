use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::accounts::{
    AccountKind, AccountProvider, AccountsActivate, AccountsActivateParams, AccountsAddToken,
    AccountsAddTokenParams, AccountsMove, AccountsMoveParams, AccountsPark, AccountsParkParams,
    AccountsRevealToken, AccountsRevealTokenParams, AccountsSnapshot,
};
use serde_json::json;

use super::signin::{FakeProvider, managing_seen_by, snapshot};
use crate::flow::{Flow, Follower, create, idle, send, texts};
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::support::alive;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;

const TOKEN: &str = "sk-ant-oat01-fixture-token";

#[tokio::test(flavor = "multi_thread")]
async fn the_folders_own_login_takes_its_place_back_from_an_assigned_token() {
    let provider = FakeProvider::start().await;
    provider.script("/v1/messages", 200, json!({}));
    let tools = tempfile::Builder::new()
        .prefix("mctools")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _log) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    let daemon = Daemon::start(DaemonOptions { env });
    let (credentials, blob) = claude_native_login(&daemon);
    std::fs::create_dir_all(daemon.sandbox().home().join(".pi/agent")).unwrap();
    let client = daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Claude).await;

    let token = client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: TOKEN.into(),
        })
        .await
        .unwrap();
    let revealed = client
        .call::<AccountsRevealToken>(AccountsRevealTokenParams {
            provider: AccountProvider::Claude,
            account_id: token.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(revealed.token, TOKEN);
    let login = snapshot(&client, AccountProvider::Claude)
        .await
        .accounts
        .into_iter()
        .find(|account| account.kind == AccountKind::Oauth)
        .expect("the folder's own login has no account");
    match client
        .call::<AccountsRevealToken>(AccountsRevealTokenParams {
            provider: AccountProvider::Claude,
            account_id: login.id.clone(),
        })
        .await
    {
        Err(CallError::Server(error)) => assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("not_a_token"))
        ),
        other => panic!("an OAuth login was shown as a token: {other:?}"),
    }

    let activate = |account_id: String| AccountsActivateParams {
        provider: AccountProvider::Claude,
        account_id,
        place_id: "default".into(),
        force: false,
        keep_running: false,
    };
    client
        .call::<AccountsActivate>(activate(token.id.clone()))
        .await
        .unwrap();
    let place = snapshot(&client, AccountProvider::Claude).await.places;
    assert_eq!(
        place[0]
            .login
            .as_ref()
            .map(|login| login.account_id.as_str()),
        Some(token.id.as_str())
    );
    match client
        .call::<AccountsMove>(AccountsMoveParams {
            provider: AccountProvider::Claude,
            from_place_id: "default".into(),
            to_place_id: "@pi".into(),
            force: false,
        })
        .await
    {
        Err(CallError::Server(error)) => assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("token_assigned"))
        ),
        other => panic!("a move out of a folder with a token went ahead: {other:?}"),
    }
    let place = snapshot(&client, AccountProvider::Claude).await.places;
    assert_eq!(
        place[0]
            .login
            .as_ref()
            .map(|login| login.account_id.as_str()),
        Some(token.id.as_str())
    );

    let moved = client
        .call::<AccountsActivate>(activate(login.id.clone()))
        .await
        .unwrap();
    assert_eq!(moved.displaced.map(|view| view.id), Some(token.id.clone()));
    let after = snapshot(&client, AccountProvider::Claude).await;
    assert_eq!(
        after.places[0]
            .login
            .as_ref()
            .map(|held| held.account_id.as_str()),
        Some(login.id.as_str())
    );
    let token_view = after
        .accounts
        .iter()
        .find(|account| account.id == token.id)
        .unwrap();
    assert!(token_view.place_ids.is_empty(), "{token_view:?}");
    assert_eq!(std::fs::read_to_string(&credentials).unwrap(), blob);
}

fn in_folder(snapshot: &AccountsSnapshot) -> Option<&str> {
    snapshot.places[0]
        .login
        .as_ref()
        .map(|login| login.account_id.as_str())
}

fn refusal<T: std::fmt::Debug>(call: Result<T, CallError>) -> (ErrorCode, Option<String>) {
    match call {
        Err(CallError::Server(error)) => (error.code, error.reason),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn activate_in_folder(
    client: &TestClient,
    account_id: &str,
    keep_running: bool,
) -> Result<minicode_protocol::accounts::AccountMoveResult, CallError> {
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Claude,
            account_id: account_id.into(),
            place_id: "default".into(),
            force: false,
            keep_running,
        })
        .await
}

async fn park_folder(
    client: &TestClient,
    keep_running: bool,
) -> Result<minicode_protocol::accounts::AccountView, CallError> {
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Claude,
            place_id: "default".into(),
            force: false,
            keep_running,
        })
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_change_can_leave_running_sessions_on_their_login() {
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
        Fake::new_in("claude", &["flow/turn.jsonl"], tools.path()),
        &env,
    );
    let (credentials, blob) = claude_native_login(&flow.daemon);
    let client = flow.daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Claude).await;

    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower
        .until("the turn to settle", |value| {
            idle(value) && texts(value, "assistant") == ["Hello, world."]
        })
        .await;
    let warm = flow.fake.starts()[0].pid;
    assert!(alive(warm));

    let token = client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: TOKEN.into(),
        })
        .await
        .unwrap();
    let login = snapshot(&client, AccountProvider::Claude)
        .await
        .accounts
        .into_iter()
        .find(|account| account.kind == AccountKind::Oauth)
        .expect("the folder's own login has no account");
    assert_eq!(
        refusal(activate_in_folder(&client, &token.id, false).await),
        (ErrorCode::Busy, Some("account_in_use".to_owned())),
        "the warm process doesn't occupy the folder, so nothing below proves it kept running"
    );

    activate_in_folder(&client, &token.id, true).await.unwrap();
    assert_eq!(
        in_folder(&snapshot(&client, AccountProvider::Claude).await),
        Some(token.id.as_str())
    );
    assert!(
        alive(warm),
        "assigning the token stopped the running process"
    );

    let parked = park_folder(&client, true).await.unwrap();
    assert_eq!(parked.id, token.id);
    let after = snapshot(&client, AccountProvider::Claude).await;
    assert_eq!(in_folder(&after), Some(login.id.as_str()));
    assert!(alive(warm), "parking the token stopped the running process");

    assert_eq!(
        refusal(park_folder(&client, true).await),
        (
            ErrorCode::Conflict,
            Some("keep_running_unsupported".to_owned())
        )
    );
    assert_eq!(std::fs::read_to_string(&credentials).unwrap(), blob);
    assert!(alive(warm));

    activate_in_folder(&client, &token.id, true).await.unwrap();
    let moved = activate_in_folder(&client, &login.id, true).await.unwrap();
    assert_eq!(moved.displaced.map(|view| view.id), Some(token.id.clone()));
    assert_eq!(
        in_folder(&snapshot(&client, AccountProvider::Claude).await),
        Some(login.id.as_str())
    );
    assert!(
        alive(warm),
        "the folder's own login took its place back by stopping the process"
    );
    assert_eq!(std::fs::read_to_string(&credentials).unwrap(), blob);
}
