use super::rotation::{
    AFTER_PASS, codex_places_daemon, create_session, next_pass, pass_ended, reading, store,
};
use super::signin::{FakeProvider, managing_seen_by, snapshot};
use crate::flow::{Flow, Follower, command, create};
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::sessions::scripts::continues;
use crate::support::daemon::{TestClient, wait_for_file};
use crate::support::fake::{Fake, stdin};
use minicode_client::Step;
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountRotationState, AccountView, AccountsActivate,
    AccountsActivateParams, AccountsRotationSet, AccountsTopic, AccountsTopicParams,
    LimitWindowKind,
};
use minicode_protocol::sessions::{
    Block, FallbackReason, HostSession, SessionStatus, SessionsSend, SessionsUpdate,
    SessionsUsageLimitUpdate, TurnFallback,
};
use minicode_protocol::settings::{SettingsSet, SettingsSetParams};
use serde_json::json;

const LIMITED: &str = "accounts/rotation-limited.jsonl";
const LIMITED_TILL_2100: &str = "accounts/rotation-limited-reset.jsonl";
const LIMITED_TILL_2023: &str = "accounts/rotation-limited-reset-passed.jsonl";
const RESUMED: &str = "accounts/rotation-resumed.jsonl";
const LIMITED_THEN_CONTINUED: &str = "accounts/rotation-limited-then-continued.jsonl";
const MODEL_MISSING: &str = "accounts/rotation-model-missing.jsonl";
const FALLBACK_MODEL: &str = "codex:gpt-5.5-mini";
const BEFORE_ACTIVATION: &str = "accounts.rotation.before_activation";
const BEFORE_DISPATCH: &str = "sessions.rotation.before_dispatch";

const NONE_SELECTED: &str = "Couldn't switch account: no other login is selected";

async fn logins(client: &TestClient) -> (AccountView, AccountView) {
    let accounts = snapshot(client, AccountProvider::Codex).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.iter().any(|place| place == "default"))
        .expect("the place's login")
        .clone();
    let other = accounts
        .accounts
        .iter()
        .find(|account| account.id != current.id)
        .expect("the other login")
        .clone();
    (current, other)
}

fn readings(flow: &Flow, current: &AccountView, place: f64, other: &AccountView, used: f64) {
    readings_at(flow, current, place, other, used, minicode_kernel::now_ms());
}

fn readings_at(
    flow: &Flow,
    current: &AccountView,
    place: f64,
    other: &AccountView,
    used: f64,
    now: i64,
) {
    let db = store(&flow.daemon);
    for (source, result) in [
        (
            "place:codex:default".to_owned(),
            reading(&current.identity_key, place, now),
        ),
        (
            format!("pool:codex:{}", other.id),
            reading(&other.identity_key, used, now),
        ),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![source, result, now],
        )
        .unwrap();
    }
}

async fn rotation(client: &TestClient, enabled: bool) {
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled,
        })
        .await
        .unwrap();
}

async fn include(client: &TestClient, account_id: &str, included: bool) {
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Account {
            provider: AccountProvider::Codex,
            account_id: account_id.to_owned(),
            included,
        })
        .await
        .unwrap();
}

async fn labels(client: &TestClient, names: &[(&str, &str)]) {
    let value: serde_json::Map<_, _> = names
        .iter()
        .map(|(id, name)| (format!("account:{id}"), json!(name)))
        .collect();
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: serde_json::from_value(json!("accounts.labels")).unwrap(),
            value: value.into(),
        })
        .await
        .unwrap();
}

async fn refused(client: &TestClient, session: &str) -> Follower {
    let mut follower = Follower::new(client, session).await;
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(client, "send", send).await.unwrap();
    follower
        .until("the refused turn settled paused", |value| {
            value.status == SessionStatus::Idle && value.session.usage_limit.is_some()
        })
        .await;
    follower
}

fn reason_of(value: &HostSession) -> Option<&str> {
    value
        .session
        .usage_limit
        .as_ref()
        .and_then(|limit| limit.rotation_error.as_deref())
}

async fn says(follower: &mut Follower, reason: Option<&str>) -> HostSession {
    follower
        .until(&format!("the paused turn says {reason:?}"), |value| {
            reason_of(value) == reason
        })
        .await
        .clone()
}

