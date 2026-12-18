use super::watch_tests::{
    MINUTE, PiProvider, START, item_report, next_item, paused, pi_source, watched, within,
};
use super::*;

#[test]
fn late_poll_keeps_newer_windows_but_updates_older_ones() {
    let reading = |session, session_at, weekly, weekly_at| -> UsageReport {
        serde_json::from_value(json!({
            "identityKey": "same-account", "fetchedAt": 100, "resets": [],
            "windows": [
                {"kind":"session", "label":"5-hour", "windowMinutes":300,
                 "usedPercent":session, "observedAt":session_at},
                {"kind":"weekly", "label":"Weekly", "windowMinutes":10080,
                 "usedPercent":weekly, "observedAt":weekly_at}
            ]
        }))
        .unwrap()
    };
    let first = reading(84, 200, 42, 100);
    let merged = settle(
        Some(first),
        Read {
            usage: reading(79, 150, 43, 150),
            failed: false,
            restriction: None,
            resets_read: ResetsRead::Answered,
        },
        150,
    );
    assert_eq!(
        merged
            .windows
            .iter()
            .map(|w| w.used_percent)
            .collect::<Vec<_>>(),
        vec![84.0, 43.0]
    );
    let merged = settle(
        Some(merged),
        Read {
            usage: reading(85, 250, 44, 250),
            failed: false,
            restriction: None,
            resets_read: ResetsRead::Answered,
        },
        250,
    );
    assert_eq!(
        merged
            .windows
            .iter()
            .map(|w| w.used_percent)
            .collect::<Vec<_>>(),
        vec![85.0, 44.0]
    );
}

