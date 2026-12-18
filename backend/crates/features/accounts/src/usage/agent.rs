use std::collections::BTreeMap;

use super::*;
use crate::places::place_harness;
use crate::rotation::{FRESH_MS, model_groups};

const SOURCES: [ActiveSource; 6] = [
    ActiveSource {
        provider: Provider::Claude,
        pi: false,
    },
    ActiveSource {
        provider: Provider::Codex,
        pi: false,
    },
    ActiveSource {
        provider: Provider::Antigravity,
        pi: false,
    },
    ActiveSource {
        provider: Provider::Opencode,
        pi: false,
    },
    ActiveSource {
        provider: Provider::Claude,
        pi: true,
    },
    ActiveSource {
        provider: Provider::Codex,
        pi: true,
    },
];

#[derive(Clone, Copy)]
struct ActiveSource {
    provider: Provider,
    pi: bool,
}

impl ActiveSource {
    fn place(self) -> &'static str {
        if self.pi { PI } else { NATIVE_PLACE }
    }

    fn key(self) -> String {
        match (self.pi, self.provider) {
            (true, Provider::Claude) => "pi:anthropic".to_owned(),
            (true, Provider::Codex) => "pi:openai-codex".to_owned(),
            (_, Provider::Opencode) => OPENCODE_GO_KEY.to_owned(),
            _ => place_key(self.provider, self.place()),
        }
    }
}

impl UsageService {
    pub async fn cached_agent_accounts(
        &self,
        provider: Option<&str>,
        include_parked: bool,
        labels: &BTreeMap<String, String>,
    ) -> Result<Value, BackendError> {
        let busy = || BackendError::new(ErrorCode::Busy, "Account usage cache is busy");
        let _held = self.inner.lock.try_lock().ok_or_else(busy)?;
        let pool = self.inner.cli.pool();
        let pending = pool.journal.pending().await.map_err(cache_error)?;
        let now = pool.now();
        let mut accounts = Vec::new();
        for owner in [
            Provider::Claude,
            Provider::Codex,
            Provider::Antigravity,
            Provider::Opencode,
        ] {
            if provider.is_some_and(|filter| filter != owner.as_str()) {
                continue;
            }
            if pending.iter().any(|op| op.provider == owner) {
                continue;
            }
            let records = pool.records(owner).await.map_err(cache_error)?;
            let mut active_reports = Vec::new();
            for source in SOURCES
                .into_iter()
                .filter(|source| source.provider == owner)
            {
                let Some(identity) = self.cached_agent_binding(source, &records) else {
                    continue;
                };
                let report = self.cached_agent_report(source, &identity).await?;
                active_reports.push((source, identity, report));
            }
            let parked_reports = if include_parked {
                self.cached_parked_reports(owner).await?
            } else {
                HashMap::new()
            };
            let active_bindings = SOURCES
                .into_iter()
                .filter(|source| source.provider == owner)
                .filter_map(|source| {
                    self.cached_agent_binding(source, &records)
                        .map(|identity| (source, identity))
                })
                .collect::<Vec<_>>();
            for (source, identity, report) in active_reports {
                if active_bindings.iter().any(|(active, current)| {
                    active.place() == source.place() && *current == identity
                }) {
                    let harness = place_harness(&pool.env.harnesses, owner, source.place());
                    let account = managed_account(source, &records, &identity);
                    accounts.push(active_row(
                        source,
                        harness,
                        account,
                        report.as_ref(),
                        now,
                        labels,
                    ));
                }
            }
            if include_parked {
                for record in records.iter().filter(|record| {
                    record.parked_at.is_some() && record.token_place_ids.is_empty()
                }) {
                    let report =
                        parked_reports
                            .get(&pool_key(owner, &record.id))
                            .filter(|report| {
                                report.identity_key.as_deref() == Some(record.identity_key.as_str())
                            });
                    if active_bindings
                        .iter()
                        .any(|(source, identity)| record_matches(*source, record, identity))
                    {
                        continue;
                    }
                    let mut row = observation(report, now);
                    row["provider"] = json!(owner.as_str());
                    row["harness"] = json!(owner.harness());
                    row["state"] = json!("parked");
                    row["place"] = Value::Null;
                    account_fields(&mut row, Some(record), labels);
                    accounts.push(row);
                }
            }
        }
        Ok(json!({ "accounts": accounts }))
    }

