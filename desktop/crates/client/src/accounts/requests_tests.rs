use super::*;
use minicode_protocol::accounts::{AccountProvider, AccountsSnapshot};
use serde_json::json;

fn token_elsewhere() -> (ProviderLogins, AccountsSnapshot) {
    let place = |id: &str, login: Option<&str>| json!({"id": id, "provider": "claude", "path": format!("/synthetic/{id}"), "native": true, "liveSessions": 0, "harness": "claude", "label": id, "spawnable": true, "login": login.map(|account| json!({"accountId": account, "kind": "token"}))});
    let snapshot: AccountsSnapshot = serde_json::from_value(json!({
        "accounts": [{"id": "token", "provider": "claude", "kind": "token", "identityKey": "t", "placeIds": ["default"], "createdAt": 0, "pooled": true, "status": "ok"}],
        "places": [place("default", Some("token")), place("work", None)],
        "manager": {"status": "managing"},
    }))
    .expect("a snapshot");
    let view = rules::provider_logins_view(
        LoginProvider::Claude,
        Some(&snapshot),
        &Default::default(),
        &Default::default(),
    );
    (view, snapshot)
}

#[test]
fn a_token_placed_elsewhere_previews_and_sends_activate() {
    let (view, snapshot) = token_elsewhere();
    let login = &view.logins[0];
    let action = rules::account_place_action(&view, login, Some(&snapshot)).expect("an action");
    let mut draft = PlaceDraft::new(&view, login, action, Some(&snapshot));
    draft.choose("work");
    let (call, change) = draft.prepare(&view, Some(&snapshot)).expect("a request");
    assert_eq!(change.action, PlaceAction::Activate);
    assert!(
        matches!(call, AccountCall::Activate(params) if params.place_id == "work" && params.account_id == "token")
    );
}

#[test]
fn an_unlisted_destination_is_refused_before_sending() {
    let (view, snapshot) = token_elsewhere();
    let mut draft = PlaceDraft::new(
        &view,
        &view.logins[0],
        PlaceAction::Activate,
        Some(&snapshot),
    );
    draft.choose("nowhere");
    assert_eq!(
        draft.prepare(&view, Some(&snapshot)).err(),
        Some(PlaceProblem::NoDestination)
    );
    draft.account = "gone".into();
    assert_eq!(
        draft.prepare(&view, Some(&snapshot)).err(),
        Some(PlaceProblem::LoginGone)
    );
}

#[test]
fn an_oauth_login_behind_a_token_at_its_own_place_can_be_activated_there() {
    let snapshot: AccountsSnapshot = serde_json::from_value(json!({
        "accounts": [
            {"id": "own", "provider": "claude", "kind": "oauth", "identityKey": "own", "placeIds": ["native"], "createdAt": 0, "pooled": true, "status": "ok"},
            {"id": "token", "provider": "claude", "kind": "token", "identityKey": "token", "placeIds": ["native"], "createdAt": 0, "pooled": true, "status": "ok"}
        ],
        "places": [{"id": "native", "provider": "claude", "path": "/synthetic", "native": true, "liveSessions": 2, "harness": "claude", "label": "Claude", "spawnable": true, "login": {"kind": "token", "accountId": "token"}}],
        "manager": {"status": "managing"},
    }))
    .expect("a snapshot");
    let view = rules::provider_logins_view(
        LoginProvider::Claude,
        Some(&snapshot),
        &Default::default(),
        &Default::default(),
    );
    let draft = |account: &str, keep: bool| PlaceDraft {
        provider: AccountProvider::Claude,
        account: account.into(),
        action: PlaceAction::Activate,
        from: String::new(),
        to: "native".into(),
        keep,
        force: !keep,
    };
    let (call, _) = draft("own", false)
        .prepare(&view, Some(&snapshot))
        .expect("the token's place is the login's own");
    assert!(
        matches!(call, AccountCall::Activate(params) if params.account_id == "own" && params.place_id == "native" && params.force && !params.keep_running)
    );
    assert_eq!(
        draft("token", false).prepare(&view, Some(&snapshot)).err(),
        Some(PlaceProblem::NoDestination),
        "the login already in use there has nothing to activate"
    );
}

#[test]
fn choosing_another_destination_drops_keep_running() {
    let (view, snapshot) = token_elsewhere();
    let mut draft = PlaceDraft::new(
        &view,
        &view.logins[0],
        PlaceAction::Activate,
        Some(&snapshot),
    );
    draft.keep = true;
    draft.choose("work");
    assert!(draft.keep, "the same destination keeps the choice");
    draft.choose("default");
    assert!(!draft.keep);
}

#[test]
fn only_codex_retries_a_busy_loopback_port_and_remote_falls_back_to_each_providers_flow() {
    for (provider, reason, expected) in [
        (
            LoginProvider::Claude,
            "loopback_not_local",
            Some(SignInFlow::Code),
        ),
        (
            LoginProvider::Codex,
            "loopback_not_local",
            Some(SignInFlow::Device),
        ),
        (
            LoginProvider::Codex,
            "port_in_use",
            Some(SignInFlow::Device),
        ),
        (LoginProvider::Claude, "port_in_use", None),
        (
            LoginProvider::Antigravity,
            "loopback_not_local",
            Some(SignInFlow::Code),
        ),
    ] {
        assert_eq!(
            sign_in_fallback(provider, SignInFlow::Loopback, Some(reason)),
            expected,
            "{provider:?} {reason}"
        );
    }
    assert_eq!(
        sign_in_fallback(
            LoginProvider::Codex,
            SignInFlow::Device,
            Some("port_in_use")
        ),
        None
    );
    assert_eq!(
        sign_in_fallback(
            LoginProvider::Codex,
            SignInFlow::Loopback,
            Some("forbidden")
        ),
        None
    );
}

#[test]
fn a_reset_needs_the_identity_first_then_a_folder() {
    let request = |identity: Option<&'static str>, place: Option<&'static str>| ResetRequest {
        provider: AccountProvider::Codex,
        account: "one",
        place_id: place,
        credit: "credit",
        identity,
        key: "key".into(),
    };
    assert_eq!(
        reset_intent(request(None, None)).err(),
        Some(ResetProblem::NoIdentity)
    );
    assert_eq!(
        reset_intent(request(Some("id"), None)).err(),
        Some(ResetProblem::NoPlace)
    );
    let intent = reset_intent(request(Some("id"), Some("default"))).expect("an intent");
    assert_eq!(
        (intent.identity.as_str(), intent.place_id.as_str()),
        ("id", "default")
    );
}

#[test]
fn a_name_over_48_utf16_units_is_refused_with_its_length() {
    assert_eq!(label_problem(&"a".repeat(48)), None);
    assert_eq!(
        label_problem(&"😀".repeat(25)).as_deref(),
        Some("Name is limited to 48 characters; entered 50. Shorten it.")
    );
}
