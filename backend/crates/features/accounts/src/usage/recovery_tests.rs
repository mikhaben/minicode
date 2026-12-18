use super::*;
use minicode_kernel::ManualClock;
use minicode_testkit::http::FakeHttp;

fn response(status: u16, retry: bool) -> HttpOutcome {
    HttpOutcome::Response {
        status,
        body: Bytes::from_static(br#"{"error":{"code":"billing_error"}}"#),
        headers: if retry {
            vec![("Retry-After".into(), "7200".into())]
        } else {
            Vec::new()
        },
    }
}

fn login() -> Credential {
    Credential::ClaudeOauth {
        blob: json!({"claudeAiOauth":{"accessToken":"access-A","refreshToken":"refresh-A","expiresAt":10_000_000}}).to_string(),
        oauth_account: json!({"accountUuid":"A","organizationUuid":"org"}).to_string(),
    }
}

async fn name_account(usage: &UsageService) -> crate::records::Record {
    let mut record = crate::records::new_record(
        uuid::Uuid::new_v4().to_string(),
        Provider::Claude,
        &login(),
        0,
    )
    .unwrap();
    record.harness_marks.push(crate::records::HarnessMark {
        place_id: PI.into(),
        access_sha: token_digest("access-A"),
        refresh_sha: token_digest("refresh-A"),
    });
    usage
        .inner
        .cli
        .pool()
        .save_parked(&record, Some(&login()))
        .await
        .unwrap();
    record
}

fn pi_login(env: &AccountsEnv) {
    let folder = env.home.join(".pi/agent");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("auth.json"), json!({"anthropic":{"type":"oauth","access":"access-A","refresh":"refresh-A","expires":10_000_000}}).to_string()).unwrap();
}