#[test]
fn each_window_has_its_own_five_minute_silence_deadline() {
    if !crate::tests::rooted("usage::tests::each_window_has_its_own_five_minute_silence_deadline") {
        return;
    }
    paused().block_on(async {
        let provider = Arc::new(PiProvider::default());
        let (usage, manager, clock) = watched(provider).await;
        let source = pi_source();
        let key = source_key(&source).unwrap();
        let mut report = usage.read_now(source.clone(), key.clone()).await.unwrap();
        clock.set_ms(START + 4 * MINUTE);
        tokio::time::advance(Duration::from_secs(4 * 60)).await;
        report.windows[0].observed_at = Some(START + 4 * MINUTE);
        usage.save(&key, &report).await.unwrap();
        assert_eq!(
            usage.until_due(&source, &key, false, None).await,
            Duration::from_secs(60)
        );
        clock.set_ms(START + 5 * MINUTE);
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_eq!(
            usage.until_due(&source, &key, false, None).await,
            Duration::ZERO
        );
        report.windows[1].observed_at = Some(START + 5 * MINUTE);
        usage.save(&key, &report).await.unwrap();
        assert_eq!(
            usage.until_due(&source, &key, false, None).await,
            Duration::from_secs(4 * 60)
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn codex_model_bucket_stream_leaves_stored_account_windows_unchanged() {
    if !crate::tests::rooted(
        "usage::tests::codex_model_bucket_stream_leaves_stored_account_windows_unchanged",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, clock) = watched(Arc::new(PiProvider::default())).await;
        let pool = usage.inner.cli.pool();
        let folder = pool.env.native_folder(Provider::Codex).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("auth.json"),
            json!({"tokens": {
                "access_token": "fixture-access",
                "refresh_token": "fixture-refresh",
                "account_id": "fixture-account"
            }})
            .to_string(),
        )
        .unwrap();
        let credential = pool
            .slot(Provider::Codex, "default")
            .await
            .unwrap()
            .read()
            .await
            .unwrap()
            .unwrap();
        let key = place_key(Provider::Codex, "default");
        let source = UsageSource::Place {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
        };
        let stream = usage.ingress().bind(minicode_harness::api::UsageIdentity {
            provider: AccountProvider::Codex,
            place: "default".into(),
            identity: usage_identity(&credential).unwrap().unwrap(),
            generation: usage.generation(&key),
        });
        let worker = usage.inner.refreshers.lock().unwrap().pop().unwrap();
        let mut changed = usage.ticks();
        stream.observe(&json!({"rateLimits": {
            "limitId": "codex",
            "primary": {"usedPercent": 52, "windowDurationMins": 300},
            "secondary": {"usedPercent": 37, "windowDurationMins": 10_080}
        }}));
        within("account stream was not stored", changed.changed())
            .await
            .unwrap();
        let before = usage.stored(&key).await.unwrap().unwrap();
        assert_eq!(
            before
                .windows
                .iter()
                .map(|window| window.used_percent)
                .collect::<Vec<_>>(),
            vec![52.0, 37.0]
        );
        clock.set_ms(START + MINUTE);
        stream.observe(&json!({"rateLimits": {
            "limitId": "codex-spark",
            "primary": {"usedPercent": 99, "windowDurationMins": 300},
            "secondary": {"usedPercent": 98, "windowDurationMins": 10_080}
        }}));
        drop(stream);
        within("stream worker did not drain", worker).await.unwrap();
        let after = usage.stored(&key).await.unwrap().unwrap();
        assert_eq!(after.windows, before.windows);
        assert_eq!(
            usage.until_due(&source, &key, false, None).await,
            Duration::from_secs(4 * 60)
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn stream_updates_topic_and_token_pool_alias_but_not_an_invalidated_binding() {
    if !crate::tests::rooted(
        "usage::tests::stream_updates_topic_and_token_pool_alias_but_not_an_invalidated_binding",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, _) = watched(Arc::new(PiProvider::default())).await;
        let pool = usage.inner.cli.pool();
        let credential = Credential::Token {
            token: "fixture-stream-token".into(),
            identity: None,
            expires_at: None,
        };
        let mut record = super::super::records::new_record(
            "11111111-1111-4111-8111-111111111111".into(),
            Provider::Claude,
            &credential,
            START,
        )
        .unwrap();
        record.token_place_ids.push("default".into());
        pool.save_parked(&record, Some(&credential)).await.unwrap();
        let source = UsageSource::Place {
            provider: AccountProvider::Claude,
            place_id: "default".into(),
        };
        let key = source_key(&source).unwrap();
        let identity = minicode_harness::api::UsageIdentity {
            provider: AccountProvider::Claude,
            place: "default".into(),
            identity: usage_identity(&credential).unwrap().unwrap(),
            generation: usage.generation(&key),
        };
        let mut initial = report(
            meters::claude(
                &json!({"five_hour": {"utilization":79, "resets_at": START / 1000 + 3600}})
                    .to_string(),
                START,
            )
            .unwrap(),
            None,
        );
        initial.identity_key = Some(identity.identity.clone());
        initial.fetched_at = Some(START);
        usage.save(&key, &initial).await.unwrap();
        let mut topic = usage.subscribe(&source).await.unwrap();
        topic.borrow_and_update();
        let stream = usage.ingress().bind(identity.clone());
        let mut changed = usage.ticks();
        stream
            .observe(&json!({"rate_limit_info":{"rateLimitType":"five_hour", "utilization":0.84}}));
        let observed = item_report(&next_item(&mut topic).await);
        within("stream aliases were not published", changed.changed())
            .await
            .unwrap();
        assert_eq!(observed.windows[0].used_percent, 84.0);
        assert_eq!(observed.windows[0].observed_at, Some(START));
        assert_eq!(observed.windows[0].resets_at, Some(START + 60 * MINUTE));
        let pooled = usage
            .stored(&pool_key(Provider::Claude, &record.id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            pooled.identity_key.as_deref(),
            Some(record.identity_key.as_str())
        );
        assert_eq!(pooled.windows, observed.windows);
        stream.observe(&json!({"rate_limit_info":{
            "rateLimitType":"five_hour", "utilization":0.85, "resetsAt": START / 1000 + 7200
        }}));
        let updated = item_report(&next_item(&mut topic).await);
        assert_eq!(updated.windows[0].used_percent, 85.0);
        assert_eq!(updated.windows[0].resets_at, Some(START + 120 * MINUTE));
        usage
            .invalidate_place(Provider::Claude, "default", true)
            .await;
        usage
            .observe_stream(&identity, observed.windows)
            .await
            .unwrap();
        assert!(usage.stored(&key).await.unwrap().is_none());
        drop(stream);
        drop(topic);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn parse_time_reads_rfc3339_through_jiff() {
    for (text, expected) in [
        ("1970-01-01T00:00:00Z", Some(0)),
        ("1970-01-01t00:00:00z", Some(0)),
        ("1970-01-01 00:00:00Z", Some(0)),
        ("1970-01-01T00:00Z", Some(0)),
        ("1970-01-01T00:00:00.1Z", Some(100)),
        ("1970-01-01T00:00:00.12Z", Some(120)),
        ("1970-01-01T00:00:00.123Z", Some(123)),
        ("1970-01-01T00:00:00,123Z", Some(123)),
        ("1970-01-01T00:00:00.123456789Z", Some(123)),
        ("1969-12-31T23:59:59.123456Z", Some(-876)),
        ("1970-01-01T00:00:60Z", Some(59_000)),
        ("1970-01-01T01:30:00+01:30", Some(0)),
        ("1969-12-31T22:30:00-01:30", Some(0)),
        ("1970-01-01T00:00:00-00:00", Some(0)),
        ("1970-01-01T00:00:00+0130", Some(-5_400_000)),
        ("1970-01-01T00:00:00+24:00", Some(-86_400_000)),
        ("1970-01-01T00:00:00Z[UTC]", Some(0)),
        ("+001970-01-01T00:00:00Z", Some(0)),
        ("2000-02-29T12:34:56Z", Some(951_827_696_000)),
        ("0000-01-01T00:00:00Z", Some(-62_167_219_200_000)),
        ("0000-01-01T00:00:00+23:59", Some(-62_167_305_540_000)),
        ("9999-12-30T22:00:00.999Z", Some(253_402_207_200_999)),
        ("9999-12-30T22:00:01Z", None),
        ("9999-12-31T23:59:59.999Z", None),
        ("1970-01-01", None),
        ("1970-01-01T00:00:00", None),
        ("70-01-01T00:00:00Z", None),
        ("1970-13-01T00:00:00Z", None),
        ("1970-00-01T00:00:00Z", None),
        ("1970-01-00T00:00:00Z", None),
        ("1900-02-29T00:00:00Z", None),
        ("2000-02-30T00:00:00Z", None),
        ("1970-01-01T24:00:00Z", None),
        ("1970-01-01T00:60:00Z", None),
        ("1970-01-01T00:00:00.Z", None),
        ("1970-01-01T00:00:00.1234567890Z", None),
        ("1970-01-01T00:00:00+00:60", None),
        ("1970-01-01T00:00:00+26:00", None),
        ("1970-01-01T00:00:00Z ", None),
        ("+275760-09-13T00:00:00.000Z", None),
        ("+275760-09-13T00:00:00.001Z", None),
        ("-271821-04-20T00:00:00.000Z", None),
        ("-271821-04-19T23:59:59.999Z", None),
    ] {
        assert_eq!(parse_time(text), expected, "{text}");
    }
}

#[test]
fn retry_after_rejects_overflow_and_invalid_dates() {
    for value in [
        "Sun, 06 Nov 9223372036854775807 08:49:37 GMT",
        "Sun, 06 Nov 1994 99:49:37 GMT",
        "Sun, 31 Feb 1994 08:49:37 GMT",
        "9223372036854775807",
    ] {
        assert_eq!(
            retry_after(&[("Retry-After".into(), value.into())], 1_000),
            None,
            "{value}"
        );
    }
    assert_eq!(
        retry_after(
            &[("Retry-After".into(), "Sun, 06 Nov 1994 08:49:37 GMT".into())],
            1_000
        ),
        Some(784_111_777_000)
    );
    assert_eq!(
        retry_after(&[("Retry-After".into(), "120".into())], 1_000),
        Some(121_000)
    );
}

#[test]
fn local_oauth_expiry_does_not_manufacture_a_provider_rejection() {
    if !crate::tests::rooted(
        "usage::tests::local_oauth_expiry_does_not_manufacture_a_provider_rejection",
    ) {
        return;
    }
    struct Rejected(std::sync::atomic::AtomicUsize);
    #[async_trait]
    impl minicode_platform::http::HttpClient for Rejected {
        async fn send(
            &self,
            request: HttpRequest,
        ) -> Result<HttpOutcome, minicode_platform::http::HttpReadLimit> {
            assert_eq!(request.method, Method::GET);
            if request.url == crate::http::CLAUDE_PROFILE_URL {
                return Ok(HttpOutcome::Declined("no profile in this case".into()));
            }
            assert!([OAUTH_USAGE_URL, CODEX_USAGE_URL].contains(&request.url.as_str()));
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(HttpOutcome::Response {
                status: 401,
                body: Bytes::new(),
                headers: Vec::new(),
            })
        }
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            use base64::Engine;
            use std::sync::atomic::Ordering::SeqCst;

            let provider = Arc::new(Rejected(std::sync::atomic::AtomicUsize::new(0)));
            let (usage, _, manager, env) =
                crate::tests::usage_fixture_with(provider.clone(), minicode_kernel::Clock::system())
                    .await;
            let now = env.clock.now_ms();
            for owner in [Provider::Claude, Provider::Codex] {
                let before = provider.0.load(SeqCst);
                for (expires, reason, requests) in [
                    (now - 60_000, UsageFailureReason::NotReported, before),
                    (now + 3_600_000, UsageFailureReason::SignInExpired, before + 1),
                ] {
                    let credential = match owner {
                        Provider::Claude => Credential::ClaudeOauth {
                            blob: json!({"claudeAiOauth": {
                                "accessToken": "fixture-access", "refreshToken": "fixture-refresh",
                                "expiresAt": expires,
                            }}).to_string(),
                            oauth_account: "{}".into(),
                        },
                        Provider::Codex => {
                            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
                                .encode(json!({"exp": expires / 1000}).to_string());
                            Credential::CodexAuth {
                                auth_json: json!({"tokens": {
                                    "access_token": format!("e30.{claims}.signature"),
                                    "refresh_token": "fixture-refresh", "account_id": "fixture-account",
                                }}).to_string(),
                            }
                        }
                        Provider::Opencode | Provider::Antigravity => unreachable!(),
                    };
                    let mut read = credential_usage(&env, owner, &credential, Some("fixture-account"), true)
                        .await.unwrap();
                    assert_eq!(provider.0.load(SeqCst), requests);
                    assert_eq!(read.usage.failure.as_ref().unwrap().reason, reason);
                    assert!(read.failed);
                    read.usage.identity_key = Some("fixture-account".into());
                    let mut previous = claude_answer(&json!({"seven_day": {
                        "utilization": 100, "resets_at": super::super::slots::stamp(now + 3_600_000),
                    }}).to_string(), now);
                    previous.usage.identity_key = read.usage.identity_key.clone();
                    let previous = settle(None, previous, now - 1_000);
                    let result = settle(Some(previous.clone()), read, now);
                    assert_eq!(result.windows, previous.windows);
                    assert_eq!(result.fetched_at, previous.fetched_at);
                    assert!(!crate::rotation::current_reading(&result, "fixture-account", now));
                }
            }
            usage.stop().await;
            manager.stop().await;
        });
}

#[test]
fn a_claude_folder_with_a_token_reads_as_the_token_not_the_login_it_keeps() {
    let record = |provider, credential: Credential, places: &[&str]| {
        let mut record =
            super::super::records::new_record("id".into(), provider, &credential, 0).unwrap();
        record.token_place_ids = places.iter().map(|&place| place.to_owned()).collect();
        record
    };
    let login = record(
        Provider::Claude,
        Credential::ClaudeOauth {
            blob: "{}".into(),
            oauth_account: r#"{"accountUuid":"a","organizationUuid":"o"}"#.into(),
        },
        &[],
    );
    let token = record(
        Provider::Claude,
        Credential::Token {
            token: "fixture-token".into(),
            identity: None,
            expires_at: None,
        },
        &["default"],
    );
    let with_token = [login.clone(), token.clone()];
    assert!(!reads_as("default", &login, &with_token));
    assert!(reads_as("default", &token, &with_token));
    assert!(reads_as("work", &login, &with_token));
    assert!(reads_as("default", &login, std::slice::from_ref(&login)));
    assert!(!reads_as(PI, &login, std::slice::from_ref(&login)));
}

#[test]
fn last_good_usage_is_retained_only_for_the_same_login() {
    let mut good = claude_answer(r#"{"five_hour":{"utilization":42}}"#, 0);
    good.usage.identity_key = Some("A".into());
    let good = settle(None, good, 400);
    assert_eq!(
        good.fetched_at,
        Some(400),
        "a good read is stamped when it was read"
    );
    assert_eq!(good.windows[0].used_percent, 42.0);
    for identity in ["A", "B"] {
        let mut failed = missed(Miss::Failed, UsageFailureReason::Unreachable, "offline");
        failed.usage.identity_key = Some(identity.into());
        let result = settle(Some(good.clone()), failed, 1_000);
        let same = identity == "A";
        assert_eq!(result.windows.len(), usize::from(same));
        assert_eq!(result.identity_key.as_deref(), Some(identity));
        assert_eq!(
            result.failure,
            Some(UsageFailure {
                reason: UsageFailureReason::Unreachable,
                message: "offline".into(),
            })
        );
        assert_eq!(result.retry_at, Some(31_000));
        assert_eq!(
            result.fetched_at,
            same.then_some(400),
            "the time shown is the kept read's, never the failure's"
        );
    }
}

#[test]
fn a_paused_subscription_replaces_the_last_reading_instead_of_keeping_its_bars() {
    let mut idle = claude_answer(
        r#"{"five_hour":{"utilization":0},"seven_day":{"utilization":0}}"#,
        0,
    );
    idle.usage.identity_key = Some("A".into());
    let idle = settle(None, idle, 400);
    assert_eq!(idle.windows.len(), 2);
    let mut paused = super::claude::paused_subscription(
        super::claude::SUBSCRIPTION_PAUSED,
        &claude_answer("{}", 0),
    );
    paused.usage.identity_key = Some("A".into());
    let result = settle(Some(idle), paused, 1_000);
    assert!(
        result.windows.is_empty(),
        "no 0% bars that look like live data"
    );
    assert_eq!(
        result.failure.map(|failure| failure.reason),
        Some(UsageFailureReason::SubscriptionPaused)
    );
    assert_eq!(result.retry_at, None);
}

#[test]
fn a_meters_only_read_keeps_the_last_resets_and_an_inventory_answer_replaces_them() {
    let mut first = claude_answer(
        r#"{"five_hour":{"utilization":10},"cedar_ember":{"eligible":true,"grants":[
            {"id":"g","label":"Fable reset","resets_left":1,"resets_total":1,"paused":false,
             "ends_at":"2099-03-09T16:59:00+00:00"}]}}"#,
        0,
    );
    first.usage.identity_key = Some("A".into());
    let first = settle(None, first, 100);
    assert_eq!(first.resets.len(), 1);
    let mut meters_only = claude_answer(r#"{"five_hour":{"utilization":20}}"#, 0);
    meters_only.usage.identity_key = Some("A".into());
    meters_only.resets_read = ResetsRead::NotAsked;
    let kept = settle(Some(first.clone()), meters_only, 200);
    assert_eq!(kept.resets, first.resets);
    let mut answered = claude_answer(r#"{"five_hour":{"utilization":20}}"#, 0);
    answered.usage.identity_key = Some("A".into());
    assert!(settle(Some(first), answered, 300).resets.is_empty());
}

#[test]
fn a_pi_read_of_a_claude_account_never_counts_as_asking_for_its_reset_inventory() {
    let read = super::pi::parse_pi_usage(
        "anthropic",
        br#"{"five_hour":{"utilization":10},"seven_day":{"utilization":20}}"#,
    );
    assert_eq!(read.usage.windows.len(), 2);
    assert!(
        read.resets_read == ResetsRead::NotAsked,
        "Pi's usage endpoint never answers with reset inventory"
    );
}

#[test]
fn reset_inventory_is_due_hourly_and_daily_after_a_refusal() {
    if !crate::tests::rooted(
        "usage::tests::reset_inventory_is_due_hourly_and_daily_after_a_refusal",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, _clock) = watched(Arc::new(PiProvider::default())).await;
        assert!(usage.inventory_due(Some("A"), 0));
        usage.note_inventory("A", ResetsRead::NotAsked, 0);
        assert!(
            usage.inventory_due(Some("A"), 0),
            "a read that never asked is no answer"
        );
        usage.note_inventory("A", ResetsRead::Answered, 0);
        assert!(!usage.inventory_due(Some("A"), INVENTORY_EVERY_MS - 1));
        assert!(usage.inventory_due(Some("A"), INVENTORY_EVERY_MS));
        usage.note_inventory("A", ResetsRead::Refused, 0);
        assert!(!usage.inventory_due(Some("A"), INVENTORY_REFUSED_EVERY_MS - 1));
        assert!(usage.inventory_due(Some("A"), INVENTORY_REFUSED_EVERY_MS));
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_watched_source_does_not_wait_out_the_previous_logins_retry_deadline() {
    if !crate::tests::rooted(
        "usage::tests::a_watched_source_does_not_wait_out_the_previous_logins_retry_deadline",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, _clock) = watched(Arc::new(PiProvider::default())).await;
        let source = pi_source();
        let key = source_key(&source).unwrap();
        let mut held = missed(Miss::Failed, UsageFailureReason::ProviderError, "429").usage;
        held.retry_at = Some(START + 60 * MINUTE);
        held.identity_key = Some("the-previous-login".into());
        usage.save(&key, &held).await.unwrap();
        assert_eq!(
            usage.until_due(&source, &key, true, None).await,
            Duration::ZERO,
            "the login now in the place reads at once"
        );
        let (_, current) = usage.source_identity(&source).await.unwrap().unwrap();
        held.identity_key = Some(current);
        usage.save(&key, &held).await.unwrap();
        assert_eq!(
            usage.until_due(&source, &key, true, None).await,
            Duration::from_secs(60 * 60),
            "the same login keeps its own deadline"
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_retry_after_of_zero_still_waits_the_minimum_before_the_next_read() {
    for header in ["0", "-5", "10"] {
        let mut failed = missed(Miss::Failed, UsageFailureReason::ProviderError, "429");
        failed.usage.retry_at = retry_after(&[("Retry-After".into(), header.into())], 1_000);
        assert_eq!(
            settle(None, failed, 1_000).retry_at,
            Some(1_000 + RETRY_MIN_MS),
            "{header}"
        );
    }
}

#[test]
fn an_unreadable_answer_is_a_failed_read_and_a_usageless_one_is_definite() {
    let good = settle(
        None,
        claude_answer(r#"{"five_hour":{"utilization":42}}"#, 0),
        100,
    );
    let unreadable = settle(Some(good.clone()), claude_answer("nope", 0), 200);
    assert_eq!(unreadable.windows.len(), 1);
    assert_eq!(
        unreadable.failure.as_ref().map(|failure| failure.reason),
        Some(UsageFailureReason::UnexpectedResponse)
    );
    let usageless = settle(Some(good), claude_answer("{}", 0), 300);
    assert!(usageless.windows.is_empty());
    assert_eq!(
        usageless.failure.as_ref().map(|failure| failure.reason),
        Some(UsageFailureReason::NotReported)
    );
    assert_eq!(usageless.retry_at, None);
}