    pub async fn cached_agent_launch(
        &self,
        harness: &dyn Harness,
        model: &str,
        labels: &BTreeMap<String, String>,
    ) -> Option<Value> {
        let source = SOURCES.into_iter().find(|source| {
            harness.rotation_place(model, source.provider.into()) == Some(source.place())
        })?;
        let _held = self.inner.lock.try_lock()?;
        let pool = self.inner.cli.pool();
        if pool
            .journal
            .pending()
            .await
            .ok()?
            .iter()
            .any(|op| op.provider == source.provider)
        {
            return None;
        }
        let records = pool.records(source.provider).await.ok()?;
        let identity = self.cached_agent_binding(source, &records)?;
        let account = managed_account(source, &records, &identity);
        let mut report = self.cached_agent_report(source, &identity).await.ok()?;
        if self.cached_agent_binding(source, &records).as_deref() != Some(&identity) {
            return None;
        }
        if let Some(report) = &mut report {
            let groups = model_groups(&[model.to_owned()], report).unwrap_or_default();
            report.windows.retain(|window| {
                window
                    .model
                    .as_ref()
                    .is_none_or(|group| groups.contains(group))
            });
        }
        let mut hint = observation(report.as_ref(), pool.now());
        hint["binding"] = json!("configured");
        hint["provider"] = json!(source.provider.as_str());
        hint["place"] = json!(source.place());
        account_fields(&mut hint, account, labels);
        compact_window_times(&mut hint);
        Some(hint)
    }

    fn cached_agent_binding(&self, source: ActiveSource, records: &[Record]) -> Option<String> {
        let bindings = self
            .inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = place_key(source.provider, source.place());
        let binding = bindings.get(&key);
        if binding.is_some_and(|binding| binding.changing) {
            return None;
        }
        let observed = binding.and_then(|binding| binding.runtime_identity.as_ref());
        if source.pi || source.provider != Provider::Claude {
            return observed.cloned();
        }
        let assigned = records.iter().filter(|record| {
            record
                .token_place_ids
                .iter()
                .any(|place| place == NATIVE_PLACE)
        });
        if let Some(assigned) = unique(assigned.clone()) {
            let fingerprint = assigned.token_fingerprint.as_ref()?;
            let identity = format!("token:{fingerprint}");
            return observed.filter(|observed| **observed == identity).cloned();
        }
        if assigned.count() != 0 {
            None
        } else {
            observed.cloned()
        }
    }

    async fn cached_parked_reports(
        &self,
        provider: Provider,
    ) -> Result<HashMap<String, UsageReport>, BackendError> {
        let keys = pool_key(provider, "%");
        self.inner
            .store
            .read(move |conn| {
                let mut query =
                    conn.prepare("SELECT source, result FROM account_usage WHERE source LIKE ?1")?;
                let rows = query.query_map([keys], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut reports = HashMap::new();
                for row in rows {
                    let (key, value) = row?;
                    if let Ok(report) = serde_json::from_str(&value) {
                        reports.insert(key, report);
                    }
                }
                Ok(reports)
            })
            .await
            .map_err(cache_error)
    }

    async fn cached_agent_report(
        &self,
        source: ActiveSource,
        identity: &str,
    ) -> Result<Option<UsageReport>, BackendError> {
        Ok(self
            .stored(&source.key())
            .await
            .map_err(cache_error)?
            .filter(|report| report.identity_key.as_deref() == Some(identity)))
    }
}

fn cache_error(_: impl std::fmt::Display) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, "Account usage cache is unavailable")
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn managed_account<'a>(
    source: ActiveSource,
    records: &'a [Record],
    identity: &str,
) -> Option<&'a Record> {
    unique(
        records
            .iter()
            .filter(|record| record_matches(source, record, identity)),
    )
}

fn record_matches(source: ActiveSource, record: &Record, identity: &str) -> bool {
    record.identity_key == identity
        || identity.strip_prefix("token:").is_some_and(|digest| {
            record.token_fingerprint.as_deref() == Some(digest)
                || record
                    .harness_marks
                    .iter()
                    .any(|mark| mark.place_id == source.place() && mark.access_sha == digest)
        })
}

fn active_row(
    source: ActiveSource,
    harness: HarnessId,
    record: Option<&Record>,
    report: Option<&UsageReport>,
    now: i64,
    labels: &BTreeMap<String, String>,
) -> Value {
    let mut row = observation(report, now);
    row["provider"] = json!(source.provider.as_str());
    row["harness"] = json!(harness);
    row["state"] = json!("active");
    row["place"] = json!(source.place());
    account_fields(&mut row, record, labels);
    row
}