#[test]
fn a_refused_pi_move_does_not_discard_the_only_retry_deadline() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_refused_pi_move_does_not_discard_the_only_retry_deadline",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(
            Method::GET,
            OAUTH_USAGE_WITHOUT_RESETS_URL,
            Ok(response(403, true)),
        );
        http.script(
            Method::GET,
            OAUTH_USAGE_WITHOUT_RESETS_URL,
            Ok(response(403, false)),
        );
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
        pi_login(&env);
        let source = UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        };
        let before = usage.get(source.clone()).await.unwrap();
        usage.invalidate_place(Provider::Claude, PI, true).await;
        usage.invalidate_place(Provider::Claude, PI, false).await;
        let after = usage.get(source).await.unwrap();
        assert_eq!(after, before);
        assert_eq!(
            http.requests()
                .iter()
                .filter(|request| request.url == OAUTH_USAGE_WITHOUT_RESETS_URL)
                .count(),
            1
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_pi_subscription_report_does_not_bind_a_custom_endpoint() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_pi_subscription_report_does_not_bind_a_custom_endpoint",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(
            Method::GET,
            OAUTH_USAGE_WITHOUT_RESETS_URL,
            Ok(response(403, true)),
        );
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
        pi_login(&env);
        name_account(&usage).await;
        let source = UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        };
        let before = usage.get(source.clone()).await.unwrap();
        let labels = std::collections::BTreeMap::new();
        assert_eq!(
            usage
                .cached_agent_accounts(Some("claude"), false, &labels)
                .await
                .unwrap()["accounts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        std::fs::write(
            env.home.join(".pi/agent/models.json"),
            r#"{"providers":{"anthropic":{"baseUrl":"https://custom.invalid"}}}"#,
        )
        .unwrap();
        let after = usage.get(source).await.unwrap();
        assert_eq!(after, before);
        usage
            .get(UsageSource::Place {
                provider: AccountProvider::Claude,
                place_id: PI.to_owned(),
            })
            .await
            .unwrap();
        assert_eq!(
            usage
                .cached_agent_accounts(Some("claude"), false, &labels)
                .await
                .unwrap()["accounts"],
            json!([])
        );
        assert_eq!(
            http.requests()
                .iter()
                .filter(|request| request.url == OAUTH_USAGE_WITHOUT_RESETS_URL)
                .count(),
            1
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn actual_pi_activation_refusal_keeps_the_ordinary_usage_read_in_backoff() {
    if !crate::tests::rooted(
        "usage::recovery_tests::actual_pi_activation_refusal_keeps_the_ordinary_usage_read_in_backoff",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(Method::GET, CODEX_USAGE_URL, Ok(response(403, true)));
        http.script(Method::GET, CODEX_USAGE_URL, Ok(response(403, false)));
        let clock = ManualClock::new(1_000_000);
        let (fixture, ops, _, manager, _, usage) = crate::tests::rotation::services_on(http.clone(), clock.clock()).await;
        let mut status = manager.subscribe();
        tokio::time::timeout(crate::tests::WAIT, status.wait_for(|status| *status == crate::manager::ManagerStatus::Managing)).await.unwrap().unwrap();
        let folder = fixture.env.home.join(".pi/agent");
        std::fs::create_dir_all(&folder).unwrap();
        let auth = r#"{"openai-codex":{"type":"oauth","access":"held-pi-login","refresh":"held-pi-refresh","accountId":"held-account","expires":10000000}}"#;
        std::fs::write(folder.join("auth.json"), auth).unwrap();
        let source = UsageSource::Pi { provider: PiUsageProvider::OpenaiCodex };
        let before = usage.get(source.clone()).await.unwrap();
        let key = bare_token("synthetic-login-that-pi-cannot-hold");
        let account = crate::records::new_record(uuid::Uuid::new_v4().to_string(), Provider::Codex, &key, clock.clock().now_ms()).unwrap();
        fixture.pool.save_parked(&account, Some(&key)).await.unwrap();
        let outcome = ops.activate(Provider::Codex, account.id, PI.to_owned(), crate::operations::Running::Refuse).await;
        assert!(matches!(outcome, Err(AccountsError::Refused { reason: "place_cannot_hold", .. })), "{outcome:?}");
        assert_eq!(std::fs::read_to_string(folder.join("auth.json")).unwrap(), auth);
        assert_eq!(usage.get(source).await.unwrap(), before);
        assert_eq!(http.requests().iter().filter(|request| request.url == CODEX_USAGE_URL).count(), 1);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn naming_an_existing_pi_login_keeps_its_only_restriction_and_deadline() {
    if !crate::tests::rooted(
        "usage::recovery_tests::naming_an_existing_pi_login_keeps_its_only_restriction_and_deadline",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(
            Method::GET,
            OAUTH_USAGE_WITHOUT_RESETS_URL,
            Ok(response(403, true)),
        );
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
        pi_login(&env);
        let source = UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        };
        let held = usage.get(source.clone()).await.unwrap();
        let record = name_account(&usage).await;
        usage.clear_usage_of_moved_logins(Provider::Claude).await;
        for source in [
            source,
            UsageSource::Pool {
                provider: AccountProvider::Claude,
                account_id: record.id,
            },
        ] {
            let UsageResult::Fetch(report) = usage.get(source).await.unwrap() else {
                panic!("usage missing")
            };
            let UsageResult::Fetch(before) = &held else {
                panic!("original usage missing")
            };
            assert_eq!(report.usage.failure, before.usage.failure);
            assert_eq!(report.usage.retry_at, Some(8_200_000));
            assert_eq!(report.usage.identity_key.as_deref(), Some("A/org"));
        }
        assert_eq!(
            http.requests()
                .iter()
                .filter(|request| request.url != crate::http::CLAUDE_PROFILE_URL)
                .count(),
            1
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_get_only_native_place_checks_the_login_before_returning_a_cached_hold() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_get_only_native_place_checks_the_login_before_returning_a_cached_hold",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        for _ in 0..2 {
            http.script(Method::POST, CLAUDE_MESSAGES_URL, Ok(response(403, true)));
        }
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, _) =
            crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
        let pool = usage.inner.cli.pool();
        let token = |value: &str| Credential::Token {
            token: value.into(),
            identity: None,
            expires_at: None,
        };
        let a = token("synthetic-token-A");
        let b = token("synthetic-token-B");
        let mut first =
            crate::records::new_record(uuid::Uuid::new_v4().to_string(), Provider::Claude, &a, 0)
                .unwrap();
        first.token_place_ids.push("default".into());
        pool.save_parked(&first, Some(&a)).await.unwrap();
        let source = UsageSource::Place {
            provider: AccountProvider::Claude,
            place_id: "default".into(),
        };
        usage.get(source.clone()).await.unwrap();
        first.token_place_ids.clear();
        pool.save_parked(&first, Some(&a)).await.unwrap();
        let mut next =
            crate::records::new_record(uuid::Uuid::new_v4().to_string(), Provider::Claude, &b, 0)
                .unwrap();
        next.token_place_ids.push("default".into());
        pool.save_parked(&next, Some(&b)).await.unwrap();
        let UsageResult::Fetch(report) = usage.get(source).await.unwrap() else {
            panic!("usage missing")
        };
        assert_eq!(
            report.usage.identity_key,
            Some(format!("token:{}", token_digest("synthetic-token-B")))
        );
        assert_eq!(http.requests().len(), 2);
        usage.stop().await;
        manager.stop().await;
    });
}

struct ControlledHttp(
    tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<HttpOutcome>>,
);

#[async_trait]
impl minicode_platform::http::HttpClient for ControlledHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        if request.url == crate::http::CLAUDE_PROFILE_URL {
            return Ok(HttpOutcome::Declined("no profile in this case".into()));
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        self.0.send(send).unwrap();
        Ok(receive.await.unwrap())
    }
}

