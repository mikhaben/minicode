use super::*;
use crate::accounts::signin::{managing_seen_by, snapshot as accounts_snapshot};
use crate::providers::folders::{absent_keychain, claude_native_login};
use crate::support::fake::stdin;
use crate::support::provider::FakeProvider;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsActivateParams, AccountsAddToken,
    AccountsAddTokenParams, LimitWindow, LimitWindowKind, UsageGet, UsageGetParams, UsageReport,
    UsageSource,
};
use minicode_protocol::sessions::SessionsUsageLimitUpdate;
use rusqlite::{Connection, params};

async fn through_daemon_core(client: &TestClient, id: &str) {
    let refused = command::<SessionsUsageLimitUpdate>(
        client,
        id,
        json!({ "sessionId": "no-such-session", "resumeAtReset": true }),
    )
    .await;
    assert!(refused.is_err());
}

fn prompt_count(flow: &Flow, text: &str) -> usize {
    stdin(&flow.fake.log())
        .iter()
        .filter(|line| {
            line["type"] == "user"
                && line["message"]["content"][0]["text"]
                    .as_str()
                    .is_some_and(|prompt| prompt.contains(text))
        })
        .count()
}

fn fresh_reading(identity: &str, used: f64, fetched_at: i64) -> String {
    serde_json::to_string(&UsageReport {
        windows: vec![LimitWindow {
            observed_at: Some(fetched_at),
            kind: LimitWindowKind::Session,
            model: None,
            label: "Session".into(),
            used_percent: used,
            window_minutes: 300,
            resets_at: Some(fetched_at + 18_000_000),
        }],
        resets: Vec::new(),
        failure: None,
        fetched_at: Some(fetched_at),
        retry_at: None,
        identity_key: Some(identity.to_owned()),
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_send_delivers_after_switching_to_working_claude_account() {
    let provider = FakeProvider::start().await;
    provider.script("/v1/messages", 200, json!({}));
    let tools = tempfile::Builder::new()
        .prefix("mcquota")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _log) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn".to_owned(),
    ));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut flow = Flow::with_fake(
        Fake::new_in(
            "claude",
            &[
                "agents/parent-reports.jsonl",
                "accounts/rotation-limited-claude.jsonl",
                "agents/coordination-leaf.jsonl",
            ],
            tools.path(),
        )
        .with_catalog("claude/22-catalog.jsonl"),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect_desktop(None).await;
    managing_seen_by(&client, AccountProvider::Claude).await;
    client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: "sk-ant-oat01-working-token".into(),
        })
        .await
        .unwrap();
    let accounts = accounts_snapshot(&client, AccountProvider::Claude).await;
    let working = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.is_empty())
        .expect("parked working token")
        .clone();

    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "go", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();

    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Inspect the checkout", "name": "Worker"}),
        Some("worker-start"),
    )
    .await;
    let worker = started["sessionId"].as_str().unwrap().to_owned();
    let mut worker_feed = Follower::new(&client, &worker).await;
    let limited = worker_feed
        .until("worker settles on usage limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let limited_run = limited.run_id.clone().unwrap();
    assert!(
        !limited
            .session
            .usage_limit
            .as_ref()
            .unwrap()
            .resume_at_reset
    );

    let followup = "Continue checking the remaining module.";
    let sent = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": followup}),
        Some("after-limit"),
    )
    .await;
    let delivery_id = sent["deliveryId"].as_str().unwrap().to_owned();
    assert_eq!(sent["deliveryState"], "stored");
    assert_eq!(sent["observingRunId"], Value::Null);

    let now = minicode_kernel::now_ms();
    let db = Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
        params![
            format!("pool:claude:{}", working.id),
            fresh_reading(&working.identity_key, 0.0, now),
            now
        ],
    )
    .unwrap();

    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Claude,
            account_id: working.id.clone(),
            place_id: "default".into(),
            force: false,
            keep_running: true,
        })
        .await
        .unwrap();

    let cleared = worker_feed
        .until(
            "worker clears stale usage limit after account switch",
            |value| value.session.usage_limit.is_none(),
        )
        .await;
    assert_eq!(cleared.session.usage_limit, None);

    let recovered = worker_feed
        .until(
            "worker processes parent send after account switch",
            |value| {
                idle(value)
                    && value.session.usage_limit.is_none()
                    && value.run_id.as_deref() != Some(limited_run.as_str())
                    && super::super::texts(value, "assistant")
                        .iter()
                        .any(|text| text == "Review complete")
            },
        )
        .await;
    let recovered_run = recovered.run_id.clone().unwrap();
    assert_eq!(
        agent_blocks(recovered)
            .iter()
            .flat_map(|block| block.agent_messages.iter())
            .filter(|message| message.delivery_id.as_deref() == Some(delivery_id.as_str()))
            .count(),
        1
    );
    assert_eq!(prompt_count(&flow, followup), 1);
    assert_eq!(prompt_count(&flow, "Continue from where you left off."), 0);

    let detail = cli_ok(
        &flow,
        &captain,
        "sessions.get",
        json!({"sessionId": worker}),
        None,
    )
    .await;
    assert_eq!(
        detail["coordination"]["latestAttempt"]["runId"],
        recovered_run
    );

    assert_eq!(flow.fake.starts().len(), 3);
    assert!(
        flow.fake.starts()[2]
            .args
            .windows(2)
            .any(|pair| pair == ["--resume", "11111111-1111-4111-8111-111111111111"])
    );

    release(&flow, "agents.parent_turn");
    flow.daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_send_delivers_after_same_account_claude_usage_recovers() {
    let provider = FakeProvider::start().await;
    let tools = tempfile::Builder::new()
        .prefix("mcquota")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _log) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn".to_owned(),
    ));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut flow = Flow::with_fake(
        Fake::new_in(
            "claude",
            &[
                "agents/parent-reports.jsonl",
                "agents/coordination-quota-worker.jsonl",
            ],
            tools.path(),
        )
        .with_catalog("claude/22-catalog.jsonl"),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "go", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();

    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Inspect the checkout", "name": "Worker"}),
        Some("worker-start"),
    )
    .await;
    let worker = started["sessionId"].as_str().unwrap().to_owned();
    let mut worker_feed = Follower::new(&client, &worker).await;
    let limited = worker_feed
        .until("worker settles on usage limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let limited_run = limited.run_id.clone().unwrap();

    let followup = "Resume checking after quota reset.";
    let sent = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": followup}),
        Some("after-reset"),
    )
    .await;
    let delivery_id = sent["deliveryId"].as_str().unwrap().to_owned();
    assert_eq!(sent["deliveryState"], "stored");
    assert_eq!(sent["observingRunId"], Value::Null);

    provider.script(
        "/api/oauth/usage",
        200,
        json!({
            "five_hour": { "utilization": 0.0, "resets_at": "2099-01-01T00:00:00Z" },
            "seven_day": { "utilization": 12.0, "resets_at": "2099-01-08T00:00:00Z" }
        }),
    );
    let usage_result = client
        .call::<UsageGet>(UsageGetParams {
            source: UsageSource::Place {
                provider: AccountProvider::Claude,
                place_id: "default".into(),
            },
        })
        .await
        .unwrap();
    let minicode_protocol::accounts::UsageResult::Fetch(fetched) = usage_result else {
        panic!("expected fetched Claude usage");
    };
    assert_eq!(fetched.usage.failure, None, "{:?}", fetched.usage);
    assert!(!fetched.usage.windows.is_empty(), "{:?}", fetched.usage);

    let cleared = worker_feed
        .until(
            "worker clears stale usage limit after fresh usage read",
            |value| value.session.usage_limit.is_none(),
        )
        .await;
    assert_eq!(cleared.session.usage_limit, None);

    let recovered = worker_feed
        .until(
            "worker processes parent send after fresh usage read",
            |value| {
                idle(value)
                    && value.session.usage_limit.is_none()
                    && value.run_id.as_deref() != Some(limited_run.as_str())
                    && super::super::texts(value, "assistant")
                        .iter()
                        .any(|text| text == "Review complete")
            },
        )
        .await;
    assert_eq!(
        agent_blocks(recovered)
            .iter()
            .flat_map(|block| block.agent_messages.iter())
            .filter(|message| message.delivery_id.as_deref() == Some(delivery_id.as_str()))
            .count(),
        1
    );
    assert_eq!(prompt_count(&flow, followup), 1);
    assert_eq!(prompt_count(&flow, "Continue from where you left off."), 0);
    assert_eq!(flow.fake.starts().len(), 2);

    release(&flow, "agents.parent_turn");
    flow.daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn parent_send_stays_stored_when_exhausted_or_switched_to_unknown_account() {
    let provider = FakeProvider::start().await;
    provider.script("/v1/messages", 200, json!({}));
    let tools = tempfile::Builder::new()
        .prefix("mcquota")
        .tempdir_in("/tmp")
        .unwrap();
    let (mut env, _log) = absent_keychain(tools.path());
    env.push(("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base()));
    env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn".to_owned(),
    ));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut flow = Flow::with_fake(
        Fake::new_in(
            "claude",
            &[
                "agents/parent-reports.jsonl",
                "accounts/rotation-limited-claude.jsonl",
                "agents/coordination-leaf.jsonl",
            ],
            tools.path(),
        )
        .with_catalog("claude/22-catalog.jsonl"),
        &env,
    );
    claude_native_login(&flow.daemon);
    let client = flow.daemon.connect_desktop(None).await;
    managing_seen_by(&client, AccountProvider::Claude).await;
    client
        .call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Claude,
            token: "sk-ant-oat01-unverified-token".into(),
        })
        .await
        .unwrap();
    let accounts = accounts_snapshot(&client, AccountProvider::Claude).await;
    let parked = accounts
        .accounts
        .iter()
        .find(|account| account.place_ids.is_empty())
        .expect("parked token")
        .clone();

    let project = flow.open_project(&client).await;
    let parent = create(&client, "parent", &project).await;
    send(&client, "go", &parent, "Coordinate the review")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let captain = flow.fake.starts()[0].env.clone();

    let started = cli_ok(
        &flow,
        &captain,
        "sessions.start",
        json!({"prompt": "Inspect the checkout", "name": "Worker"}),
        Some("worker-start"),
    )
    .await;
    let worker = started["sessionId"].as_str().unwrap().to_owned();
    let mut worker_feed = Follower::new(&client, &worker).await;
    let limited = worker_feed
        .until("worker settles on usage limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let limited_run = limited.run_id.clone().unwrap();

    let followup = "Wait until capacity is confirmed.";
    let sent = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": followup}),
        Some("still-blocked"),
    )
    .await;
    assert_eq!(sent["deliveryState"], "stored");
    assert_eq!(sent["observingRunId"], Value::Null);

    provider.script(
        "/api/oauth/usage",
        200,
        json!({
            "five_hour": { "utilization": 100.0, "resets_at": "2099-01-01T00:00:00Z" },
            "seven_day": { "utilization": 10.0, "resets_at": "2099-01-08T00:00:00Z" }
        }),
    );
    let exhausted = client
        .call::<UsageGet>(UsageGetParams {
            source: UsageSource::Place {
                provider: AccountProvider::Claude,
                place_id: "default".into(),
            },
        })
        .await
        .unwrap();
    let minicode_protocol::accounts::UsageResult::Fetch(exhausted) = exhausted else {
        panic!("expected fetched exhausted usage");
    };
    assert_eq!(exhausted.usage.failure, None);
    let while_exhausted = "Still exhausted; stay stored.";
    let sent_exhausted = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": while_exhausted}),
        Some("while-exhausted"),
    )
    .await;
    assert_eq!(sent_exhausted["deliveryState"], "stored");
    assert_eq!(sent_exhausted["observingRunId"], Value::Null);
    through_daemon_core(&client, "barrier-exhausted").await;
    let still_exhausted = snapshot(&client, &worker).await;
    assert!(still_exhausted.session.usage_limit.is_some());
    assert_eq!(
        still_exhausted.run_id.as_deref(),
        Some(limited_run.as_str())
    );

    client
        .call::<AccountsActivate>(AccountsActivateParams {
            provider: AccountProvider::Claude,
            account_id: parked.id.clone(),
            place_id: "default".into(),
            force: false,
            keep_running: true,
        })
        .await
        .unwrap();
    let while_unknown = "Switched account has unknown usage; stay stored.";
    let sent_unknown = cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": while_unknown}),
        Some("while-unknown"),
    )
    .await;
    assert_eq!(sent_unknown["deliveryState"], "stored");
    assert_eq!(sent_unknown["observingRunId"], Value::Null);
    through_daemon_core(&client, "barrier-unknown").await;
    let unknown_account = snapshot(&client, &worker).await;
    assert!(unknown_account.session.usage_limit.is_some());
    assert_eq!(
        unknown_account.run_id.as_deref(),
        Some(limited_run.as_str())
    );
    assert_eq!(flow.fake.starts().len(), 2);

    provider.script("/v1/messages", 200, json!({}));
    let now = minicode_kernel::now_ms();
    let db = Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3)",
        params![
            "place:claude:default",
            fresh_reading(&parked.identity_key, 0.0, now),
            now
        ],
    )
    .unwrap();
    let next_followup = "Deliver now that the switched account has confirmed capacity.";
    cli_ok(
        &flow,
        &captain,
        "sessions.send",
        json!({"to": worker, "prompt": next_followup}),
        Some("after-confirmed"),
    )
    .await;

    let recovered = worker_feed
        .until("worker delivers once capacity is confirmed", |value| {
            idle(value)
                && value.session.usage_limit.is_none()
                && value.run_id.as_deref() != Some(limited_run.as_str())
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Review complete")
        })
        .await;
    assert_eq!(recovered.session.usage_limit, None);
    assert_eq!(prompt_count(&flow, followup), 1);
    assert_eq!(prompt_count(&flow, while_exhausted), 1);
    assert_eq!(prompt_count(&flow, while_unknown), 1);
    assert_eq!(prompt_count(&flow, next_followup), 1);
    assert_eq!(prompt_count(&flow, "Continue from where you left off."), 0);

    release(&flow, "agents.parent_turn");
    flow.daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_gemini_usage_limit_recovers_after_fresh_parser_shaped_read() {
    use minicode_testkit::scenario::{VERSION_ENV, for_name};

    let fake = Fake::new(
        "agy",
        &[
            "antigravity/09-quota-notice.jsonl",
            "antigravity/52-usage-recovered.jsonl",
        ],
    )
    .with_catalog("antigravity/11-catalog.jsonl");
    let mut opts = fake.options();
    opts.env
        .push((for_name(VERSION_ENV, "agy"), "agy 1.5.22".into()));
    let mut daemon = crate::support::daemon::Daemon::new(opts);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let agy_dir = daemon.sandbox().home().join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&agy_dir).unwrap();
    std::fs::write(
        agy_dir.join("antigravity-oauth-token"),
        json!({
            "token": {
                "access_token": "agy-synthetic-access",
                "token_type": "Bearer",
                "refresh_token": "agy-synthetic-refresh",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer",
            "id_token": "h.eyJzdWIiOiJnLTEiLCJlbWFpbCI6ImFAZXhhbXBsZS5jb20iLCJuYW1lIjoiQSJ9.s"
        })
        .to_string(),
    )
    .unwrap();
    daemon.launch();
    let mut flow = Flow {
        daemon,
        fake,
        project_dir,
    };
    let client = flow.daemon.connect_desktop(None).await;
    crate::accounts::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let project = flow.open_project(&client).await;
    let session = command::<SessionsCreate>(
        &client,
        "create-gemini",
        json!({
            "projectId": project.id,
            "harness": "antigravity",
            "model": "antigravity:gemini-3.5-pro",
            "runtimeMode": "full-access",
        }),
    )
    .await
    .unwrap()
    .session_id;
    let mut feed = Follower::new(&client, &session).await;
    send(&client, "send-gemini", &session, "Run Gemini task")
        .await
        .unwrap();
    let limited = feed
        .until("gemini hits unscheduled usage limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    assert!(
        !limited
            .session
            .usage_limit
            .as_ref()
            .unwrap()
            .resume_at_reset
    );

    let read = client
        .call::<UsageGet>(UsageGetParams {
            source: UsageSource::Place {
                provider: AccountProvider::Antigravity,
                place_id: "default".into(),
            },
        })
        .await
        .unwrap();
    let minicode_protocol::accounts::UsageResult::Fetch(fetched) = read else {
        panic!("expected fetched Antigravity usage report");
    };
    assert!(fetched.usage.failure.is_none());
    assert!(
        fetched
            .usage
            .windows
            .iter()
            .any(|window| window.kind == LimitWindowKind::Session && window.model.is_none()),
        "parser-shaped Gemini 5-hour window must have model=None"
    );

    let recovered = feed
        .until(
            "gemini stale usage limit clears after fresh read",
            |value| idle(value) && value.session.usage_limit.is_none(),
        )
        .await;
    assert_eq!(recovered.session.usage_limit, None);
    flow.daemon.stop();
}