fn account_fields(row: &mut Value, record: Option<&Record>, labels: &BTreeMap<String, String>) {
    let id = record
        .map(|record| record.id.as_str())
        .filter(|id| uuid::Uuid::parse_str(id).is_ok());
    row["accountId"] = json!(id);
    row["accountName"] = json!(id.and_then(|id| labels.get(&format!("account:{id}"))));
}

fn utc(ms: i64) -> Option<String> {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|time| time.to_string())
}

fn observation(report: Option<&UsageReport>, now: i64) -> Value {
    let failure = report.and_then(|report| report.failure.as_ref());
    let confirmed_limit = report.is_some_and(|report| report.retry_at.is_none())
        && failure.is_some_and(|failure| {
            matches!(
                failure.reason,
                UsageFailureReason::UsageLimited | UsageFailureReason::CreditsExhausted
            )
        });
    let mut stale = failure.is_some() && !confirmed_limit;
    let fetched_at = report.and_then(|report| report.fetched_at);
    let time_is_stale = |at| at > now || now.saturating_sub(at) > FRESH_MS;
    let windows: Vec<Value> = report
        .into_iter()
        .flat_map(|report| &report.windows)
        .filter_map(|window| {
            if !(0.0..=100.0).contains(&window.used_percent)
                || window.kind == LimitWindowKind::Unknown
            {
                return None;
            }
            let mut row = json!({
                "kind": window.kind,
                "usedPct": window.used_percent,
                "resetsAt": window.resets_at.and_then(utc),
            });
            if let Some(model) = &window.model {
                if model.is_empty()
                    || !model
                        .chars()
                        .all(|c| c.is_alphanumeric() || " ._()+-".contains(c))
                {
                    return None;
                }
                row["model"] = json!(model);
            }
            let observed_at = window.observed_at.or(fetched_at);
            match observed_at.and_then(utc) {
                Some(time) => row["observedAt"] = json!(time),
                None => stale = true,
            }
            stale |= observed_at.is_some_and(time_is_stale)
                || window.resets_at.is_some_and(|at| at <= now);
            Some(row)
        })
        .collect();
    let metadata_time = fetched_at.filter(|_| windows.is_empty() && failure.is_some());
    let state = match (
        windows.is_empty() && !(confirmed_limit && metadata_time.is_some()),
        stale || metadata_time.is_some_and(time_is_stale),
    ) {
        (true, _) => "unknown",
        (false, true) => "stale",
        (false, false) => "observed",
    };
    let mut row = json!({ "usageState": state, "windows": windows });
    if let Some(at) = metadata_time.and_then(utc) {
        row["observedAt"] = json!(at);
    }
    if let Some(failure) = failure
        && failure.reason != UsageFailureReason::Unknown
    {
        row["failureReason"] = json!(failure.reason);
    }
    row
}