#[test]
fn concurrent_pi_completion_cannot_shorten_the_accounts_pool_deadline() {
    if !crate::tests::rooted(
        "usage::recovery_tests::concurrent_pi_completion_cannot_shorten_the_accounts_pool_deadline",
    ) {
        return;
    }
    crate::tests::runtime().block_on(concurrent_hold(false, true));
}

#[test]
fn concurrent_equal_deadlines_keep_the_restriction_guidance() {
    if !crate::tests::rooted(
        "usage::recovery_tests::concurrent_equal_deadlines_keep_the_restriction_guidance",
    ) {
        return;
    }
    crate::tests::runtime().block_on(concurrent_hold(true, true));
}

#[test]
fn a_later_explicit_restriction_replaces_an_earlier_transient_message() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_later_explicit_restriction_replaces_an_earlier_transient_message",
    ) {
        return;
    }
    crate::tests::runtime().block_on(concurrent_hold(false, false));
}

#[test]
fn a_slot_switch_after_validation_never_copies_the_new_accounts_hold_to_the_old_account() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_slot_switch_after_validation_never_copies_the_new_accounts_hold_to_the_old_account",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let (pi, sequence) = crate::tests::slot_sequence::harness(Arc::from(minicode_integrations::pi::harness()));
        let clock = ManualClock::new(1_000_000);
        let fixture = crate::tests::fixture_on(vec![Arc::from(minicode_integrations::claude::harness()), pi], Arc::new(FakeHttp::default()), None, clock.clock());
        let (usage, _, manager, env) = crate::tests::usage_fixture_on(fixture).await;
        pi_login(&env);
        let a = name_account(&usage).await;
        let b_login = Credential::ClaudeOauth {
            blob: json!({"claudeAiOauth":{"accessToken":"access-B","refreshToken":"refresh-B","expiresAt":10_000_000}}).to_string(),
            oauth_account: json!({"accountUuid":"B","organizationUuid":"org"}).to_string(),
        };
        let mut b = crate::records::new_record(uuid::Uuid::new_v4().to_string(), Provider::Claude, &b_login, 0).unwrap();
        b.harness_marks.push(crate::records::HarnessMark { place_id: PI.into(), access_sha: token_digest("access-B"), refresh_sha: token_digest("refresh-B") });
        usage.inner.cli.pool().save_parked(&b, Some(&b_login)).await.unwrap();
        let mut b_hold = missed(Miss::Failed, UsageFailureReason::AccountRestricted, "B's restriction").usage;
        b_hold.identity_key = Some("B/org".into());
        b_hold.retry_at = Some(8_200_000);
        usage.save(&pool_key(Provider::Claude, &b.id), &b_hold).await.unwrap();
        sequence.lock().unwrap().extend([login(), b_login]);
        let source = UsageSource::Pi { provider: PiUsageProvider::Anthropic };
        let key = source_key(&source).unwrap();
        let mut read = claude_answer(r#"{"five_hour":{"utilization":10}}"#, 1_000_000);
        read.usage.identity_key = Some("A/org".into());
        let result = usage.complete(&source, &key, usage.generation(&key), read).await.unwrap();
        assert_eq!(result.identity_key.as_deref(), Some("A/org"));
        assert!(result.retry_at.is_none() && result.failure.is_none());
        let stored_a = usage.stored(&pool_key(Provider::Claude, &a.id)).await.unwrap().unwrap();
        assert!(stored_a.retry_at.is_none() && stored_a.failure.is_none());
        assert_eq!(usage.source_identity(&source).await.unwrap().unwrap().1, "B/org");
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_successful_read_never_inherits_another_sources_restriction() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_successful_read_never_inherits_another_sources_restriction",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(Arc::new(FakeHttp::default()), clock.clock()).await;
        pi_login(&env);
        let record = name_account(&usage).await;
        let mut hold = missed(
            Miss::Failed,
            UsageFailureReason::AccountRestricted,
            "restricted",
        )
        .usage;
        hold.identity_key = Some("A/org".into());
        hold.retry_at = Some(8_200_000);
        usage
            .save(&pool_key(Provider::Claude, &record.id), &hold)
            .await
            .unwrap();
        let source = UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        };
        let key = source_key(&source).unwrap();
        let mut read = claude_answer(r#"{"five_hour":{"utilization":10}}"#, 1_000_000);
        read.usage.identity_key = Some("A/org".into());
        let result = usage
            .complete(&source, &key, usage.generation(&key), read)
            .await
            .unwrap();
        assert_eq!(result.windows.len(), 1);
        assert_eq!(result.failure, None);
        usage.stop().await;
        manager.stop().await;
    });
}

