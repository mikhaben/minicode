use serde_json::{Value, json};

use super::*;

const MAIN_KEY: &str = "acct-main/org-main";
const BLADE_KEY: &str = "acct-blade/org-blade";
const MAX_PLAN: &str = "Default_claude_max_20x";
const TEAM_PLAN: &str = "Team";

fn account(id: &str, identity_key: &str, plan: &str, place_ids: &[&str]) -> Value {
    json!({
        "id": id, "provider": "claude", "kind": "oauth", "identityKey": identity_key,
        "identity": {"email": format!("{id}@synthetic.test"), "plan": plan},
        "placeIds": place_ids, "createdAt": 1, "pooled": true, "status": "ok",
    })
}

fn snapshot(holder: &str, accounts: Vec<Value>) -> AccountsSnapshot {
    serde_json::from_value(json!({
        "manager": {"status": "managing"},
        "places": [{
            "id": "default", "provider": "claude", "path": "/home/synthetic/.claude",
            "native": true, "liveSessions": 0, "harness": "claude", "label": "default",
            "spawnable": true, "login": {"kind": "oauth", "accountId": holder},
        }],
        "accounts": accounts,
    }))
    .expect("synthetic accounts snapshot")
}

fn report(identity_key: Option<&str>, weekly: f64, resets: &[&str]) -> UsageReport {
    let resets: Vec<Value> = resets
        .iter()
        .map(|id| json!({"id": id, "title": id}))
        .collect();
    serde_json::from_value(json!({
        "identityKey": identity_key,
        "windows": [{"kind": "weekly", "label": "Weekly", "usedPercent": weekly,
            "windowMinutes": 10_080}],
        "resets": resets,
    }))
    .expect("synthetic usage report")
}

fn place_key() -> String {
    usage_source_key(&UsageSource::Place {
        provider: AccountProvider::Claude,
        place_id: "default".to_owned(),
    })
}

fn pool_key(account_id: &str) -> String {
    usage_source_key(&UsageSource::Pool {
        provider: AccountProvider::Claude,
        account_id: account_id.to_owned(),
    })
}

fn card(
    snapshot: &AccountsSnapshot,
    usage: &HashMap<String, UsageReport>,
    id: &str,
) -> (Option<f64>, Vec<String>, Option<String>) {
    let view = provider_logins_view(
        LoginProvider::Claude,
        Some(snapshot),
        usage,
        &BTreeMap::new(),
    );
    let login = view
        .logins
        .into_iter()
        .find(|login| login.id == id)
        .expect("the card for that login");
    let weekly = match &login.usage {
        LoginUsage::Windows { windows, .. } => Some(windows[0].used_percent),
        LoginUsage::Reading | LoginUsage::Unavailable { .. } | LoginUsage::Blocked { .. } => None,
    };
    let resets = login.resets.into_iter().map(|reset| reset.id).collect();
    (
        weekly,
        resets,
        login.identity.and_then(|identity| identity.plan),
    )
}

#[test]
fn each_card_shows_only_its_own_logins_usage_while_a_team_login_joins_a_max_login() {
    let max_read = report(Some(MAIN_KEY), 40.0, &["max-fable-reset"]);
    let team_read = report(Some(BLADE_KEY), 3.0, &[]);
    let max_card = (
        Some(40.0),
        vec!["max-fable-reset".to_owned()],
        Some(MAX_PLAN.to_owned()),
    );
    let team_card = (Some(3.0), Vec::new(), Some(TEAM_PLAN.to_owned()));
    let mut usage = HashMap::from([(place_key(), max_read.clone())]);

    let main_only = snapshot(
        "main",
        vec![account("main", MAIN_KEY, MAX_PLAN, &["default"])],
    );
    assert_eq!(card(&main_only, &usage, "main"), max_card);

    let blade_added = snapshot(
        "main",
        vec![
            account("main", MAIN_KEY, MAX_PLAN, &["default"]),
            account("blade", BLADE_KEY, TEAM_PLAN, &[]),
        ],
    );
    assert_eq!(card(&blade_added, &usage, "main"), max_card);
    assert_eq!(
        card(&blade_added, &usage, "blade"),
        (None, Vec::new(), Some(TEAM_PLAN.to_owned()))
    );

    let blade_active = snapshot(
        "blade",
        vec![
            account("main", MAIN_KEY, MAX_PLAN, &[]),
            account("blade", BLADE_KEY, TEAM_PLAN, &["default"]),
        ],
    );
    assert_eq!(
        card(&blade_active, &usage, "blade"),
        (None, Vec::new(), Some(TEAM_PLAN.to_owned()))
    );
    assert_eq!(
        card(&blade_active, &usage, "main"),
        (None, Vec::new(), Some(MAX_PLAN.to_owned()))
    );

    usage.insert(place_key(), team_read);
    usage.insert(pool_key("main"), max_read);
    assert_eq!(card(&blade_active, &usage, "blade"), team_card);
    assert_eq!(card(&blade_active, &usage, "main"), max_card);
}

#[test]
fn a_report_that_names_no_login_of_the_machine_still_shows_on_its_card() {
    let main_only = snapshot(
        "main",
        vec![account("main", MAIN_KEY, MAX_PLAN, &["default"])],
    );
    for identity_key in [
        None,
        Some("token:synthetic-digest"),
        Some("acct-main/org-old"),
    ] {
        let usage = HashMap::from([(place_key(), report(identity_key, 12.0, &[]))]);
        assert_eq!(
            card(&main_only, &usage, "main").0,
            Some(12.0),
            "{identity_key:?}"
        );
    }
}
