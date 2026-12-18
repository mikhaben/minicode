use super::meters::exhausted_reset;
use super::usage::UsageService;
use minicode_kernel::LogCause;
use minicode_protocol::accounts::{AccountProvider, UsageResult, UsageSource};

impl UsageService {
    pub async fn exhausted_reset(&self, provider: AccountProvider, place: String) -> Option<i64> {
        let source = UsageSource::Place {
            provider,
            place_id: place,
        };
        match self.get(source).await {
            Ok(UsageResult::Fetch(fetch))
                if fetch.usage.failure.is_none()
                    && !fetch.usage.retry_at.is_some_and(|at| at > self.now()) =>
            {
                exhausted_reset(&fetch.usage.windows)
            }
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.usage_reset",
                    subsystem = "accounts",
                    outcome = "error",
                    "cannot read usage for a usage limit's reset time: {error}"
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::meters::{claude, codex_cli};
    use super::*;

    fn claude_reset(body: &str) -> Option<i64> {
        exhausted_reset(&claude(body, 0).ok()?.windows)
    }

    fn codex_reset(body: &str) -> Option<i64> {
        let parsed = serde_json::from_str(body).ok()?;
        exhausted_reset(&codex_cli(&parsed).windows)
    }

    #[test]
    fn the_latest_spent_claude_window_gives_the_reset() {
        let body = r#"{"five_hour":{"utilization":100,"resets_at":"2026-10-10T12:00:00+00:00"},
            "seven_day":{"utilization":40,"resets_at":"2026-10-14T00:00:00Z"}}"#;
        assert_eq!(claude_reset(body), Some(1_791_633_600_000));
        let both = r#"{"five_hour":{"utilization":100,"resets_at":1791633600},
            "seven_day":{"utilization":"100.5","resetsAt":"1791936000000"}}"#;
        assert_eq!(claude_reset(both), Some(1_791_936_000_000));
        let none = r#"{"five_hour":{"utilization":99.9,"resets_at":1791633600}}"#;
        assert_eq!(claude_reset(none), None);
        assert_eq!(claude_reset(r#"{"five_hour":{"utilization":100}}"#), None);
        assert_eq!(claude_reset("not json"), None);
    }

    #[test]
    fn codex_windows_are_kept_by_their_length() {
        let body = r#"{"rateLimits":{"primary":{"usedPercent":100,"windowDurationMins":300,
            "resetsAt":1791633600},"secondary":{"usedPercent":100,"windowDurationMins":10080,
            "resetsAt":1791936000}}}"#;
        assert_eq!(codex_reset(body), Some(1_791_936_000_000));
        let bare =
            r#"{"primary":{"used_percent":100,"window_duration_mins":60,"resets_at":1791633600}}"#;
        assert_eq!(codex_reset(bare), Some(1_791_633_600_000));
        let twice = r#"{"primary":{"usedPercent":10,"windowDurationMins":300,"resetsAt":1791633600},
            "secondary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1791936000}}"#;
        assert_eq!(codex_reset(twice), None);
    }

    #[test]
    fn exhausted_reset_rejects_failed_reads_with_retained_windows_and_during_backoff() {
        if !crate::tests::rooted(
            "resets::tests::exhausted_reset_rejects_failed_reads_with_retained_windows_and_during_backoff",
        ) {
            return;
        }
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use async_trait::async_trait;
        use bytes::Bytes;
        use minicode_kernel::ManualClock;
        use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest};
        use minicode_protocol::accounts::UsageFailureReason;

        use crate::Provider;
        use minicode_harness::api::accounts::Credential;

        type ScriptedResponse = (u16, String, Vec<(String, String)>);

        struct ScriptedHttp {
            responses: std::sync::Mutex<std::collections::VecDeque<ScriptedResponse>>,
            calls: AtomicUsize,
        }

        #[async_trait]
        impl HttpClient for ScriptedHttp {
            async fn send(&self, _request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let (status, body, headers) = self
                    .responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("scripted usage response");
                Ok(HttpOutcome::Response {
                    status,
                    body: Bytes::from(body),
                    headers,
                })
            }
        }

        let start = 1_800_000_000_000;
        let resets = start + 3_600_000;
        let clock = ManualClock::new(start);
        let spent_headers = vec![
            (
                "anthropic-ratelimit-unified-5h-utilization".to_owned(),
                "1.0".to_owned(),
            ),
            (
                "anthropic-ratelimit-unified-5h-reset".to_owned(),
                (resets / 1000).to_string(),
            ),
        ];
        let http = Arc::new(ScriptedHttp {
            responses: std::sync::Mutex::new(std::collections::VecDeque::from([
                (200, "{}".to_owned(), spent_headers),
                (401, String::new(), Vec::new()),
                (500, "provider error".to_owned(), Vec::new()),
            ])),
            calls: AtomicUsize::new(0),
        });
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let f = crate::tests::fixture_on(Vec::new(), http.clone(), None, clock.clock());
                let pool = f.pool.clone();
                let (usage, _, manager, _) = crate::tests::usage_fixture_on(f).await;
                let credential = Credential::Token {
                    token: "synthetic-claude-token".to_owned(),
                    identity: None,
                    expires_at: None,
                };
                let mut record = crate::records::new_record(
                    uuid::Uuid::new_v4().to_string(),
                    Provider::Claude,
                    &credential,
                    start,
                )
                .unwrap();
                record.token_place_ids.push("default".into());
                pool.save_parked(&record, Some(&credential)).await.unwrap();

                assert_eq!(
                    usage
                        .exhausted_reset(AccountProvider::Claude, "default".into())
                        .await,
                    Some(resets)
                );
                assert_eq!(http.calls.load(Ordering::SeqCst), 1);

                clock.set_ms(start + 10 * 60_000);
                assert_eq!(
                    usage
                        .exhausted_reset(AccountProvider::Claude, "default".into())
                        .await,
                    None,
                    "401 SignInExpired with retained spent windows must not supply reset evidence"
                );
                assert_eq!(http.calls.load(Ordering::SeqCst), 2);
                let stored = usage
                    .get(UsageSource::Place {
                        provider: AccountProvider::Claude,
                        place_id: "default".into(),
                    })
                    .await
                    .unwrap();
                let UsageResult::Fetch(fetch) = stored else {
                    panic!("expected cached failed fetch during backoff");
                };
                assert_eq!(
                    fetch.usage.failure.as_ref().map(|f| f.reason),
                    Some(UsageFailureReason::SignInExpired)
                );
                assert!(
                    !fetch.usage.windows.is_empty(),
                    "cached spent windows stay retained for UI"
                );
                assert_eq!(
                    usage
                        .exhausted_reset(AccountProvider::Claude, "default".into())
                        .await,
                    None,
                    "retry during backoff must keep rejecting retained failed windows"
                );
                assert_eq!(http.calls.load(Ordering::SeqCst), 2);

                clock.set_ms(start + 20 * 60_000);
                assert_eq!(
                    usage
                        .exhausted_reset(AccountProvider::Claude, "default".into())
                        .await,
                    None,
                    "transient 500 failure with retained spent windows must also return None"
                );
                assert_eq!(http.calls.load(Ordering::SeqCst), 3);

                usage.stop().await;
                manager.stop().await;
            });
    }
}
