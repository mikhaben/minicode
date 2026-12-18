use super::*;
use minicode_harness::api::accounts::ObservedLogin;

impl UsageService {
    pub(super) async fn source_identity(
        &self,
        source: &UsageSource,
    ) -> Result<Option<(Provider, String)>, BackendError> {
        self.read_source_identity(source, None).await
    }

    pub(super) async fn read_source_identity(
        &self,
        source: &UsageSource,
        observation: Option<PlaceObservation>,
    ) -> Result<Option<(Provider, String)>, BackendError> {
        let pool = self.inner.cli.pool();
        let (provider, credential) = match source {
            UsageSource::Pool {
                provider,
                account_id,
            } => {
                let provider = wire_provider(*provider)?;
                return Ok(Some((
                    provider,
                    pool.record(provider, account_id).await?.identity_key,
                )));
            }
            UsageSource::Place { provider, place_id } => {
                let provider = wire_provider(*provider)?;
                (provider, place_login(pool, provider, place_id).await?)
            }
            UsageSource::Pi { provider } => {
                let provider = pi_owner(*provider)?;
                let records = pool.records(provider).await?;
                let held = match slot(&pool.env, provider, PI, &records) {
                    Ok(held) => held,
                    Err(_) => return Ok(None),
                };
                let now = observation.as_ref().map(|_| pool.now());
                let Ok(login) = held.observe(now).await else {
                    return Ok(None);
                };
                let identity = pi_identity(&login, &records)?;
                if let Some(observation) = observation {
                    observation.record(identity.clone().filter(|_| login.subscription));
                }
                return Ok(identity.map(|identity| (provider, identity)));
            }
            _ => return Ok(None),
        };
        let identity = credential
            .as_ref()
            .map(usage_identity)
            .transpose()?
            .flatten();
        if let Some(observation) = observation {
            observation.record(identity.clone());
        }
        Ok(identity.map(|key| (provider, key)))
    }

    pub(super) async fn cached_identity(
        &self,
        provider: Provider,
        identity: &str,
    ) -> Result<Option<UsageReport>, BackendError> {
        let identity = identity.to_owned();
        let now = self.inner.cli.pool().now();
        let mut identities = vec![identity.clone()];
        for record in self.inner.cli.pool().records(provider).await? {
            if record.identity_key == identity {
                if let Some(fingerprint) = record.token_fingerprint {
                    identities.push(format!("token:{fingerprint}"));
                }
                identities.extend(
                    record
                        .harness_marks
                        .into_iter()
                        .map(|mark| format!("token:{}", mark.access_sha)),
                );
            } else if record
                .token_fingerprint
                .as_deref()
                .is_some_and(|fingerprint| identity == format!("token:{fingerprint}"))
            {
                identities.push(record.identity_key);
            }
        }
        let place = format!("place:{}:%", provider.as_str());
        let pool = format!("pool:{}:%", provider.as_str());
        let pi = match provider {
            Provider::Claude => "pi:anthropic",
            Provider::Codex => "pi:openai-codex",
            Provider::Opencode => "opencodeGo",
            Provider::Antigravity => "",
        };
        self.inner.store.read(move |conn| {
            let mut statement = conn.prepare(
                "SELECT result FROM account_usage WHERE source LIKE ?1 OR source LIKE ?2 OR source = ?3",
            )?;
            let rows = statement.query_map(params![place, pool, pi], |row| row.get::<_, String>(0))?;
            let mut found: Option<UsageReport> = None;
            for row in rows {
                let Some(report) = serde_json::from_str::<UsageReport>(&row?).ok()
                    .filter(|report| report.identity_key.as_ref().is_some_and(|key| identities.contains(key)))
                else { continue };
                if found.as_ref().is_none_or(|current| {
                    (report.retry_at.filter(|at| *at > now), report.fetched_at)
                        > (current.retry_at.filter(|at| *at > now), current.fetched_at)
                }) {
                    found = Some(report);
                }
            }
            Ok(found.map(|mut report| {
                report.identity_key = Some(identity);
                report
            }))
        }).await.map_err(|error| BackendError::from(AccountsError::from(error)))
    }

    pub(super) async fn pi_aliases(
        &self,
        provider: PiUsageProvider,
        identity: &str,
    ) -> Result<Vec<(String, String)>, BackendError> {
        let provider = pi_owner(provider)?;
        Ok(self
            .inner
            .cli
            .pool()
            .records(provider)
            .await?
            .into_iter()
            .filter(|record| record.identity_key == identity)
            .map(|record| (pool_key(provider, &record.id), identity.to_owned()))
            .collect())
    }
}