async fn concurrent_hold(equal_deadline: bool, restriction_first: bool) {
    let (requests, mut received) = tokio::sync::mpsc::unbounded_channel();
    let clock = ManualClock::new(1_000_000);
    let (usage, _, manager, env) =
        crate::tests::usage_fixture_with(Arc::new(ControlledHttp(requests)), clock.clock()).await;
    pi_login(&env);
    let record = name_account(&usage).await;
    let pool = UsageSource::Pool {
        provider: AccountProvider::Claude,
        account_id: record.id,
    };
    let pi = UsageSource::Pi {
        provider: PiUsageProvider::Anthropic,
    };
    let first = usage.clone();
    let first_source = pool.clone();
    let pool_read = tokio::spawn(async move { first.get(first_source).await });
    let first_reply = tokio::time::timeout(crate::tests::WAIT, received.recv())
        .await
        .unwrap()
        .unwrap();
    let second = usage.clone();
    let pi_read = tokio::spawn(async move { second.get(pi).await });
    let second_reply = tokio::time::timeout(crate::tests::WAIT, received.recv())
        .await
        .unwrap()
        .unwrap();
    first_reply
        .send(if restriction_first {
            response(403, true)
        } else {
            HttpOutcome::Response {
                status: 503,
                body: Bytes::new(),
                headers: Vec::new(),
            }
        })
        .unwrap();
    pool_read.await.unwrap().unwrap();
    second_reply
        .send(if !restriction_first {
            response(403, true)
        } else {
            HttpOutcome::Response {
                status: 503,
                body: Bytes::new(),
                headers: if equal_deadline {
                    vec![("Retry-After".into(), "7200".into())]
                } else {
                    Vec::new()
                },
            }
        })
        .unwrap();
    let UsageResult::Fetch(report) = pi_read.await.unwrap().unwrap() else {
        panic!("usage missing")
    };
    assert_eq!(report.usage.retry_at, Some(8_200_000));
    assert_eq!(
        report.usage.failure.unwrap().message,
        crate::provider_error::Restriction::Billing.message()
    );
    let stored = usage
        .stored(&source_key(&pool).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.retry_at, Some(8_200_000));
    usage.stop().await;
    manager.stop().await;
}

#[derive(Default)]
struct TeamUsage {
    inventory: std::sync::atomic::AtomicUsize,
    meters: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl minicode_platform::http::HttpClient for TeamUsage {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        use std::sync::atomic::Ordering::SeqCst;
        let (status, body): (u16, &'static [u8]) = if request.url == OAUTH_USAGE_URL {
            self.inventory.fetch_add(1, SeqCst);
            (
                403,
                br#"{"type":"error","error":{"type":"permission_error","message":"Limit resets are not available for this organization"}}"#,
            )
        } else if request.url == super::claude::OAUTH_USAGE_WITHOUT_RESETS_URL {
            self.meters.fetch_add(1, SeqCst);
            (
                200,
                br#"{"five_hour":{"utilization":5.0,"resets_at":null},"seven_day":{"utilization":9.0,"resets_at":"2099-01-05T17:00:00+00:00"}}"#,
            )
        } else {
            return Ok(HttpOutcome::Declined("no profile in this case".into()));
        };
        Ok(HttpOutcome::Response {
            status,
            body: Bytes::from_static(body),
            headers: Vec::new(),
        })
    }
}

#[test]
fn a_team_login_polled_for_an_hour_asks_for_reset_inventory_once_and_meters_every_poll() {
    if !crate::tests::rooted(
        "usage::recovery_tests::a_team_login_polled_for_an_hour_asks_for_reset_inventory_once_and_meters_every_poll",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        use std::sync::atomic::Ordering::SeqCst;
        let http = Arc::new(TeamUsage::default());
        let clock = ManualClock::new(1_000_000);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
        pi_login(&env);
        let record = name_account(&usage).await;
        let source = UsageSource::Pool {
            provider: AccountProvider::Claude,
            account_id: record.id,
        };
        let key = source_key(&source).unwrap();
        for poll in 0..12 {
            clock.set_ms(1_000_000 + poll * 5 * 60_000);
            let report = usage.read_now(source.clone(), key.clone()).await.unwrap();
            assert!(report.failure.is_none(), "{:?}", report.failure);
            assert_eq!(report.windows.len(), 2);
        }
        assert_eq!(http.inventory.load(SeqCst), 1);
        assert_eq!(http.meters.load(SeqCst), 12);
        usage.stop().await;
        manager.stop().await;
    });
}
