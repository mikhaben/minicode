use crate::support::daemon::Daemon;

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_probe_failure_keeps_last_good_usage_and_backs_off() {
    use crate::support::fake::Fake;
    use minicode_protocol::accounts::{
        AccountProvider, UsageFailureReason, UsageGet, UsageGetParams, UsageReport, UsageResult,
        UsageSource,
    };
    let fake = Fake::new(
        "codex",
        &[
            "../it/accounts/fixtures/usage-good.jsonl",
            "../it/accounts/fixtures/usage-failed.jsonl",
        ],
    );
    let mut options = fake.options();
    options.env.push((
        "MINICODE_FAKE_VERSION_CODEX".into(),
        "codex-cli 0.125.0".into(),
    ));
    let mut daemon = Daemon::new(options);
    let codex = daemon.sandbox().home().join(".codex");
    std::fs::create_dir(&codex).unwrap();
    std::fs::write(
        codex.join("auth.json"),
        r#"{"personal_access_token":"test-login"}"#,
    )
    .unwrap();
    daemon.launch();
    let client = daemon.connect().await;
    let params = UsageGetParams {
        source: UsageSource::Place {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
        },
    };
    let UsageResult::Fetch(good) = client.call::<UsageGet>(params.clone()).await.unwrap() else {
        panic!("fetch")
    };
    let good = good.usage;
    assert_eq!(good.windows.len(), 1);
    assert_eq!(good.failure, None);
    let UsageResult::Fetch(failed) = client.call::<UsageGet>(params.clone()).await.unwrap() else {
        panic!("fetch")
    };
    let failed = failed.usage;
    assert_eq!(failed.windows, good.windows);
    assert_eq!(failed.fetched_at, good.fetched_at);
    let failure = failed.failure.clone().unwrap();
    assert_eq!(failure.reason, UsageFailureReason::CliFailed);
    assert!(failure.message.contains("probe temporarily unavailable"));
    assert!(failed.retry_at.unwrap() > minicode_kernel::now_ms());
    let UsageResult::Fetch(held) = client.call::<UsageGet>(params).await.unwrap() else {
        panic!("fetch")
    };
    assert_eq!(held.usage, failed);
    assert_eq!(fake.starts().len(), 2);
    let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
    let body: String = db
        .query_row(
            "SELECT result FROM account_usage WHERE source='place:codex:default'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<UsageReport>(&body).unwrap(), failed);
    daemon.stop();
}
