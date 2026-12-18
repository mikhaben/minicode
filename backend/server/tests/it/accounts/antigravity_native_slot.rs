use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsActivateParams, AccountsPark, AccountsParkParams,
    AccountsSignInCode, AccountsSignInCodeParams, AccountsSignInStart, AccountsSignInStartParams,
    SignInFlow,
};
use serde_json::json;

use super::antigravity::{CODE, agy, ended, linked};

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_sign_in_park_and_activate_use_its_native_slot() {
    let (daemon, _fake) = agy(&["22-signin-methods", "23-signin-login", "24-signin-check"]);
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    linked(&client).await;
    client
        .call::<AccountsSignInCode>(AccountsSignInCodeParams {
            signin_id: started.signin_id,
            code: CODE.into(),
        })
        .await
        .unwrap();
    let account_id = ended(&client).await.account_id.expect("a pool account");
    let folder = daemon.sandbox().home().join(".gemini/antigravity-cli");
    assert!(folder.join("antigravity-oauth-token").exists());
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Antigravity,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    assert!(!folder.join("antigravity-oauth-token").exists());
    let parked = super::signin::snapshot(&client, AccountProvider::Antigravity).await;
    let place = &parked.places[0];
    assert!(place.login.is_none(), "{place:?}");
    assert!(
        parked
            .accounts
            .iter()
            .any(|account| account.id == account_id && account.place_ids.is_empty())
    );
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Antigravity,
            account_id,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    assert!(folder.join("antigravity-oauth-token").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_native_agy_token_auto_discovers_into_the_antigravity_pool() {
    let (daemon, _fake) = agy(&[]);
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let folder = daemon.sandbox().home().join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("antigravity-oauth-token"),
        json!({"token": {"access_token": "ya29.synthetic", "token_type": "Bearer",
            "refresh_token": "1//synthetic", "expiry": "2099-01-01T00:00:00Z"},
            "auth_method": "consumer",
            "userinfo": {"id": "g-native", "email": "native@example.com", "name": "Native User"}})
        .to_string(),
    )
    .unwrap();
    let snapshot = super::signin::snapshot(&client, AccountProvider::Antigravity).await;
    let place = snapshot
        .places
        .iter()
        .find(|place| place.id == "default")
        .expect("the Google place");
    let login = place.login.as_ref().expect("auto-discovered native login");
    let account = snapshot
        .accounts
        .iter()
        .find(|account| account.id == login.account_id)
        .expect("auto-discovered account record");
    assert_eq!(account.identity_key, "google:g-native");
    let identity = account.identity.as_ref().expect("Google identity");
    assert_eq!(identity.email.as_deref(), Some("native@example.com"));
    assert_eq!(identity.name.as_deref(), Some("Native User"));
}
