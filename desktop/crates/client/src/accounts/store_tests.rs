use serde_json::json;

use super::*;
use minicode_protocol::accounts::{AccountsSnapshot, UsageReport, UsageResult};

fn snapshot(accounts: serde_json::Value, places: serde_json::Value) -> AccountsSnapshot {
    serde_json::from_value(
        json!({"accounts": accounts, "places": places, "manager": {"status": "managing"}}),
    )
    .expect("a synthetic snapshot")
}

fn account(id: &str, identity: &str, places: &[&str]) -> serde_json::Value {
    json!({"id": id, "provider": "claude", "kind": "oauth", "identityKey": identity, "placeIds": places, "createdAt": 0, "pooled": true, "status": "ok"})
}

fn place(id: &str, login: Option<&str>) -> serde_json::Value {
    json!({"id": id, "provider": "claude", "path": "/synthetic", "native": true, "liveSessions": 0, "harness": "claude", "label": "Claude", "spawnable": true, "login": login.map(|account| json!({"accountId": account, "kind": "oauth"}))})
}

fn read(identity: Option<&str>, failure: Option<&str>) -> Option<UsageResult> {
    let usage: UsageReport = serde_json::from_value(json!({
        "windows": [{"kind": "session", "label": "5h", "usedPercent": 40.0, "windowMinutes": 300}], "resets": [],
        "fetchedAt": 10,
        "identityKey": identity,
        "failure": failure.map(|reason| json!({"reason": reason, "message": "synthetic"})),
    }))
    .expect("a synthetic read");
    Some(UsageResult::Fetch(
        minicode_protocol::accounts::UsageFetch { usage },
    ))
}

#[test]
fn the_footer_does_not_draw_a_read_for_another_login_at_its_place() {
    let mut store = AccountStore::default();
    store.receive_accounts(
        AccountProvider::Claude,
        snapshot(
            json!([
                account("now", "id-now", &["default"]),
                account("before", "id-before", &[])
            ]),
            json!([place("default", Some("now"))]),
        ),
    );
    let source = UsageSource::Place {
        provider: AccountProvider::Claude,
        place_id: "default".into(),
    };
    store.receive_usage("claude:default", read(Some("id-before"), None));
    assert!(store.source_report(&source).is_none());
    store.receive_usage("claude:default", read(Some("id-now"), None));
    assert!(store.source_report(&source).is_some());
}

#[test]
fn an_unknown_usage_answer_drops_the_read_and_names_the_problem() {
    let mut store = AccountStore::default();
    store.receive_usage("claude:default", read(None, None));
    store.receive_usage("claude:default", Some(UsageResult::Unknown));
    assert!(store.usage.is_empty());
    assert_eq!(
        store
            .feed_problems
            .get(&Feed::Usage("claude:default".into())),
        Some(&FeedProblem::UnknownResult)
    );
    store.receive_usage("claude:default", read(None, None));
    assert!(store.feed_problems.is_empty());
}

#[test]
fn refresh_asks_each_source_once_and_skips_parked_opencode_keys() {
    let mut store = AccountStore::default();
    let opencode = |id: &str, places: &[&str]| json!({"id": id, "provider": "opencode", "kind": "key", "identityKey": id, "placeIds": places, "createdAt": 0, "pooled": true, "status": "ok"});
    store.receive_accounts(
        AccountProvider::Opencode,
        serde_json::from_value(json!({"accounts": [opencode("one", &["default"]), opencode("two", &["default"]), opencode("parked", &[])], "places": [{"id": "default", "provider": "opencode", "path": "/synthetic", "native": true, "liveSessions": 0, "harness": "opencode", "label": "OpenCode", "spawnable": true}], "manager": {"status": "managing"}})).expect("a snapshot"),
    );
    assert_eq!(
        store.refresh_sources(&[AccountProvider::Opencode]),
        vec![UsageSource::OpencodeGo]
    );
}

#[test]
fn usage_keeps_newer_windows_and_clears_a_source_that_no_longer_reports() {
    let report = |observed: i64, used: f64| -> Option<UsageResult> {
        serde_json::from_value(json!({
            "kind":"fetch", "usage":{"identityKey":"same", "fetchedAt":observed,
            "windows":[{"kind":"weekly","label":"Weekly","usedPercent":used,"windowMinutes":10080,"observedAt":observed}],"resets":[]}
        }))
        .expect("synthetic usage")
    };
    let mut store = AccountStore::default();
    store.receive_usage("claude:default", report(200, 42.));
    store.receive_usage("claude:default", report(100, 12.));
    assert_eq!(store.usage["claude:default"].windows[0].used_percent, 42.);
    store.receive_usage("claude:default", Some(UsageResult::Unknown));
    assert!(store.usage.is_empty());
    store.receive_usage("claude:default", report(300, 65.));
    store.receive_usage("claude:default", None);
    assert!(store.usage.is_empty());
}

#[test]
fn an_empty_sign_in_topic_removes_waiting_state_only_for_its_provider() {
    let progress = |provider: &str| {
        serde_json::from_value(json!({
            "signinId":"synthetic", "provider":provider, "flow":"code", "state":"waiting"
        }))
        .expect("synthetic progress")
    };
    let mut store = AccountStore::default();
    store.receive_sign_in(AccountProvider::Claude, Some(progress("claude")));
    store.receive_sign_in(AccountProvider::Codex, Some(progress("codex")));
    store.receive_sign_in(AccountProvider::Claude, None);
    assert!(!store.sign_ins.contains_key(&AccountProvider::Claude));
    assert!(store.sign_ins.contains_key(&AccountProvider::Codex));
}