async fn switched_to(client: &TestClient, account_id: &str) {
    let mut topic = client
        .subscribe::<AccountsTopic>(AccountsTopicParams {
            provider: AccountProvider::Codex,
        })
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = topic.next().await else {
            panic!("the accounts topic sent something else");
        };
        let bound = data
            .places
            .iter()
            .find(|place| place.id == "default")
            .and_then(|place| place.login.as_ref())
            .is_some_and(|login| login.account_id == account_id);
        let finished = data.rotation.as_ref().is_some_and(|rotation| {
            matches!(
                rotation.state,
                AccountRotationState::Resuming | AccountRotationState::Observing
            )
        });
        if bound && finished {
            return;
        }
    }
}

async fn bound(client: &TestClient) -> Option<String> {
    snapshot(client, AccountProvider::Codex)
        .await
        .places
        .iter()
        .find(|place| place.id == "default")
        .and_then(|place| place.login.as_ref())
        .map(|login| login.account_id.clone())
}

async fn dismiss(client: &TestClient, session: &str) {
    let params = json!({ "sessionId": session, "dismiss": true });
    command::<SessionsUsageLimitUpdate>(client, "dismiss", params)
        .await
        .unwrap();
}

async fn continued(follower: &mut Follower) -> HostSession {
    let value = follower
        .until("the refused turn continued", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(
                    |block| matches!(&**block, Block::Assistant(said) if said.text == "Picking up"),
                )
        })
        .await
        .clone();
    assert_eq!(continues(&value), 1, "the refused turn continues once");
    assert_eq!(
        value.session.usage_limit, None,
        "the continue ends the pause"
    );
    value
}

fn pause_file(flow: &Flow, point: &str, kind: &str) -> std::path::PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join(format!("pause/{point}.{kind}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_says_why_rotation_cannot_switch_until_it_can() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (current, other) = logins(&client).await;
    labels(&client, &[(&other.id, "Developer")]).await;
    readings(&flow, &current, 50.0, &other, 100.0);
    include(&client, &other.id, false).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    says(&mut follower, Some(NONE_SELECTED)).await;

    include(&client, &other.id, true).await;
    says(
        &mut follower,
        Some("Couldn't switch account: Developer is out of usage too"),
    )
    .await;
    labels(&client, &[(&other.id, "Dev box")]).await;
    says(
        &mut follower,
        Some("Couldn't switch account: Dev box is out of usage too"),
    )
    .await;

    readings(&flow, &current, 50.0, &other, 40.0);
    labels(&client, &[(&other.id, "Developer"), (&current.id, "Main")]).await;
    let value = continued(&mut follower).await;
    assert_eq!(bound(&client).await, Some(other.id.clone()));
    let refused = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref()?.quota.clone(),
            _ => None,
        })
        .expect("the refused turn's limit");
    assert_eq!(
        (refused.account_id, refused.window),
        (Some(current.id.clone()), Some(LimitWindowKind::Weekly)),
        "the turn still names the login and the limit that stopped it"
    );
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_whose_other_login_is_in_pi_says_so_and_nothing_moves() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(&provider, &[LIMITED_TILL_2100], None).await;
    std::fs::create_dir_all(flow.daemon.sandbox().home().join(".pi/agent")).unwrap();
    let (current, other) = logins(&client).await;
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Codex,
            account_id: other.id.clone(),
            place_id: "@pi".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    labels(&client, &[(&other.id, "Developer")]).await;
    readings(&flow, &current, 50.0, &other, 39.0);
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    says(
        &mut follower,
        Some("Couldn't switch account: Developer is in use by Pi"),
    )
    .await;
    let accounts = snapshot(&client, AccountProvider::Codex).await;
    let held = |place: &str| {
        accounts
            .places
            .iter()
            .find(|candidate| candidate.id == place)
            .and_then(|candidate| candidate.login.as_ref())
            .map(|login| login.account_id.clone())
    };
    assert_eq!(
        held("default"),
        Some(current.id.clone()),
        "the place keeps its login"
    );
    assert_eq!(held("@pi"), Some(other.id.clone()), "pi keeps its login");
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_whose_own_reading_cannot_be_read_says_so() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(
        &provider,
        &[LIMITED, "../it/accounts/fixtures/usage-failed.jsonl"],
        None,
    )
    .await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 40.0);
    store(&flow.daemon)
        .execute(
            "DELETE FROM account_usage WHERE source = 'place:codex:default'",
            [],
        )
        .unwrap();
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    rotation(&client, true).await;
    says(
        &mut follower,
        Some("Couldn't switch account: Codex login has no recent usage reading"),
    )
    .await;
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_off_shows_no_reason_and_turning_it_off_clears_one() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(&provider, &[LIMITED_TILL_2100], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 40.0);
    include(&client, &other.id, false).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    assert_eq!(reason_of(&follower.value), None, "rotation is off");
    rotation(&client, true).await;
    says(&mut follower, Some(NONE_SELECTED)).await;
    rotation(&client, false).await;
    let value = says(&mut follower, None).await;
    assert!(value.session.usage_limit.is_some(), "the pause stays");
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

