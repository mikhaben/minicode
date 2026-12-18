use super::*;
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::support::daemon::Daemon;
use rusqlite::{Connection, params};

#[tokio::test(flavor = "multi_thread")]
async fn accounts_usage_is_an_active_minicode_grant_and_start_replays_its_hint() {
    let flow = Flow::with_fake(
        Fake::claude(&["agents/operator.jsonl"]).with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", "agents.operator_turn")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (_, operator) = operator_turn(&flow, &client, &project).await;
    let (help, ok) = cli_args(&flow, &operator, &["help", "accounts", "usage"]).await;
    assert!(
        ok && help["result"]["fields"].get("--include-parked").is_some(),
        "{help}"
    );
    let (usage, ok) = cli_args(
        &flow,
        &operator,
        &["accounts", "usage", "--provider", "claude"],
    )
    .await;
    assert!(ok, "{usage}");
    assert_eq!(usage["result"]["accounts"], json!([]));
    let input = json!({"prompt": "Draft the review", "draft": true});
    let first = cli_ok(
        &flow,
        &operator,
        "sessions.start",
        input.clone(),
        Some("quota-draft"),
    )
    .await;
    assert_eq!(first["usage"]["binding"], "unknown");
    assert_eq!(first["draft"], true);
    let replay = cli_ok(
        &flow,
        &operator,
        "sessions.start",
        input,
        Some("quota-draft"),
    )
    .await;
    assert_eq!(replay, first);
    assert_eq!(flow.fake.starts().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn minibot_operator_cannot_read_usage_through_help_or_the_raw_action() {
    let flow = Flow::with_fake(
        Fake::claude(&["agents/operator.jsonl"]),
        &[("MINICODE_TEST_PAUSE", "agents.operator_turn")],
    );
    let client = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&client).await;
    let (_, operator) = operator_turn(&flow, &client, &project).await;
    let help = cli_refused(
        &flow,
        &operator,
        "help",
        json!({"command":"accounts usage"}),
        None,
        "forbidden",
    )
    .await;
    let raw = cli_refused(
        &flow,
        &operator,
        "accounts.usage",
        json!({}),
        None,
        "forbidden",
    )
    .await;
    assert_eq!(help["data"]["reason"], "minicode_app_only");
    assert_eq!(raw["data"], help["data"]);
}

const ACTIVE: &str = "11111111-1111-4111-8111-111111111111";
const PARKED: &str = "22222222-2222-4222-8222-222222222222";

fn save_report(db: &Connection, source: &str, body: Value) {
    db.execute(
        "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
        params![source, body.to_string(), minicode_kernel::now_ms()],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn accounts_usage_joins_current_bindings_and_submits_only_the_child_task() {
    let tools = tempfile::Builder::new()
        .prefix("mcquota")
        .tempdir_in("/tmp")
        .unwrap();
    let (security_env, security_log) = absent_keychain(tools.path());
    let fake = Fake::new_in(
        "claude",
        &[
            "agents/parent-reports.jsonl",
            "agents/coordination-leaf.jsonl",
            "agents/operator-second.jsonl",
        ],
        tools.path(),
    )
    .with_catalog("claude/22-catalog.jsonl");
    let mut options = fake.options();
    options.env.extend(security_env);
    options.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn,agents.leaf_work,agents.second_turn".to_owned(),
    ));
    let mut daemon = Daemon::new(options);
    let (credentials, _) = claude_native_login(&daemon);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    daemon.launch();
    let flow = Flow {
        daemon,
        fake,
        project_dir,
    };
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "quota-parent", &project).await;
    send(&client, "begin", &session, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();
    let configured = cli_ok(
        &flow,
        &captain,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    let [account] = configured["accounts"].as_array().unwrap().as_slice() else {
        panic!("{configured}")
    };
    assert_eq!(account["usageState"], "unknown");
    assert_eq!(account["windows"], json!([]));

    let db = Connection::open(flow.daemon.data("db/host.db")).unwrap();
    for (id, identity, parked) in [
        (ACTIVE, "acc-1/org-1", None),
        (PARKED, "acc-2/org-2", Some(1)),
    ] {
        db.execute(
            "INSERT INTO account_records
             (id, provider, kind, identity_key, identity, created_at, parked_at, token_place_ids, refresh_uncertain, refresh_retried, harness_marks, op_id)
             VALUES (?1, 'claude', 'oauth', ?2, ?3, 0, ?4, '[]', 0, 0, '[]', 'completed-move')",
            params![id, identity, r#"{"email":"provider-only@example.invalid","name":"Provider identity"}"#, parked],
        ).unwrap();
    }
    client.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::AccountsLabels,
        value: json!({ (format!("account:{ACTIVE}")): "Research", (format!("account:{PARKED}")): "Research" }),
    }).await.unwrap();
    save_report(
        &db,
        "place:claude:default",
        json!({
            "identityKey":"acc-1/org-1", "fetchedAt": 1_767_225_600_000_i64, "resets": [],
            "failure": {"reason":"accountRestricted","message":"provider-only@example.invalid /private/owner"},
            "windows": [
                {"kind":"session","usedPercent":0.0,"windowMinutes":300,"label":"Short"},
                {"kind":"weekly","usedPercent":72.0,"windowMinutes":10080,"label":"Long",
                 "observedAt":1_767_225_601_000_i64,"resetsAt":1_767_225_602_000_i64},
                {"kind":"modelWeekly","model":"Opus","usedPercent":95.0,"windowMinutes":10080,"label":"Opus"}
            ]
        }),
    );
    save_report(
        &db,
        &format!("pool:claude:{PARKED}"),
        json!({
            "identityKey":"wrong-login/org-2","resets":[],
            "windows":[{"kind":"weekly","usedPercent":99.0,"windowMinutes":10080,"label":"Long"}]
        }),
    );
    let security_before = std::fs::read(&security_log).ok();
    let (listed, ok) = cli_args(
        &flow,
        &captain,
        &[
            "accounts",
            "usage",
            "--provider",
            "claude",
            "--include-parked",
        ],
    )
    .await;
    assert!(ok, "{listed}");
    let [active, parked] = listed["result"]["accounts"].as_array().unwrap().as_slice() else {
        panic!("{listed}")
    };
    assert_eq!(active["accountName"], parked["accountName"]);
    assert_eq!(active["accountId"], ACTIVE);
    assert_eq!(parked["accountId"], PARKED);
    assert_eq!(parked["state"], "parked");
    assert_eq!(parked["place"], Value::Null);
    assert_eq!(parked["usageState"], "unknown");
    assert_eq!(parked["windows"], json!([]));
    assert_eq!(active["usageState"], "stale");
    assert_eq!(active["failureReason"], "accountRestricted");
    assert_eq!(
        active["windows"][0],
        json!({"kind":"session", "usedPct":0.0, "observedAt":"2026-01-01T00:00:00Z", "resetsAt":null})
    );
    assert_eq!(active["windows"][1]["resetsAt"], "2026-01-01T00:00:02Z");
    assert_eq!(active["windows"][2]["model"], "Opus");
    assert!(!listed.to_string().contains("provider-only"));
    assert!(!listed.to_string().contains("acc-1"));
    assert!(!listed.to_string().contains("/private/owner"));
    assert_eq!(std::fs::read(&security_log).ok(), security_before);
    assert_eq!(flow.fake.starts().len(), 1);
    let active_only = cli_ok(
        &flow,
        &captain,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    assert_eq!(active_only["accounts"], json!([active]));
    let codex = cli_ok(
        &flow,
        &captain,
        "accounts.usage",
        json!({"provider":"codex"}),
        None,
    )
    .await;
    assert_eq!(codex["accounts"], json!([]));
    db.execute(
        r#"INSERT INTO account_records
         (id, provider, kind, identity_key, created_at, token_place_ids, refresh_uncertain, refresh_retried, token_fingerprint, harness_marks)
         VALUES ('33333333-3333-4333-8333-333333333333', 'claude', 'token', 'token:fixture', 0,
                 '["default"]', 0, 0, 'synthetic-fingerprint', '[]')"#,
        [],
    )
    .unwrap();
    let overridden = cli_ok(
        &flow,
        &captain,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    assert_eq!(overridden["accounts"], json!([]));
    db.execute(
        "DELETE FROM account_records WHERE id = '33333333-3333-4333-8333-333333333333'",
        [],
    )
    .unwrap();
    client.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::AccountsLabels,
        value: json!({ (format!("account:{ACTIVE}")): "Current", (format!("account:{PARKED}")): "Research" }),
    }).await.unwrap();

    let start = json!({"prompt": "Review this change", "harness":"claude"});
    let child = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        start.clone(),
        Some("quota-start"),
    )
    .await;
    assert_eq!(child["model"], "claude:sonnet-5");
    assert_eq!(child["usage"]["binding"], "configured");
    assert_eq!(child["usage"]["accountId"], ACTIVE);
    assert_eq!(child["usage"]["accountName"], "Current");
    assert_eq!(child["usage"]["windows"].as_array().unwrap().len(), 2);
    assert_eq!(
        child["usage"]["windows"][1]["observedAt"],
        "2026-01-01T00:00:01Z"
    );
    assert!(child["usage"].get("asOf").is_none());
    reached(&flow, "agents.leaf_work");
    let child_id = child["sessionId"].as_str().unwrap();
    let mut follower = Follower::new(&client, child_id).await;
    let running = follower
        .until("the child is running", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let task = agent_blocks(running);
    assert_eq!(task[0].agent_messages[0].body, "Review this change");
    assert!(!task[0].text.contains("Current"));
    let leaf = flow.fake.starts()[1].env.clone();
    cli_refused(&flow, &leaf, "accounts.usage", json!({}), None, "forbidden").await;
    cli_refused(
        &flow,
        &leaf,
        "help",
        json!({"command":"accounts usage"}),
        None,
        "forbidden",
    )
    .await;

    let home = flow.daemon.sandbox().home();
    assert!(credentials.is_file());
    std::fs::write(home.join(".claude.json"), r#"{"oauthAccount":{"accountUuid":"acc-3","organizationUuid":"org-3","emailAddress":"third@example.invalid"}}"#).unwrap();
    let snapshot = crate::accounts::signin::snapshot(
        &client,
        minicode_protocol::accounts::AccountProvider::Claude,
    )
    .await;
    assert_ne!(
        snapshot.places[0].login.as_ref().unwrap().account_id,
        ACTIVE
    );
    let switched = cli_ok(
        &flow,
        &captain,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    assert_ne!(switched["accounts"][0]["accountId"], ACTIVE);
    assert_eq!(switched["accounts"][0]["windows"], json!([]));
    command::<SessionsCreate>(
        &client,
        "rotated",
        json!({
            "projectId": project.id, "harness": "claude", "model": "claude:sonnet-5",
            "runtimeMode": "supervised", "agentMode": "operator",
            "initialMessage": {"text":"Tidy every project"},
        }),
    )
    .await
    .unwrap();
    reached(&flow, "agents.second_turn");
    let rotated = flow.fake.starts()[2].env.clone();
    let fresh = cli_ok(
        &flow,
        &rotated,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    let row = &fresh["accounts"][0];
    assert_eq!(
        row["accountId"],
        snapshot.places[0].login.as_ref().unwrap().account_id
    );
    assert_eq!(row["accountName"], Value::Null);
    assert_eq!(row["usageState"], "unknown");
    assert_eq!(row["windows"], json!([]));
    std::fs::remove_file(credentials).unwrap();
    let empty = crate::accounts::signin::snapshot(
        &client,
        minicode_protocol::accounts::AccountProvider::Claude,
    )
    .await;
    assert!(empty.places[0].login.is_none());
    let listed = cli_ok(
        &flow,
        &rotated,
        "accounts.usage",
        json!({"provider":"claude"}),
        None,
    )
    .await;
    assert_eq!(listed["accounts"], json!([]));
    let replay = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        start,
        Some("quota-start"),
    )
    .await;
    assert_eq!(replay, child);
    assert_eq!(flow.fake.starts().len(), 3);
}
