use super::*;

impl UsageService {
    pub(crate) async fn clear_usage_of_moved_logins(&self, provider: Provider) {
        let prefix = place_key(provider, "");
        let shown: Vec<(String, UsageReport)> = self
            .inner
            .topics
            .lock()
            .await
            .iter()
            .filter_map(|(key, published)| {
                let place = key.strip_prefix(&prefix)?;
                let data = published.sender.borrow().data.to_value();
                match serde_json::from_value::<UsageResult>(data).ok()? {
                    UsageResult::Fetch(fetch) => Some((place.to_owned(), fetch.usage)),
                    UsageResult::Unknown => None,
                }
            })
            .collect();
        for (place, usage) in shown {
            let source = UsageSource::Place {
                provider: provider.into(),
                place_id: place.clone(),
            };
            if matches!(self.matches_source(&source, &usage).await, Ok(false)) {
                if provider == Provider::Opencode {
                    self.invalidate_place(provider, &place, false).await;
                } else {
                    self.invalidate_report(place_key(provider, &place), false, true, true, false)
                        .await;
                }
            }
        }
        let Some(source @ UsageSource::Pi { provider: pi }) = pi_source(provider) else {
            return;
        };
        if let Ok(key) = source_key(&source)
            && let Ok(Some(report)) = self.stored(&key).await
            && matches!(self.matches_source(&source, &report).await, Ok(false))
        {
            let preserved = async {
                if let Some((owner, identity)) = self.source_identity(&source).await?
                    && let Some(promoted) = self.cached_identity(owner, &identity).await?
                {
                    for (alias, _) in self.pi_aliases(pi, &identity).await? {
                        self.save(&alias, &promoted)
                            .await
                            .map_err(AccountsError::from)?;
                    }
                }
                Ok::<(), BackendError>(())
            }
            .await;
            if let Err(error) = preserved {
                tracing::warn!(
                    event = "accounts.usage_store",
                    subsystem = "accounts",
                    outcome = "error",
                    error_kind = "usage.identity_promotion",
                    "cannot preserve usage while resolving the Pi account: {error}"
                );
                return;
            }
            self.invalidate_key(key, false, true).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_TOKEN: &str = "sk-ant-oat01-synthetic-max";
    const TEAM_TOKEN: &str = "sk-ant-oat01-synthetic-team";

    struct Messages;

    #[async_trait]
    impl minicode_platform::http::HttpClient for Messages {
        async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
            assert_eq!(request.url, CLAUDE_MESSAGES_URL);
            let bearer = request
                .headers
                .iter()
                .find(|(name, _)| name == "Authorization")
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            let (session, weekly) = match bearer.strip_prefix("Bearer ") {
                Some(MAX_TOKEN) => ("0.25", "0.5"),
                Some(TEAM_TOKEN) => ("0", "0.125"),
                other => panic!("a message sent with an unexpected token {other:?}"),
            };
            Ok(HttpOutcome::Response {
                status: 200,
                body: Bytes::new(),
                headers: vec![
                    (format!("{UNIFIED}5h-utilization"), session.to_owned()),
                    (format!("{UNIFIED}7d-utilization"), weekly.to_owned()),
                ],
            })
        }
    }

    fn token(token: &str) -> Credential {
        bare_token(token)
    }

    async fn next_fetch(topic: &mut watch::Receiver<TopicItem>) -> UsageReport {
        loop {
            tokio::time::timeout(crate::tests::WAIT, topic.changed())
                .await
                .expect("the place's usage was not read again")
                .unwrap();
            let data = topic.borrow_and_update().data.to_value();
            if let Ok(UsageResult::Fetch(fetch)) = serde_json::from_value::<UsageResult>(data) {
                return fetch.usage;
            }
        }
    }

    fn used(report: &UsageReport) -> Vec<f64> {
        report
            .windows
            .iter()
            .map(|window| window.used_percent)
            .collect()
    }

    #[test]
    fn a_place_showing_the_max_login_reads_the_team_login_that_replaced_it() {
        if !crate::tests::rooted(
            "usage::moved_logins::tests::a_place_showing_the_max_login_reads_the_team_login_that_replaced_it",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (usage, _, manager, _) = crate::tests::usage_fixture_with(
                    Arc::new(Messages),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let pool = usage.inner.cli.pool();
                let (max_token, team_token) = (token(MAX_TOKEN), token(TEAM_TOKEN));
                let mut max = crate::records::new_record(
                    "11111111-1111-4111-8111-111111111111".into(),
                    Provider::Claude,
                    &max_token,
                    0,
                )
                .unwrap();
                max.token_place_ids.push("default".into());
                pool.save_parked(&max, Some(&max_token)).await.unwrap();
                let source = UsageSource::Place {
                    provider: AccountProvider::Claude,
                    place_id: "default".into(),
                };
                let mut topic = usage.subscribe(&source).await.unwrap();
                let shown = next_fetch(&mut topic).await;
                assert_eq!(used(&shown), vec![25.0, 50.0]);
                assert_eq!(
                    shown.identity_key,
                    Some(format!("token:{}", token_digest(MAX_TOKEN)))
                );
                max.token_place_ids.clear();
                pool.save_parked(&max, Some(&max_token)).await.unwrap();
                let mut team = crate::records::new_record(
                    "22222222-2222-4222-8222-222222222222".into(),
                    Provider::Claude,
                    &team_token,
                    0,
                )
                .unwrap();
                team.token_place_ids.push("default".into());
                pool.save_parked(&team, Some(&team_token)).await.unwrap();
                usage.clear_usage_of_moved_logins(Provider::Claude).await;
                let shown = next_fetch(&mut topic).await;
                assert_eq!(used(&shown), vec![0.0, 12.5]);
                assert_eq!(
                    shown.identity_key,
                    Some(format!("token:{}", token_digest(TEAM_TOKEN)))
                );
                drop(topic);
                usage.stop().await;
                manager.stop().await;
            });
    }
}
