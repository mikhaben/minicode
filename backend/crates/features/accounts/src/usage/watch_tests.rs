use super::*;

#[test]
fn a_watched_source_reads_after_five_silent_minutes_and_its_backoff() {
    let minute = 60_000;
    let now = 1_000 * minute;
    assert_eq!(next_read(now, None, None, true), now);
    assert_eq!(next_read(now, Some(now - 5 * minute), None, true), now);
    assert_eq!(
        next_read(now, Some(now - 4 * minute), None, true),
        now + minute
    );
    assert_eq!(next_read(now, Some(now - 5 * minute), None, false), now);
    assert_eq!(
        next_read(now, Some(now), Some(now + 60 * minute), false),
        now + 60 * minute
    );
    assert_eq!(
        next_read(now, Some(now), Some(now + minute), false),
        now + 5 * minute
    );
    assert_eq!(next_read(now, None, Some(now + minute), true), now + minute);
}

#[derive(Default)]
pub(super) struct PiProvider {
    reads: std::sync::atomic::AtomicUsize,
    status: std::sync::atomic::AtomicU16,
    hold: bool,
    arrived: Notify,
    release: Notify,
}

impl PiProvider {
    fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl minicode_platform::http::HttpClient for PiProvider {
    async fn send(
        &self,
        request: HttpRequest,
    ) -> Result<HttpOutcome, minicode_platform::http::HttpReadLimit> {
        if request.url == crate::http::CLAUDE_PROFILE_URL {
            return Ok(HttpOutcome::Declined("no profile in this case".into()));
        }
        assert_eq!(request.url, OAUTH_USAGE_WITHOUT_RESETS_URL);
        let read = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.hold && read == 0 {
            self.arrived.notify_one();
            self.release.notified().await;
        }
        Ok(HttpOutcome::Response {
            status: match self.status.load(std::sync::atomic::Ordering::SeqCst) {
                0 => 200,
                status => status,
            },
            body: Bytes::from_static(
                br#"{"five_hour":{"utilization":10},"seven_day":{"utilization":20}}"#,
            ),
            headers: Vec::new(),
        })
    }
}

pub(super) const START: i64 = 1_791_000_000_000;
pub(super) const MINUTE: i64 = 60_000;

pub(super) async fn watched(
    provider: Arc<PiProvider>,
) -> (
    UsageService,
    crate::manager::CredentialManager,
    minicode_kernel::ManualClock,
) {
    let clock = minicode_kernel::ManualClock::new(START);
    let (usage, _lock, manager, env) =
        crate::tests::usage_fixture_with(provider, clock.clock()).await;
    let agent = env.home.join(".pi/agent");
    std::fs::create_dir_all(&agent).unwrap();
    let login = json!({ "anthropic": {
        "type": "oauth", "access": "pi-access", "refresh": "pi-refresh",
        "expires": START + 30 * 24 * 60 * MINUTE,
    }});
    std::fs::write(agent.join("auth.json"), login.to_string()).unwrap();
    (usage, manager, clock)
}

pub(super) fn paused() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}

pub(super) fn pi_source() -> UsageSource {
    UsageSource::Pi {
        provider: PiUsageProvider::Anthropic,
    }
}

#[test]
fn pi_access_expiry_and_unauthorized_keep_previous_usage() {
    if !crate::tests::rooted(
        "usage::watch_tests::pi_access_expiry_and_unauthorized_keep_previous_usage",
    ) {
        return;
    }
    paused().block_on(async {
        let provider = Arc::new(PiProvider::default());
        let clock = minicode_kernel::ManualClock::new(START);
        let (usage, _, manager, env) =
            crate::tests::usage_fixture_with(provider.clone(), clock.clock()).await;
        let agent = env.home.join(".pi/agent");
        std::fs::create_dir_all(&agent).unwrap();
        let auth = agent.join("auth.json");
        let login = |expires| {
            json!({"anthropic": {
                "type": "oauth", "access": "pi-access", "refresh": "pi-refresh", "expires": expires,
            }})
        };
        std::fs::write(&auth, login(START + MINUTE).to_string()).unwrap();
        let source = pi_source();
        let key = source_key(&source).unwrap();
        let good = usage.read_now(source.clone(), key.clone()).await.unwrap();
        assert_eq!(good.windows.len(), 2);
        for expired in [true, false] {
            std::fs::write(
                &auth,
                login(if expired { START - 1 } else { START + MINUTE }).to_string(),
            )
            .unwrap();
            provider
                .status
                .store(401, std::sync::atomic::Ordering::SeqCst);
            let report = usage.read_now(source.clone(), key.clone()).await.unwrap();
            assert_eq!(report.windows, good.windows);
            assert_eq!(report.fetched_at, good.fetched_at);
            let failure = report.failure.unwrap();
            assert_eq!(failure.reason, UsageFailureReason::NotReported);
            assert!(!failure.message.contains("sign-in expired"));
        }
        for entry in [
            json!({}),
            json!({"anthropic":{"type":"api_key","key":"fake-key"}}),
        ] {
            std::fs::write(&auth, entry.to_string()).unwrap();
            let report = usage.read_now(source.clone(), key.clone()).await.unwrap();
            assert!(report.windows.is_empty());
            assert_eq!(
                report.failure.unwrap().reason,
                UsageFailureReason::NotSignedIn
            );
        }
        usage.stop().await;
        manager.stop().await;
    });
}