fn compact_window_times(hint: &mut Value) {
    let Some(windows) = hint["windows"].as_array_mut() else {
        return;
    };
    let Some(as_of) = windows
        .first()
        .and_then(|row| row.get("observedAt"))
        .cloned()
    else {
        return;
    };
    if windows
        .iter()
        .all(|row| row.get("observedAt") == Some(&as_of))
    {
        for row in windows {
            if let Some(row) = row.as_object_mut() {
                row.remove("observedAt");
            }
        }
        hint["asOf"] = as_of;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::ManagerStatus;
    use crate::oauth::{RefreshDeps, Refresher};
    use crate::reconcile::Reconciler;
    use crate::snapshot::{OpencodeSource, snapshot_locked};
    use minicode_integrations::{antigravity, codex, opencode, pi};

    struct UnreadableGo;

    #[async_trait]
    impl crate::env::OpencodeKeys for UnreadableGo {
        async fn open(&self) -> Result<Box<dyn crate::env::OpencodeKeyStore>, BackendError> {
            Err(BackendError::new(
                ErrorCode::Unavailable,
                "synthetic key store is unreadable",
            ))
        }
    }

    #[test]
    fn a_parked_go_read_does_not_prove_a_cold_daemons_active_key() {
        if !crate::tests::rooted(
            "usage::agent::tests::a_parked_go_read_does_not_prove_a_cold_daemons_active_key",
        ) {
            return;
        }
        crate::tests::runtime().block_on(async {
            let http = Arc::new(minicode_testkit::http::FakeHttp::default());
            let fixture = crate::tests::fixture_on(
                vec![Arc::from(opencode::harness())],
                http.clone(),
                None,
                minicode_kernel::Clock::system(),
            );
            let (usage, lock, manager, _) = crate::tests::usage_fixture_on(fixture).await;
            let pool = usage.inner.cli.pool();
            let assigned = bare_token("synthetic-stale-go-key");
            let mut record = crate::records::new_record(
                uuid::Uuid::new_v4().to_string(),
                Provider::Opencode,
                &assigned,
                pool.now(),
            )
            .unwrap();
            record.token_place_ids.push(NATIVE_PLACE.to_owned());
            pool.save_parked(&record, Some(&assigned)).await.unwrap();
            http.script(
                Method::GET,
                OPENCODE_GO_USAGE_URL,
                Ok(HttpOutcome::Response {
                    status: 200,
                    body: Bytes::from_static(
                        br#"{"usage":{"rolling":{"status":"ok","percent":24,"resetsAt":null}}}"#,
                    ),
                    headers: vec![],
                }),
            );
            let UsageResult::Fetch(reading) = usage.get(UsageSource::OpencodeGo).await.unwrap()
            else {
                panic!("Go reading missing")
            };
            assert_eq!(reading.usage.windows[0].used_percent, 24.0);
            let labels = BTreeMap::new();
            assert_eq!(
                usage
                    .cached_agent_accounts(Some("opencode"), false, &labels)
                    .await
                    .unwrap()["accounts"],
                json!([])
            );
            assert!(
                usage
                    .cached_agent_launch(opencode::harness().as_ref(), "opencode-go/kimi", &labels)
                    .await
                    .is_none()
            );
            assert_eq!(http.requests().len(), 1);
            let ingress = usage.ingress();
            ingress
                .observe_place(Provider::Opencode, NATIVE_PLACE)
                .record(usage_identity(&assigned).unwrap());
            assert_eq!(
                usage
                    .cached_agent_accounts(Some("opencode"), false, &labels)
                    .await
                    .unwrap()["accounts"][0]["accountId"],
                record.id
            );
            let last = Mutex::new(None);
            let guard = lock.lock().await;
            let snapshot = snapshot_locked(
                pool,
                Provider::Opencode,
                ManagerStatus::ManagedElsewhere {
                    namespace: None,
                    pid: None,
                }
                .view(),
                &OpencodeSource {
                    keys: &UnreadableGo,
                    last: &last,
                },
                Some(&ingress),
                &guard,
            )
            .await
            .unwrap();
            assert!(snapshot.places[0].unavailable.is_some());
            assert_eq!(snapshot.accounts[0].place_ids, [NATIVE_PLACE]);
            drop(guard);
            assert_eq!(
                usage
                    .cached_agent_accounts(Some("opencode"), false, &labels)
                    .await
                    .unwrap()["accounts"],
                json!([])
            );
            assert_eq!(http.requests().len(), 1);
            usage.stop().await;
            manager.stop().await;
        });
    }

    #[test]
    fn heartbeat_observes_native_and_pi_without_subscriptions_and_fences_old_reads() {
        if !crate::tests::rooted(
            "usage::agent::tests::heartbeat_observes_native_and_pi_without_subscriptions_and_fences_old_reads",
        ) {
            return;
        }
        crate::tests::runtime().block_on(async {
            let http = Arc::new(minicode_testkit::http::FakeHttp::default());
            let (usage, lock, manager, env) = crate::tests::usage_fixture_with(http.clone(), minicode_kernel::Clock::system()).await;
            let pool = usage.inner.cli.pool();
            let mut status = manager.subscribe();
            tokio::time::timeout(crate::tests::WAIT, status.wait_for(|status| *status == ManagerStatus::Managing)).await.unwrap().unwrap();
            let refresher = Refresher::new(RefreshDeps {
                pool: pool.clone(), lock, manager: manager.clone(),
                reconciler: Reconciler::new(pool.clone()), fence: usage.inner.fence.clone(),
                events: crate::AccountEvents::new(), notices: Arc::new(|_| async {}.boxed()),
            });
            let ingress = usage.ingress();
            refresher.bind_usage(ingress.clone());
            let native = env.home.join(".codex");
            let pi = env.home.join(".pi/agent");
            std::fs::create_dir_all(&native).unwrap();
            std::fs::create_dir_all(&pi).unwrap();
            let Credential::CodexAuth { auth_json } = crate::tests::rotation::login("A") else { unreachable!() };
            std::fs::write(native.join("auth.json"), auth_json).unwrap();
            std::fs::write(pi.join("auth.json"), r#"{"openai-codex":{"type":"oauth","access":"synthetic-pi","refresh":"synthetic-refresh","accountId":"P","expires":4102444800000}}"#).unwrap();
            let labels = BTreeMap::new();
            assert_eq!(usage.cached_agent_accounts(Some("codex"), false, &labels).await.unwrap()["accounts"], json!([]));
            refresher.heartbeat_step(Provider::Codex).await;
            let active = usage.cached_agent_accounts(Some("codex"), false, &labels).await.unwrap();
            let [native_row, pi_row] = active["accounts"].as_array().unwrap().as_slice() else { panic!("{active}") };
            assert_eq!(native_row["place"], NATIVE_PLACE);
            assert_eq!(pi_row["place"], PI);

            let late_native = ingress.observe_place(Provider::Codex, NATIVE_PLACE);
            let late_pi = ingress.observe_place(Provider::Codex, PI);
            std::fs::remove_file(native.join("auth.json")).unwrap();
            std::fs::write(pi.join("models.json"), r#"{"providers":{"openai-codex":{"baseUrl":"https://custom.invalid"}}}"#).unwrap();
            refresher.heartbeat_step(Provider::Codex).await;
            late_native.record(Some("A".into()));
            late_pi.record(Some("P".into()));
            assert_eq!(usage.cached_agent_accounts(Some("codex"), false, &labels).await.unwrap()["accounts"], json!([]));
            let failing = ingress.observe_place(Provider::Codex, NATIVE_PLACE);
            let Credential::CodexAuth { auth_json } = crate::tests::rotation::login("B") else { unreachable!() };
            std::fs::write(native.join("auth.json"), auth_json).unwrap();
            refresher.heartbeat_step(Provider::Codex).await;
            drop(failing);
            assert_eq!(usage.cached_agent_accounts(Some("codex"), false, &labels).await.unwrap()["accounts"][0]["place"], NATIVE_PLACE);
            let before_move = ingress.observe_place(Provider::Codex, NATIVE_PLACE);
            usage.invalidate_place(Provider::Codex, NATIVE_PLACE, true).await;
            usage.invalidate_place(Provider::Codex, NATIVE_PLACE, false).await;
            before_move.record(Some("B".into()));
            assert_eq!(usage.cached_agent_accounts(Some("codex"), false, &labels).await.unwrap()["accounts"], json!([]));
            assert!(http.requests().is_empty());
            usage.stop().await;
            manager.stop().await;
        });
    }

    #[test]
    fn a_fresh_provider_restriction_is_an_observation_and_keeps_its_time() {
        let now = 1_767_225_600_000;
        let mut reading = report(
            Meters::default(),
            Some(UsageFailure {
                reason: UsageFailureReason::UsageLimited,
                message: "private provider detail".to_owned(),
            }),
        );
        reading.fetched_at = Some(now);
        reading.windows.push(LimitWindow {
            observed_at: Some(now),
            kind: LimitWindowKind::Session,
            model: None,
            label: "Short".to_owned(),
            used_percent: 70.0,
            window_minutes: 300,
            resets_at: None,
        });
        assert_eq!(observation(Some(&reading), now)["usageState"], "observed");
        assert_eq!(
            observation(Some(&reading), now + FRESH_MS + 1)["usageState"],
            "stale"
        );
        reading.retry_at = Some(now + RETRY_MIN_MS);
        assert_eq!(observation(Some(&reading), now)["usageState"], "stale");
        reading.retry_at = None;
        reading.windows.clear();
        reading.failure.as_mut().unwrap().reason = UsageFailureReason::CreditsExhausted;
        let metadata = observation(Some(&reading), now);
        assert_eq!(metadata["usageState"], "observed");
        assert_eq!(metadata["observedAt"], "2026-01-01T00:00:00Z");
    }

    #[test]
    fn selected_harness_and_model_choose_only_their_own_cached_usage() {
        if !crate::tests::rooted(
            "usage::agent::tests::selected_harness_and_model_choose_only_their_own_cached_usage",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let http = Arc::new(minicode_testkit::http::FakeHttp::default());
                let (usage, _, manager, _) = crate::tests::usage_fixture_with(
                    http.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let pool = usage.inner.cli.pool();
                let now = pool.now();
                let assigned = bare_token("synthetic-go-account");
                let mut record = crate::records::new_record(
                    uuid::Uuid::new_v4().to_string(),
                    Provider::Opencode,
                    &assigned,
                    now,
                )
                .unwrap();
                record.token_place_ids.push(NATIVE_PLACE.to_owned());
                pool.store.save(&record).await.unwrap();
                let go_identity = usage_identity(&assigned).unwrap().unwrap();

                for (provider, source, who, read) in [
                    (
                        Some(AccountProvider::Codex),
                        "place:codex:default",
                        "native-codex",
                        10.0,
                    ),
                    (
                        Some(AccountProvider::Antigravity),
                        "place:antigravity:default",
                        "native-google",
                        20.0,
                    ),
                    (None, "pi:openai-codex", "pi-codex", 30.0),
                    (None, "pi:anthropic", "pi-claude", 40.0),
                    (None, "opencodeGo", go_identity.as_str(), 50.0),
                ] {
                    let (owner, place) = match (provider, source) {
                        (Some(provider), _) => (wire_provider(provider).unwrap(), NATIVE_PLACE),
                        (_, "pi:openai-codex") => (Provider::Codex, PI),
                        (_, "pi:anthropic") => (Provider::Claude, PI),
                        _ => (Provider::Opencode, NATIVE_PLACE),
                    };
                    usage
                        .ingress()
                        .observe_place(owner, place)
                        .record(Some(who.to_owned()));
                    let window = |kind, percent| LimitWindow {
                        kind,
                        observed_at: Some(now),
                        model: None,
                        label: "Cached quota".into(),
                        used_percent: percent,
                        window_minutes: 300,
                        resets_at: None,
                    };
                    usage
                        .save(
                            source,
                            &UsageReport {
                                windows: vec![
                                    window(LimitWindowKind::Session, read),
                                    window(LimitWindowKind::Weekly, read + 1.0),
                                ],
                                resets: vec![],
                                failure: None,
                                fetched_at: Some(now),
                                retry_at: None,
                                identity_key: Some(who.to_owned()),
                            },
                        )
                        .await
                        .unwrap();
                }
                let labels = BTreeMap::new();
                for (harness, model, provider, place, percent) in [
                    (
                        codex::harness(),
                        "codex:gpt-5.6-sol",
                        "codex",
                        "default",
                        10.0,
                    ),
                    (
                        antigravity::harness(),
                        "gemini-3.5-flash",
                        "antigravity",
                        "default",
                        20.0,
                    ),
                    (
                        pi::harness(),
                        "pi:openai-codex/gpt-6-luna",
                        "codex",
                        "@pi",
                        30.0,
                    ),
                    (
                        pi::harness(),
                        "anthropic/claude-sonnet-5",
                        "claude",
                        "@pi",
                        40.0,
                    ),
                    (
                        opencode::harness(),
                        "opencode-go/kimi",
                        "opencode",
                        "default",
                        50.0,
                    ),
                ] {
                    let launch = usage
                        .cached_agent_launch(harness.as_ref(), model, &labels)
                        .await
                        .unwrap();
                    assert_eq!(launch["provider"], provider);
                    assert_eq!(launch["place"], place);
                    assert_eq!(launch["usageState"], "observed");
                    assert_eq!(launch["windows"][0]["usedPct"], percent);
                    assert_eq!(launch["asOf"], utc(now).unwrap());
                    assert!(launch["windows"][0].get("observedAt").is_none());
                }
                let other = usage
                    .cached_agent_launch(
                        opencode::harness().as_ref(),
                        "opencode:openrouter/kimi",
                        &labels,
                    )
                    .await;
                assert!(other.is_none());
                let codex = usage
                    .cached_agent_accounts(Some("codex"), false, &labels)
                    .await
                    .unwrap();
                let [native, pi] = codex["accounts"].as_array().unwrap().as_slice() else {
                    panic!("{codex}")
                };
                assert_eq!(native["harness"], "codex");
                assert_eq!(pi["harness"], "pi");
                assert_eq!(pi["provider"], "codex");
                assert_eq!(pi["accountId"], Value::Null);
                assert_eq!(pi["accountName"], Value::Null);
                assert!(http.requests().is_empty());
                usage.stop().await;
                manager.stop().await;
            });
    }
}
