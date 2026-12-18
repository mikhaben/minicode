use super::*;
use crate::oauth::{RefreshDeps, Refresher};
use crate::records::{Credential, new_record};
use hyper::http::Method;
use minicode_kernel::ManualClock;
use minicode_runtime::WorkFence;
use minicode_testkit::http::FakeHttp;

struct SlowRefresh(Arc<ManualClock>);

#[async_trait::async_trait]
impl HttpClient for SlowRefresh {
    async fn send(&self, _: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        self.0.set_ms(self.0.clock().now_ms() + 10_000);
        Ok(HttpOutcome::Response {
            status: 403,
            body: bytes::Bytes::from_static(br#"{"error":"billing_error"}"#),
            headers: vec![("Retry-After".into(), "60".into())],
        })
    }
}

#[test]
fn refresh_retry_after_starts_when_the_response_arrives() {
    if !rooted("tests::refresh_recovery::refresh_retry_after_starts_when_the_response_arrives") {
        return;
    }
    runtime().block_on(async {
        let clock = Arc::new(ManualClock::new(1_000_000));
        let claude: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
            native: Arc::from(minicode_integrations::claude::harness()),
            writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let pi = Arc::from(minicode_integrations::pi::harness());
        let fixture = fixture_on(
            vec![claude, pi],
            Arc::new(SlowRefresh(clock.clone())),
            None,
            clock.clock(),
        );
        fixture.folder(".claude");
        fixture
            .db
            .write(|tx| {
                tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
                Ok(())
            })
            .await
            .unwrap();
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        let refresher = Refresher::new(RefreshDeps {
            pool: fixture.pool.clone(),
            lock: lock.clone(),
            manager: manager.clone(),
            reconciler,
            fence: WorkFence::open(fixture.db.clone()).await.unwrap(),
            events: crate::AccountEvents::new(),
            notices: Arc::new(|_| async {}.boxed()),
        });
        let credential = claude_login(CLAUDE_ACCOUNT);
        let record = new_record(
            uuid::Uuid::new_v4().to_string(),
            Provider::Claude,
            &credential,
            0,
        )
        .unwrap();
        fixture
            .pool
            .save_parked(&record, Some(&credential))
            .await
            .unwrap();
        let held = lock.lock().await;
        refresher
            .refresh_record_locked(&held, Provider::Claude, &record.id, true)
            .await
            .unwrap();
        assert_eq!(
            crate::operations::RefreshLocked::retry_at(&refresher, &record.id),
            Some(1_070_000)
        );
        drop(held);
        manager.stop().await;
    });
}

#[test]
fn an_uncertain_refresh_then_a_restriction_never_presents_the_token_a_third_time() {
    if !rooted(
        "tests::refresh_recovery::an_uncertain_refresh_then_a_restriction_never_presents_the_token_a_third_time",
    ) {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        let clock = ManualClock::new(1_000_000);
        let claude: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
            native: Arc::from(minicode_integrations::claude::harness()),
            writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let pi = Arc::from(minicode_integrations::pi::harness());
        let (_folders, folders_rx) = watch::channel(data_folders(serde_json::json!({
            "claude": "~/claude-test"
        })));
        let fixture = fixture_on(vec![claude, pi], http.clone(), Some(folders_rx), clock.clock());
        fixture.folder("claude-test");
        fixture.db.write(|tx| {
            tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
            Ok(())
        }).await.unwrap();
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        let refresher = Refresher::new(RefreshDeps {
            pool: fixture.pool.clone(),
            lock: lock.clone(),
            manager: manager.clone(),
            reconciler,
            fence: WorkFence::open(fixture.db.clone()).await.unwrap(),
            events: crate::AccountEvents::new(),
            notices: Arc::new(|_| async {}.boxed()),
        });
        for (case, status) in [400, 401].into_iter().enumerate() {
            let credential = Credential::ClaudeOauth {
                blob: serde_json::json!({"claudeAiOauth": {
                    "accessToken": "synthetic-access",
                    "refreshToken": "synthetic-refresh",
                    "expiresAt": 0
                }}).to_string(),
                oauth_account: serde_json::json!({"accountUuid": format!("a-{status}"), "organizationUuid":"o"}).to_string(),
            };
            let record = new_record(uuid::Uuid::new_v4().to_string(), Provider::Claude, &credential, 0).unwrap();
            fixture.pool.save_parked(&record, Some(&credential)).await.unwrap();
            for (status, body) in [(500, "{}"), (status, r#"{"error":"account_on_hold"}"#)] {
                http.script(Method::POST, crate::oauth::CLAUDE_TOKEN_URL, Ok(HttpOutcome::Response {
                    status,
                    body: bytes::Bytes::from(body),
                    headers: Vec::new(),
                }));
            }
            let held = lock.lock().await;
            refresher.refresh_record_locked(&held, Provider::Claude, &record.id, true).await.unwrap();
            clock.set_ms(clock.clock().now_ms() + 3_600_000);
            refresher.refresh_record_locked(&held, Provider::Claude, &record.id, true).await.unwrap();
            clock.set_ms(clock.clock().now_ms() + 3_600_001);
            let failure = refresher.refresh_record_locked(&held, Provider::Claude, &record.id, true).await.err().unwrap();
            assert_eq!(minicode_kernel::error::BackendError::from(failure).reason.as_deref(), Some("reconnect_needed"));
            assert_eq!(http.requests().len(), (case + 1) * 2);
            let stored = fixture.pool.record(Provider::Claude, &record.id).await.unwrap();
            assert!(stored.refresh_uncertain && stored.refresh_retried);
        }
        manager.stop().await;
    });
}

#[test]
fn a_lost_refresh_answer_keeps_its_last_presentation_past_a_short_outage() {
    if !rooted(
        "tests::refresh_recovery::a_lost_refresh_answer_keeps_its_last_presentation_past_a_short_outage",
    ) {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        let clock = ManualClock::new(1_000_000);
        let claude: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
            native: Arc::from(minicode_integrations::claude::harness()),
            writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let pi = Arc::from(minicode_integrations::pi::harness());
        let fixture = fixture_on(vec![claude, pi], http.clone(), None, clock.clock());
        fixture.folder(".claude");
        fixture
            .db
            .write(|tx| {
                tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
                Ok(())
            })
            .await
            .unwrap();
        let reconciler = Reconciler::new(fixture.pool.clone());
        let (manager, lock, allowed) = fixture.manager(&reconciler).await;
        retried_until(&manager, &allowed, ManagerStatus::Managing).await;
        let refresher = Refresher::new(RefreshDeps {
            pool: fixture.pool.clone(),
            lock: lock.clone(),
            manager: manager.clone(),
            reconciler,
            fence: WorkFence::open(fixture.db.clone()).await.unwrap(),
            events: crate::AccountEvents::new(),
            notices: Arc::new(|_| async {}.boxed()),
        });
        let credential = Credential::ClaudeOauth {
            blob: serde_json::json!({"claudeAiOauth": {
                "accessToken": "synthetic-access",
                "refreshToken": "synthetic-refresh",
                "expiresAt": 0
            }})
            .to_string(),
            oauth_account: serde_json::json!({"accountUuid": "a-outage", "organizationUuid": "o"})
                .to_string(),
        };
        let record = new_record(
            uuid::Uuid::new_v4().to_string(),
            Provider::Claude,
            &credential,
            0,
        )
        .unwrap();
        fixture
            .pool
            .save_parked(&record, Some(&credential))
            .await
            .unwrap();
        for retry in ["60", "7200"] {
            http.script(
                Method::POST,
                crate::oauth::CLAUDE_TOKEN_URL,
                Ok(HttpOutcome::Response {
                    status: 502,
                    body: bytes::Bytes::from_static(b"{}"),
                    headers: vec![("Retry-After".into(), retry.into())],
                }),
            );
        }
        let held = lock.lock().await;
        let first = refresher
            .refresh_record_locked(&held, Provider::Claude, &record.id, false)
            .await
            .unwrap();
        assert_eq!(first, crate::operations::RefreshOutcome::Failed);
        for _ in 0..5 {
            clock.set_ms(clock.clock().now_ms() + 60_000);
            let heartbeat = refresher
                .refresh_record_locked(&held, Provider::Claude, &record.id, false)
                .await
                .unwrap();
            assert_eq!(heartbeat, crate::operations::RefreshOutcome::NotDue);
        }
        assert_eq!(http.requests().len(), 1);
        let stored = fixture
            .pool
            .record(Provider::Claude, &record.id)
            .await
            .unwrap();
        assert!(stored.refresh_uncertain && !stored.refresh_retried);
        clock.set_ms(1_000_000 + 3_600_000);
        refresher
            .refresh_record_locked(&held, Provider::Claude, &record.id, false)
            .await
            .unwrap();
        assert_eq!(http.requests().len(), 2);
        assert_eq!(
            crate::operations::RefreshLocked::retry_at(&refresher, &record.id),
            Some(clock.clock().now_ms() + 7_200_000)
        );
        drop(held);
        manager.stop().await;
    });
}