async fn a_refused_pause_survives_a_restart(armed: bool) {
    let provider = FakeProvider::start().await;
    let (mut flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (current, other) = logins(&client).await;
    let observed_at = minicode_kernel::now_ms();
    let restore_readings =
        |flow: &Flow| readings_at(flow, &current, 50.0, &other, 60.0, observed_at);
    restore_readings(&flow);
    include(&client, &other.id, false).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let before_refusal = minicode_kernel::now_ms();
    let mut follower = refused(&client, &session).await;
    says(&mut follower, Some(NONE_SELECTED)).await;
    if armed {
        let arm = json!({ "sessionId": session, "resumeAtReset": true });
        command::<SessionsUsageLimitUpdate>(&client, "arm", arm)
            .await
            .unwrap();
    }
    drop(follower);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    restore_readings(&flow);
    let restored_at: i64 = store(&flow.daemon)
        .query_row(
            "SELECT fetched_at FROM account_usage WHERE source='place:codex:default'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        restored_at <= before_refusal,
        "fresh same-account capacity after refusal would clear the unarmed limit"
    );
    let mut follower = Follower::new(&client, &session).await;
    assert!(follower.value.session.usage_limit.is_some());
    include(&client, &other.id, true).await;
    continued(&mut follower).await;
    assert_eq!(bound(&client).await, Some(other.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unarmed_refused_pause_survives_a_restart_and_continues_after_a_later_switch() {
    a_refused_pause_survives_a_restart(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_armed_refused_pause_survives_a_restart_and_continues_after_a_later_switch() {
    a_refused_pause_survives_a_restart(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_manual_switch_while_paused_supersedes_the_refusal() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (refused_on, chosen) = logins(&client).await;
    let session = create_session(&flow, &client).await;
    let follower = refused(&client, &session).await;
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Codex,
            account_id: chosen.id.clone(),
            place_id: "default".into(),
            force: true,
            keep_running: false,
        })
        .await
        .unwrap();
    readings(&flow, &chosen, 50.0, &refused_on, 60.0);
    rotation(&client, true).await;
    readings(&flow, &chosen, 100.0, &refused_on, 60.0);
    labels(&client, &[(&chosen.id, "Chosen")]).await;
    switched_to(&client, &refused_on.id).await;
    let mut follower = follower;
    let value = follower
        .until("fresh post-limit capacity clears the stale hold", |value| {
            value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(
        continues(value),
        0,
        "a switch the user's change superseded continues nothing"
    );
    assert_eq!(value.session.usage_limit, None);
    drop(follower);
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_manual_switch_after_a_restart_supersedes_the_saved_refusal() {
    let provider = FakeProvider::start().await;
    let (mut flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (refused_on, chosen) = logins(&client).await;
    let session = create_session(&flow, &client).await;
    let follower = refused(&client, &session).await;
    drop(follower);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Codex,
            account_id: chosen.id.clone(),
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    readings(&flow, &chosen, 50.0, &refused_on, 60.0);
    rotation(&client, true).await;
    readings(&flow, &chosen, 100.0, &refused_on, 60.0);
    labels(&client, &[(&chosen.id, "Chosen")]).await;
    switched_to(&client, &refused_on.id).await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("fresh post-limit capacity clears the stale hold", |value| {
            value.session.usage_limit.is_none()
        })
        .await;
    assert_eq!(
        continues(value),
        0,
        "a refusal of the login the user switched away from continues nothing"
    );
    assert_eq!(value.session.usage_limit, None);
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_dismissed_before_a_switch_gets_no_continue_from_it() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    include(&client, &other.id, false).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    says(&mut follower, Some(NONE_SELECTED)).await;
    dismiss(&client, &session).await;
    follower
        .until("the limit is gone", |value| {
            value.session.usage_limit.is_none()
        })
        .await;
    readings(&flow, &current, 100.0, &other, 60.0);
    include(&client, &other.id, true).await;
    switched_to(&client, &other.id).await;
    let value = Follower::new(&client, &session).await.value;
    assert_eq!(continues(&value), 0, "a dismissed limit gets no continue");
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_dismissed_after_the_switch_was_prepared_gets_no_continue() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) = codex_places_daemon(
        &provider,
        &[LIMITED_TILL_2100, RESUMED],
        Some(BEFORE_ACTIVATION),
    )
    .await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    wait_for_file(&pause_file(&flow, BEFORE_ACTIVATION, "reached"));
    dismiss(&client, &session).await;
    follower
        .until("the limit is gone", |value| {
            value.session.usage_limit.is_none()
        })
        .await;
    std::fs::write(pause_file(&flow, BEFORE_ACTIVATION, "release"), "").unwrap();
    switched_to(&client, &other.id).await;
    let value = Follower::new(&client, &session).await.value;
    assert_eq!(continues(&value), 0, "a dismissed limit gets no continue");
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_whose_continue_failed_says_so_until_rotation_is_off() {
    let provider = FakeProvider::start().await;
    let (mut flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100], Some(BEFORE_DISPATCH)).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let follower = refused(&client, &session).await;
    wait_for_file(&pause_file(&flow, BEFORE_DISPATCH, "reached"));
    drop(follower);
    drop(client);
    flow.daemon.kill9();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    let value = says(
        &mut follower,
        Some("Switched account, but couldn't continue this turn"),
    )
    .await;
    assert_eq!(continues(&value), 0);
    assert_eq!(bound(&client).await, Some(other.id.clone()));
    rotation(&client, false).await;
    let value = says(&mut follower, None).await;
    assert!(value.session.usage_limit.is_some(), "the pause stays");
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_whose_limit_has_reset_no_longer_moves_the_place() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2023], Some(AFTER_PASS)).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    let session = create_session(&flow, &client).await;
    drop(refused(&client, &session).await);
    rotation(&client, true).await;
    pass_ended(&flow).await;
    let accounts = snapshot(&client, AccountProvider::Codex).await;
    let state = accounts.rotation.as_ref().map(|rotation| rotation.state);
    assert_eq!(
        state,
        Some(AccountRotationState::Observing),
        "nothing moves"
    );
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let value = Follower::new(&client, &session).await.value;
    assert_eq!(continues(&value), 0);
    assert!(value.session.usage_limit.is_some(), "the pause stays");
    assert_eq!(reason_of(&value), None, "rotation isn't stuck");
    rotation(&client, false).await;
    next_pass(&flow).await;
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_failed_without_a_usage_refusal_is_no_refusal() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &["accounts/rotation-failed.jsonl"], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = Follower::new(&client, &session).await;
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(&client, "send", send)
        .await
        .unwrap();
    let value = follower
        .until("the turn failed", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user)
                        if user.turn.as_ref().is_some_and(|turn| turn.error.is_some()))
                })
        })
        .await
        .clone();
    assert_eq!(value.session.usage_limit, None);
    let refusal: Option<String> = store(&flow.daemon)
        .query_row(
            "SELECT json_extract(body, '$.rotationRefusal') FROM sessions WHERE id = ?1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(refusal, None, "nothing refused the turn for usage");
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_claude_turn_says_why_rotation_cannot_switch() {
    let provider = FakeProvider::start().await;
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
            &["accounts/rotation-limited-claude.jsonl"],
            tools.path(),
        ),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect().await;
    managing_seen_by(&client, AccountProvider::Claude).await;
    let accounts = snapshot(&client, AccountProvider::Claude).await;
    let current = accounts
        .accounts
        .iter()
        .find(|account| !account.place_ids.is_empty())
        .expect("the folder's login")
        .clone();
    let now = minicode_kernel::now_ms();
    store(&flow.daemon)
        .execute(
            "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                "place:claude:default",
                reading(&current.identity_key, 50.0, now),
                now
            ],
        )
        .unwrap();
    client
        .call::<AccountsRotationSet>(AccountRotationSetParams::Provider {
            provider: AccountProvider::Claude,
            enabled: true,
        })
        .await
        .unwrap();
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = refused(&client, &session).await;
    says(&mut follower, Some(NONE_SELECTED)).await;
    let mut daemon = flow.daemon;
    daemon.stop();
}

async fn fallbacks(client: &TestClient) {
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: serde_json::from_value(json!("models.fallbacks")).unwrap(),
            value: json!([{ "harness": "codex", "model": FALLBACK_MODEL }]),
        })
        .await
        .unwrap();
}