pub(super) async fn within<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    let (expired, expiry) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(crate::tests::WAIT);
        let _ = expired.send(());
    });
    tokio::select! {
        output = future => output,
        _ = expiry => panic!("{what} within {:?}", crate::tests::WAIT),
    }
}

pub(super) async fn next_item(topic: &mut watch::Receiver<TopicItem>) -> TopicItem {
    within("the watched source wasn't read", topic.changed())
        .await
        .unwrap();
    topic.borrow_and_update().clone()
}

pub(super) fn item_report(item: &TopicItem) -> UsageReport {
    let UsageResult::Fetch(fetch) = serde_json::from_value(item.data.to_value()).unwrap() else {
        panic!("the usage topic sent {:?}", item.data);
    };
    fetch.usage
}

#[test]
fn a_watched_source_is_read_on_its_own_until_nobody_watches() {
    if !crate::tests::rooted(
        "usage::watch_tests::a_watched_source_is_read_on_its_own_until_nobody_watches",
    ) {
        return;
    }
    paused().block_on(async {
        let provider = Arc::new(PiProvider::default());
        let (usage, manager, clock) = watched(Arc::clone(&provider)).await;
        let mut topic = usage.subscribe(&pi_source()).await.unwrap();
        assert_eq!(topic.borrow_and_update().data, Value::Null);
        let report = item_report(&next_item(&mut topic).await);
        assert_eq!(
            report
                .windows
                .iter()
                .map(|limit| (limit.label.as_str(), limit.used_percent))
                .collect::<Vec<_>>(),
            [("5-hour", 10.0), ("Weekly", 20.0)]
        );
        assert_eq!(report.fetched_at, Some(START));
        assert_eq!(provider.reads(), 1);

        clock.set_ms(START + 5 * MINUTE);
        tokio::time::advance(REFRESH_EVERY).await;
        let report = item_report(&next_item(&mut topic).await);
        assert_eq!(report.fetched_at, Some(START + 5 * MINUTE));
        assert_eq!(provider.reads(), 2);

        drop(topic);
        for refresher in usage.take_refreshers() {
            within("the refresher didn't end once nobody watched", refresher)
                .await
                .unwrap();
        }
        clock.set_ms(START + 120 * MINUTE);
        tokio::time::advance(Duration::from_secs(7200)).await;
        assert_eq!(provider.reads(), 2, "an unwatched source was read");
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_new_watch_joins_the_read_already_running() {
    if !crate::tests::rooted("usage::watch_tests::a_new_watch_joins_the_read_already_running") {
        return;
    }
    paused().block_on(async {
        let provider = Arc::new(PiProvider {
            hold: true,
            ..PiProvider::default()
        });
        let (usage, manager, _clock) = watched(Arc::clone(&provider)).await;
        let asked = tokio::spawn({
            let usage = usage.clone();
            async move { usage.get(pi_source()).await }
        });
        within(
            "the client's read didn't reach the provider",
            provider.arrived.notified(),
        )
        .await;
        let key = source_key(&pi_source()).unwrap();
        let topic = usage.subscribe(&pi_source()).await.unwrap();
        let joined = async {
            while usage
                .running()
                .get(&key)
                .and_then(|read| read.strong_count())
                != Some(3)
            {
                tokio::task::yield_now().await;
            }
        };
        within("the watch didn't join the running read", joined).await;
        provider.release.notify_one();
        let read = within("the client's read didn't land", asked)
            .await
            .unwrap()
            .unwrap();
        let UsageResult::Fetch(read) = read else {
            panic!("usage.get answered {read:?}");
        };
        assert_eq!(read.usage.windows.len(), 2);
        drop(topic);
        for refresher in usage.take_refreshers() {
            within("the refresher didn't end once nobody watched", refresher)
                .await
                .unwrap();
        }
        assert_eq!(provider.reads(), 1);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn backoff_validates_the_native_login_without_taking_the_account_lock() {
    if !crate::tests::rooted(
        "usage::watch_tests::backoff_validates_the_native_login_without_taking_the_account_lock",
    ) {
        return;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (usage, lock, manager, env) = crate::tests::usage_fixture().await;
            let source = UsageSource::Place {
                provider: AccountProvider::Codex,
                place_id: "default".into(),
            };
            let key = source_key(&source).unwrap();
            let now = env.clock.now_ms();
            let mut read = claude_answer(r#"{"seven_day":{"utilization":3}}"#, now);
            read.usage.identity_key = Some("A".into());
            read.usage.retry_at = Some(now + 60_000);
            let cached = settle(None, read, now);
            usage.save(&key, &cached).await.unwrap();
            usage.inner.bindings.lock().unwrap().insert(
                key.clone(),
                UsageBinding {
                    generation: 7,
                    identity_key: Some("A".into()),
                    changing: false,
                    ..UsageBinding::default()
                },
            );
            let credentials = env.home.join(".codex");
            std::fs::create_dir(&credentials).unwrap();
            let Credential::CodexAuth { auth_json } = crate::tests::rotation::login("A") else {
                unreachable!()
            };
            std::fs::write(credentials.join("auth.json"), auth_json).unwrap();
            let guard = lock.lock().await;
            assert_eq!(
                usage.get(source.clone()).await.unwrap(),
                wire(cached.clone())
            );
            let generation = usage.generation(&key);
            usage
                .invalidate_place(Provider::Codex, "default", true)
                .await;
            assert!(!usage.matches_binding(&source, &key, generation, &cached));
            usage.save(&key, &cached).await.unwrap();
            {
                let mut bindings = usage.inner.bindings.lock().unwrap();
                let binding = bindings.get_mut(&key).unwrap();
                binding.identity_key = Some("B".into());
                binding.changing = false;
            }
            assert!(!usage.matches_binding(&source, &key, usage.generation(&key), &cached));
            drop(guard);
            std::fs::write(credentials.join("auth.json"), "not json").unwrap();
            let error = usage.get(source).await.unwrap_err();
            assert_eq!(error.reason.as_deref(), Some("credential_unreadable"));
            usage.stop().await;
            manager.stop().await;
        });
}

#[test]
fn a_watched_source_whose_read_errors_names_the_error_instead_of_reading_forever() {
    if !crate::tests::rooted(
        "usage::watch_tests::a_watched_source_whose_read_errors_names_the_error_instead_of_reading_forever",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, _clock) = watched(Arc::new(PiProvider::default())).await;
        let source = UsageSource::Pool {
            provider: minicode_protocol::accounts::AccountProvider::Claude,
            account_id: "an-account-the-pool-lost".into(),
        };
        let mut topic = usage.subscribe(&source).await.unwrap();
        assert_eq!(topic.borrow_and_update().data, Value::Null);
        let report = item_report(&next_item(&mut topic).await);
        assert!(report.windows.is_empty());
        let failure = report.failure.unwrap();
        assert_eq!(failure.reason, UsageFailureReason::ReadFailed);
        assert!(!failure.message.is_empty());
        assert_eq!(report.retry_at, Some(START + 5 * MINUTE));
        drop(topic);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_read_that_errors_after_a_shown_report_marks_its_numbers_as_from_their_read_time() {
    if !crate::tests::rooted(
        "usage::watch_tests::a_read_that_errors_after_a_shown_report_marks_its_numbers_as_from_their_read_time",
    ) {
        return;
    }
    paused().block_on(async {
        let (usage, manager, _clock) = watched(Arc::new(PiProvider::default())).await;
        let source = pi_source();
        let key = source_key(&source).unwrap();
        let mut read = claude_answer(r#"{"seven_day":{"utilization":3}}"#, START);
        read.usage.identity_key = Some("A".into());
        let shown = settle(None, read, START);
        let item = |report: Option<UsageReport>| TopicItem {
            data: serde_json::to_value(report.map(wire)).unwrap().into(),
            cursor: "1".into(),
        };
        let sender = watch::Sender::new(item(Some(shown.clone())));
        let mut topic = sender.subscribe();
        usage.inner.topics.lock().await.insert(
            key.clone(),
            Published {
                sender: sender.clone(),
                revision: 1,
                wake: Arc::default(),
                refreshing: true,
            },
        );
        let error = BackendError::new(ErrorCode::Unavailable, "cannot read the stored usage");
        usage
            .show_failed_read(&source, &key, usage.generation(&key), &sender, &error)
            .await;
        let report = item_report(&topic.borrow_and_update());
        assert_eq!(report.windows, shown.windows, "the last numbers stay");
        assert_eq!(report.fetched_at, shown.fetched_at, "with their read time");
        assert_eq!(
            report
                .failure
                .map(|failure| (failure.reason, failure.message)),
            Some((
                UsageFailureReason::ReadFailed,
                "cannot read the stored usage".to_owned()
            )),
            "marked as a failed read, never drawn as current"
        );
        sender.send_replace(item(None));
        usage
            .show_failed_read(&source, &key, usage.generation(&key), &sender, &error)
            .await;
        let alone = item_report(&topic.borrow_and_update());
        assert!(alone.windows.is_empty());
        assert_eq!(
            alone.failure.map(|failure| failure.reason),
            Some(UsageFailureReason::ReadFailed)
        );
        usage.stop().await;
        manager.stop().await;
    });
}

#[derive(Default)]
struct CodexUsage {
    reads: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl minicode_platform::http::HttpClient for CodexUsage {
    async fn send(
        &self,
        request: HttpRequest,
    ) -> Result<HttpOutcome, minicode_platform::http::HttpReadLimit> {
        assert_eq!(request.url, CODEX_USAGE_URL);
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(HttpOutcome::Response {
            status: 200,
            body: Bytes::from(
                json!({"rate_limit": {
                    "primary_window": {"used_percent": 40, "limit_window_seconds": 18_000, "reset_at": 1_791_003_600},
                }})
                .to_string(),
            ),
            headers: Vec::new(),
        })
    }
}

#[test]
fn a_login_renewed_by_its_cli_is_read_at_the_next_heartbeat_not_five_minutes_later() {
    if !crate::tests::rooted(
        "usage::watch_tests::a_login_renewed_by_its_cli_is_read_at_the_next_heartbeat_not_five_minutes_later",
    ) {
        return;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::pause();
            let provider = Arc::new(CodexUsage::default());
            let clock = minicode_kernel::ManualClock::new(START);
            let (usage, _, manager, env) =
                crate::tests::usage_fixture_with(provider.clone(), clock.clock()).await;
            let reads = || provider.reads.load(std::sync::atomic::Ordering::SeqCst);
            let agent = env.home.join(".pi/agent");
            std::fs::create_dir_all(&agent).unwrap();
            let auth = agent.join("auth.json");
            let login = |access: &str, expires: i64| {
                json!({ "openai-codex": {
                    "type": "oauth", "access": access, "refresh": "pi-refresh",
                    "expires": expires, "accountId": "acct-1",
                }})
                .to_string()
            };
            std::fs::write(&auth, login("pi-access", START - MINUTE)).unwrap();
            let heartbeat = usage.inner.renewal.clone();
            heartbeat.bind_usage(usage.ingress());
            heartbeat.heartbeat_step(Provider::Codex).await;
            let source = UsageSource::Pi {
                provider: PiUsageProvider::OpenaiCodex,
            };
            let mut topic = usage.subscribe(&source).await.unwrap();
            let waiting = item_report(&next_item(&mut topic).await);
            assert!(
                waiting
                    .failure
                    .unwrap()
                    .message
                    .contains("until its access token is renewed"),
                "an expired login read as usable"
            );
            assert_eq!(reads(), 0);

            std::fs::write(&auth, login("pi-access-renewed", START + 8 * 60 * MINUTE)).unwrap();
            clock.set_ms(START + 10_000);
            heartbeat.heartbeat_step(Provider::Codex).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            clock.set_ms(START + MINUTE);
            let renewed = item_report(&next_item(&mut topic).await);
            assert!(
                renewed.failure.is_none(),
                "the renewed login still showed {renewed:?}"
            );
            assert!(!renewed.windows.is_empty());
            assert_eq!(reads(), 1);

            clock.set_ms(START + 2 * MINUTE);
            heartbeat.heartbeat_step(Provider::Codex).await;
            std::fs::write(&auth, login("pi-access-again", START + 9 * 60 * MINUTE)).unwrap();
            heartbeat.heartbeat_step(Provider::Codex).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert_eq!(reads(), 1, "a healthy reading was read again on renewal");
            drop(topic);
            usage.stop().await;
            manager.stop().await;
        });
}
