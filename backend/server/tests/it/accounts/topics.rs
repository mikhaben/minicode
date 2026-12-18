use super::signin::managing;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;
use minicode_client::Step;
use minicode_protocol::accounts::{
    AccountProvider, AccountsSignInStart, AccountsSignInStartParams, AccountsSignInTopic,
    AccountsSignInTopicParams, LimitWindowKind, SignInFlow, SignInState, UsageResult, UsageSource,
    UsageTopic, UsageTopicParams,
};

#[tokio::test(flavor = "multi_thread")]
async fn usage_sends_null_then_the_daemons_own_read() {
    let fake = Fake::new("codex", &["../it/accounts/fixtures/usage-good.jsonl"]);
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
    let source = UsageSource::Place {
        provider: AccountProvider::Codex,
        place_id: "default".into(),
    };
    let mut usage = client
        .subscribe::<UsageTopic>(UsageTopicParams { source })
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = usage.next().await else {
        panic!("the usage topic opened with something else than a snapshot");
    };
    assert_eq!(data, None);
    let Step::Event { data, .. } = usage.next().await else {
        panic!("the usage topic went on with something else than an event");
    };
    let Some(UsageResult::Fetch(fetched)) = data else {
        panic!("the usage topic sent {data:?} for a completed read");
    };
    let report = fetched.usage;
    let limits: Vec<(LimitWindowKind, &str, f64)> = report
        .windows
        .iter()
        .map(|limit| (limit.kind, limit.label.as_str(), limit.used_percent))
        .collect();
    assert_eq!(limits, [(LimitWindowKind::Session, "5-hour", 25.0)]);
    assert_eq!(report.failure, None);
    assert!(report.fetched_at.is_some());
    assert_eq!(fake.starts().len(), 1);
    drop(usage);
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn signin_sends_null_then_the_started_sign_in() {
    let daemon = Daemon::start(Default::default());
    let client = daemon.connect().await;
    managing(&client).await;
    let mut signin = client
        .subscribe::<AccountsSignInTopic>(AccountsSignInTopicParams {
            provider: AccountProvider::Claude,
        })
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = signin.next().await else {
        panic!("the sign-in topic opened with something else than a snapshot");
    };
    assert_eq!(data, None);
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Claude,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    let Step::Event { data, .. } = signin.next().await else {
        panic!("the sign-in topic went on with something else than an event");
    };
    assert_eq!(data, Some(started.clone()));
    assert_eq!(started.state, SignInState::Waiting);
}