async fn send(client: &TestClient, session: &str) -> Follower {
    let follower = Follower::new(client, session).await;
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(client, "send", send).await.unwrap();
    follower
}

fn first_fallback(value: &HostSession) -> Option<TurnFallback> {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref()?.fallback.clone(),
            _ => None,
        })
}

async fn fell_back(follower: &mut Follower, reason: FallbackReason) -> HostSession {
    let value = follower
        .until("the turn continued on the fallback model", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(
                    |block| matches!(&**block, Block::Assistant(said) if said.text == "Picking up"),
                )
        })
        .await
        .clone();
    let fallback = first_fallback(&value).expect("the failed turn records its fallback");
    assert_eq!(fallback.reason, reason);
    assert_eq!(fallback.to.id, FALLBACK_MODEL);
    assert_eq!(value.session.model, FALLBACK_MODEL);
    assert_eq!(
        value.session.usage_limit, None,
        "the fallback ends the pause"
    );
    value
}

#[tokio::test(flavor = "multi_thread")]
async fn with_rotation_off_a_refused_turn_falls_back_at_its_end() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_THEN_CONTINUED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    fallbacks(&client).await;
    let session = create_session(&flow, &client).await;
    let mut follower = send(&client, &session).await;
    fell_back(&mut follower, FallbackReason::UsageLimit).await;
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_rotation_can_switch_keeps_its_model() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_TILL_2100, RESUMED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    fallbacks(&client).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let model = Follower::new(&client, &session).await.value.session.model;
    let mut follower = send(&client, &session).await;
    let value = continued(&mut follower).await;
    assert_eq!(first_fallback(&value), None, "rotation went first");
    assert_eq!(value.session.model, model);
    assert_eq!(bound(&client).await, Some(other.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_rotation_cannot_switch_falls_back() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_THEN_CONTINUED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    include(&client, &other.id, false).await;
    fallbacks(&client).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = send(&client, &session).await;
    let value = fell_back(&mut follower, FallbackReason::UsageLimit).await;
    assert_eq!(reason_of(&value), None);
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_rotation_uses_the_owners_session_fallback() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_THEN_CONTINUED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    include(&client, &other.id, false).await;
    fallbacks(&client).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let project = flow.open_project(&client).await;
    let selected = "codex:gpt-5.6-sol";
    command::<SessionsUpdate>(
        &client,
        "set-session-fallback",
        json!({
            "projectId": project.id,
            "sessionId": session,
            "fallbackModels": [{"harness": "codex", "model": selected}]
        }),
    )
    .await
    .unwrap();
    let mut follower = send(&client, &session).await;
    let value = continued(&mut follower).await;
    let fallback = first_fallback(&value).expect("failed rotation records its fallback");
    assert_eq!(fallback.reason, FallbackReason::UsageLimit);
    assert_eq!(fallback.to.id, selected);
    assert_eq!(value.session.model, selected);
    let turns = stdin(&flow.fake.log())
        .into_iter()
        .filter(|frame| frame["method"] == "turn/start")
        .collect::<Vec<_>>();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1]["params"]["model"], "gpt-5.6-sol");
    assert_eq!(bound(&client).await, Some(current.id));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_waiting_for_rotation_falls_back_once_rotation_is_off() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[LIMITED_THEN_CONTINUED], Some(AFTER_PASS)).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    include(&client, &other.id, false).await;
    fallbacks(&client).await;
    rotation(&client, true).await;
    pass_ended(&flow).await;
    let session = create_session(&flow, &client).await;
    let mut follower = refused(&client, &session).await;
    assert_eq!(first_fallback(&follower.value), None, "rotation has it");
    rotation(&client, false).await;
    next_pass(&flow).await;
    fell_back(&mut follower, FallbackReason::UsageLimit).await;
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_model_falls_back_and_never_rotates() {
    let provider = FakeProvider::start().await;
    let (flow, client, _, _) =
        codex_places_daemon(&provider, &[MODEL_MISSING, RESUMED], None).await;
    let (current, other) = logins(&client).await;
    readings(&flow, &current, 50.0, &other, 60.0);
    fallbacks(&client).await;
    rotation(&client, true).await;
    let session = create_session(&flow, &client).await;
    let mut follower = send(&client, &session).await;
    fell_back(&mut follower, FallbackReason::ModelUnavailable).await;
    let refusal: Option<String> = store(&flow.daemon)
        .query_row(
            "SELECT json_extract(body, '$.rotationRefusal') FROM sessions WHERE id = ?1",
            [&session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(refusal, None, "nothing refused the turn for usage");
    assert_eq!(bound(&client).await, Some(current.id.clone()));
    let mut daemon = flow.daemon;
    daemon.stop();
}