pub(super) fn pi_identity(
    login: &ObservedLogin,
    records: &[Record],
) -> Result<Option<String>, AccountsError> {
    if let Some(credential) = &login.credential
        && let Some(identity) = usage_identity(credential)?
    {
        return Ok(Some(identity));
    }
    let Some(unnamed) = &login.unnamed else {
        return Ok(None);
    };
    let digest = token_digest(&unnamed.access);
    let known = records.iter().find(|record| {
        record
            .harness_marks
            .iter()
            .any(|mark| mark.place_id == PI && mark.access_sha == digest)
    });
    Ok(Some(known.map_or_else(
        || format!("token:{digest}"),
        |record| record.identity_key.clone(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_kernel::ManualClock;
    use minicode_testkit::http::FakeHttp;

    #[test]
    fn pi_restrictions_and_deadlines_follow_the_account_when_its_source_changes() {
        if !crate::tests::rooted(
            "usage::identity::tests::pi_restrictions_and_deadlines_follow_the_account_when_its_source_changes",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let http = Arc::new(FakeHttp::default());
                for (status, body, headers) in [
                    (200, r#"{"five_hour":{"utilization":10}}"#, Vec::new()),
                    (
                        403,
                        r#"{"error":{"code":"billing_error"}}"#,
                        vec![("Retry-After".into(), "7200".into())],
                    ),
                    (200, r#"{"five_hour":{"utilization":20}}"#, Vec::new()),
                ] {
                    http.script(
                        Method::GET,
                        OAUTH_USAGE_WITHOUT_RESETS_URL,
                        Ok(HttpOutcome::Response {
                            status,
                            body: Bytes::from(body),
                            headers,
                        }),
                    );
                }
                let clock = ManualClock::new(1_000_000);
                let (usage, _, manager, env) =
                    crate::tests::usage_fixture_with(http.clone(), clock.clock()).await;
                let agent = env.home.join(".pi/agent");
                std::fs::create_dir_all(&agent).unwrap();
                let pool = usage.inner.cli.pool();
                let mut accounts = Vec::new();
                for id in ["A", "B"] {
                    let credential = Credential::ClaudeOauth {
                        blob: json!({"claudeAiOauth": {
                            "accessToken": format!("access-{id}"),
                            "refreshToken": format!("refresh-{id}"),
                            "expiresAt": 10_000_000,
                        }})
                        .to_string(),
                        oauth_account: json!({"accountUuid":id,"organizationUuid":"org"})
                            .to_string(),
                    };
                    let mut record = crate::records::new_record(
                        uuid::Uuid::new_v4().to_string(),
                        Provider::Claude,
                        &credential,
                        0,
                    )
                    .unwrap();
                    record.harness_marks.push(crate::records::HarnessMark {
                        place_id: PI.into(),
                        access_sha: token_digest(&format!("access-{id}")),
                        refresh_sha: token_digest(&format!("refresh-{id}")),
                    });
                    pool.save_parked(&record, Some(&credential)).await.unwrap();
                    accounts.push(record);
                }
                let set_pi = |id: &str| {
                    std::fs::write(agent.join("auth.json"), json!({"anthropic": {
                "type":"oauth", "access":format!("access-{id}"), "refresh":format!("refresh-{id}"),
                "expires":10_000_000,
            }}).to_string()).unwrap()
                };
                set_pi("A");
                let pi = UsageSource::Pi {
                    provider: PiUsageProvider::Anthropic,
                };
                let key = source_key(&pi).unwrap();
                let first = usage.read_now(pi.clone(), key.clone()).await.unwrap();
                let blocked = usage.read_now(pi.clone(), key).await.unwrap();
                assert_eq!(blocked.windows, first.windows);
                assert_eq!(
                    blocked.failure.as_ref().unwrap().message,
                    crate::provider_error::Restriction::Billing.message()
                );
                assert_eq!(blocked.retry_at, Some(8_200_000));
                std::fs::remove_file(agent.join("auth.json")).unwrap();
                let parked = UsageSource::Pool {
                    provider: AccountProvider::Claude,
                    account_id: accounts[0].id.clone(),
                };
                let UsageResult::Fetch(cached) = usage.get(parked.clone()).await.unwrap() else {
                    panic!("pool usage missing")
                };
                assert_eq!(cached.usage.failure, blocked.failure);
                assert_eq!(
                    http.requests()
                        .iter()
                        .filter(|request| request.url != crate::http::CLAUDE_PROFILE_URL)
                        .count(),
                    2
                );
                set_pi("B");
                usage.clear_usage_of_moved_logins(Provider::Claude).await;
                let UsageResult::Fetch(other) = usage.get(pi).await.unwrap() else {
                    panic!("pi usage missing")
                };
                assert!(other.usage.failure.is_none());
                assert_eq!(other.usage.windows[0].used_percent, 20.0);
                assert_eq!(other.usage.identity_key.as_deref(), Some("B/org"));
                clock.set_ms(4_600_001);
                usage.get(parked).await.unwrap();
                assert_eq!(
                    http.requests()
                        .iter()
                        .filter(|request| request.url != crate::http::CLAUDE_PROFILE_URL)
                        .count(),
                    3
                );
                usage.stop().await;
                manager.stop().await;
            });
    }
}
