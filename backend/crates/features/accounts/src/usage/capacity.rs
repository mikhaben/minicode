use super::*;
use crate::rotation::{FRESH_MS, model_groups};
use identity::pi_identity;
use opencode::opencode_go_key;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCapacity {
    pub identity: String,
    pub fetched_at: i64,
}

impl UsageService {
    pub async fn active_capacity(
        &self,
        provider: AccountProvider,
        place: &str,
        model: &str,
    ) -> Option<ActiveCapacity> {
        let owner = wire_provider(provider).ok()?;
        let pool = self.inner.cli.pool();
        if pool
            .journal
            .pending()
            .await
            .ok()?
            .iter()
            .any(|op| op.provider == owner)
        {
            return None;
        }
        let mut changing_keys = vec![place_key(owner, place)];
        if owner == Provider::Opencode {
            changing_keys.push(OPENCODE_GO_KEY.to_owned());
        }
        if place == PI {
            changing_keys.push(pi_usage_key(owner)?.to_owned());
        }
        if self.any_changing(&changing_keys) {
            return None;
        }
        let generations = self.binding_generations(&changing_keys);
        let (identity, storage_keys) = self.active_identity_and_keys(owner, place).await?;
        let now = pool.now();
        let mut candidates = Vec::new();
        for key in &storage_keys {
            if let Some(report) = self.stored(key).await.ok().flatten()
                && report.identity_key.as_deref() == Some(identity.as_str())
            {
                candidates.push(report);
            }
        }
        if let Some(cached) = self.cached_identity(owner, &identity).await.ok().flatten() {
            candidates.push(cached);
        }
        if candidates
            .iter()
            .any(|report| report.retry_at.is_some_and(|at| at > now))
        {
            return None;
        }
        let chosen = candidates
            .into_iter()
            .max_by_key(|report| (report.fetched_at, report.failure.is_some()))?;
        let fetched_at = capacity_fetched_at(&chosen, owner, model, now)?;
        if self.any_changing(&changing_keys)
            || self.binding_generations(&changing_keys) != generations
            || pool
                .journal
                .pending()
                .await
                .ok()?
                .iter()
                .any(|op| op.provider == owner)
        {
            return None;
        }
        let (confirmed_identity, _) = self.active_identity_and_keys(owner, place).await?;
        if confirmed_identity != identity {
            return None;
        }
        Some(ActiveCapacity {
            identity,
            fetched_at,
        })
    }

    fn binding_generations(&self, keys: &[String]) -> Vec<u64> {
        let bindings = self
            .inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        keys.iter()
            .map(|key| bindings.get(key).map_or(0, |binding| binding.generation))
            .collect()
    }

    fn any_changing(&self, keys: &[String]) -> bool {
        let bindings = self
            .inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        keys.iter()
            .any(|key| bindings.get(key).is_some_and(|binding| binding.changing))
    }

    async fn active_identity_and_keys(
        &self,
        owner: Provider,
        place: &str,
    ) -> Option<(String, Vec<String>)> {
        let pool = self.inner.cli.pool();
        if owner == Provider::Opencode {
            if place != NATIVE_PLACE {
                return None;
            }
            let key = opencode_go_key(pool).await.ok()??;
            return Some((
                format!("token:{}", token_digest(&key)),
                vec![OPENCODE_GO_KEY.to_owned(), place_key(owner, place)],
            ));
        }
        if place == PI {
            let pi_key = pi_usage_key(owner)?;
            let records = pool.records(owner).await.ok()?;
            let held = slot(&pool.env, owner, PI, &records).ok()?;
            let login = held.observe(None).await.ok()?;
            if !login.subscription {
                return None;
            }
            let identity = pi_identity(&login, &records).ok()??;
            return Some((identity, vec![pi_key.to_owned()]));
        }
        let credential = place_login(pool, owner, place).await.ok()??;
        let identity = usage_identity(&credential).ok()??;
        Some((identity, vec![place_key(owner, place)]))
    }
}

fn pi_usage_key(owner: Provider) -> Option<&'static str> {
    match owner {
        Provider::Claude => Some("pi:anthropic"),
        Provider::Codex => Some("pi:openai-codex"),
        Provider::Opencode | Provider::Antigravity => None,
    }
}

fn is_quota_window(window: &LimitWindow) -> bool {
    matches!(
        window.kind,
        LimitWindowKind::Session
            | LimitWindowKind::Weekly
            | LimitWindowKind::Monthly
            | LimitWindowKind::ModelWeekly
    )
}

fn valid_window(window: &LimitWindow, fetched_at: i64, now: i64) -> bool {
    if window.window_minutes == 0
        || !window.used_percent.is_finite()
        || !(0.0..100.0).contains(&window.used_percent)
    {
        return false;
    }
    let observed = window.observed_at.unwrap_or(fetched_at);
    observed <= now
        && now.saturating_sub(observed) <= FRESH_MS
        && window.resets_at.is_none_or(|at| at > now)
}

fn antigravity_model_kind(model: &str) -> (bool, bool) {
    let native = model.rsplit_once(':').map_or(model, |(_, id)| id);
    let mut is_gemini = false;
    let mut is_argon = false;
    for word in native
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if word.eq_ignore_ascii_case("gemini") {
            is_gemini = true;
        } else if word.eq_ignore_ascii_case("argon") {
            is_argon = true;
        }
    }
    (is_gemini, is_argon)
}

pub(crate) fn capacity_fetched_at(
    report: &UsageReport,
    owner: Provider,
    model: &str,
    now: i64,
) -> Option<i64> {
    if report.failure.is_some() || report.retry_at.is_some_and(|at| at > now) {
        return None;
    }
    let fetched_at = report.fetched_at?;
    if fetched_at > now || now.saturating_sub(fetched_at) > FRESH_MS {
        return None;
    }
    let groups = model_groups(&[model.to_owned()], report);
    if owner == Provider::Antigravity {
        let (is_gemini, is_argon) = antigravity_model_kind(model);
        let named: Vec<&LimitWindow> = match &groups {
            Some(groups) => report
                .windows
                .iter()
                .filter(|window| {
                    is_quota_window(window)
                        && window
                            .model
                            .as_ref()
                            .is_some_and(|group| groups.contains(group))
                })
                .collect(),
            None => Vec::new(),
        };
        let common_gemini: Vec<&LimitWindow> = if is_gemini {
            report
                .windows
                .iter()
                .filter(|window| {
                    window.model.is_none()
                        && matches!(
                            window.kind,
                            LimitWindowKind::Session
                                | LimitWindowKind::Weekly
                                | LimitWindowKind::Monthly
                        )
                })
                .collect()
        } else {
            Vec::new()
        };
        let matched: Vec<&LimitWindow> = if is_argon {
            if named.is_empty() {
                return None;
            }
            named.into_iter().chain(common_gemini).collect()
        } else if is_gemini {
            named.into_iter().chain(common_gemini).collect()
        } else {
            named
        };
        if matched.is_empty() || !matched.iter().all(|w| valid_window(w, fetched_at, now)) {
            return None;
        }
        return matched
            .iter()
            .map(|window| window.observed_at.unwrap_or(fetched_at).min(fetched_at))
            .min();
    }
    let shared: Vec<&LimitWindow> = report
        .windows
        .iter()
        .filter(|window| {
            window.model.is_none()
                && matches!(
                    window.kind,
                    LimitWindowKind::Session | LimitWindowKind::Weekly | LimitWindowKind::Monthly
                )
        })
        .collect();
    if shared.is_empty() || !shared.iter().all(|w| valid_window(w, fetched_at, now)) {
        return None;
    }
    let mut earliest = shared
        .iter()
        .map(|window| window.observed_at.unwrap_or(fetched_at).min(fetched_at))
        .min()?;
    if let Some(groups) = groups {
        for window in report.windows.iter().filter(|window| {
            is_quota_window(window)
                && window
                    .model
                    .as_ref()
                    .is_some_and(|group| groups.contains(group))
        }) {
            if !valid_window(window, fetched_at, now) {
                return None;
            }
            earliest = earliest.min(window.observed_at.unwrap_or(fetched_at).min(fetched_at));
        }
    }
    Some(earliest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(
        kind: LimitWindowKind,
        model: Option<&str>,
        used_percent: f64,
        resets_at: Option<i64>,
        observed_at: Option<i64>,
    ) -> LimitWindow {
        LimitWindow {
            kind,
            model: model.map(str::to_owned),
            label: "Window".into(),
            used_percent,
            window_minutes: 300,
            resets_at,
            observed_at,
        }
    }

    fn fresh_report(windows: Vec<LimitWindow>, fetched_at: i64) -> UsageReport {
        UsageReport {
            windows,
            resets: Vec::new(),
            failure: None,
            fetched_at: Some(fetched_at),
            retry_at: None,
            identity_key: Some("acct-1".into()),
        }
    }

    #[test]
    fn capacity_requires_fresh_unexpired_headroom_and_no_failure() {
        let now = 1_000_000;
        let healthy = fresh_report(
            vec![window(
                LimitWindowKind::Session,
                None,
                0.0,
                Some(now + 60_000),
                Some(now - 1_000),
            )],
            now - 1_000,
        );
        assert_eq!(
            capacity_fetched_at(&healthy, Provider::Claude, "claude:sonnet-5", now),
            Some(now - 1_000)
        );

        let exhausted = fresh_report(
            vec![window(
                LimitWindowKind::Session,
                None,
                100.0,
                Some(now + 60_000),
                Some(now - 1_000),
            )],
            now - 1_000,
        );
        assert_eq!(
            capacity_fetched_at(&exhausted, Provider::Claude, "claude:sonnet-5", now),
            None
        );

        let stale = fresh_report(
            vec![window(
                LimitWindowKind::Session,
                None,
                0.0,
                Some(now + 60_000),
                Some(now - FRESH_MS - 1),
            )],
            now - FRESH_MS - 1,
        );
        assert_eq!(
            capacity_fetched_at(&stale, Provider::Claude, "claude:sonnet-5", now),
            None
        );

        let expired = fresh_report(
            vec![window(
                LimitWindowKind::Session,
                None,
                0.0,
                Some(now),
                Some(now - 1_000),
            )],
            now - 1_000,
        );
        assert_eq!(
            capacity_fetched_at(&expired, Provider::Claude, "claude:sonnet-5", now),
            None
        );

        let mut failed = healthy.clone();
        failed.failure = Some(UsageFailure {
            reason: UsageFailureReason::CliFailed,
            message: "failed".into(),
        });
        assert_eq!(
            capacity_fetched_at(&failed, Provider::Claude, "claude:sonnet-5", now),
            None
        );

        let mut retrying = healthy;
        retrying.retry_at = Some(now + 5_000);
        assert_eq!(
            capacity_fetched_at(&retrying, Provider::Claude, "claude:sonnet-5", now),
            None
        );
    }

    #[test]
    fn model_scoped_windows_gate_matching_models_and_antigravity_groups() {
        let now = 1_000_000;
        let claude_opus_spent = fresh_report(
            vec![
                window(
                    LimitWindowKind::Session,
                    None,
                    0.0,
                    Some(now + 60_000),
                    Some(now - 1_000),
                ),
                window(
                    LimitWindowKind::ModelWeekly,
                    Some("Opus"),
                    100.0,
                    Some(now + 60_000),
                    Some(now - 1_000),
                ),
            ],
            now - 1_000,
        );
        assert_eq!(
            capacity_fetched_at(&claude_opus_spent, Provider::Claude, "claude:opus-4-6", now),
            None
        );
        assert_eq!(
            capacity_fetched_at(&claude_opus_spent, Provider::Claude, "claude:sonnet-5", now),
            Some(now - 1_000)
        );

        let antigravity = fresh_report(
            vec![
                window(
                    LimitWindowKind::Weekly,
                    Some("Gemini 3 Pro"),
                    10.0,
                    None,
                    Some(now - 2_000),
                ),
                window(
                    LimitWindowKind::Weekly,
                    Some("Claude"),
                    100.0,
                    Some(now + 60_000),
                    Some(now - 1_000),
                ),
            ],
            now - 1_000,
        );
        assert_eq!(
            capacity_fetched_at(
                &antigravity,
                Provider::Antigravity,
                "antigravity:gemini-3-pro",
                now
            ),
            Some(now - 2_000)
        );
        assert_eq!(
            capacity_fetched_at(
                &antigravity,
                Provider::Antigravity,
                "antigravity:claude-sonnet",
                now
            ),
            None
        );
        assert_eq!(
            capacity_fetched_at(
                &antigravity,
                Provider::Antigravity,
                "antigravity:unknown-model",
                now
            ),
            None
        );
    }

    #[test]
    fn merged_older_window_caps_effective_observation_time() {
        let now = 1_000_000;
        let merged = fresh_report(
            vec![
                window(
                    LimitWindowKind::Session,
                    None,
                    0.0,
                    Some(now + 60_000),
                    Some(now - 500),
                ),
                window(
                    LimitWindowKind::Weekly,
                    None,
                    20.0,
                    Some(now + 60_000),
                    Some(now - 30_000),
                ),
            ],
            now - 500,
        );
        assert_eq!(
            capacity_fetched_at(&merged, Provider::Claude, "claude:sonnet-5", now),
            Some(now - 30_000)
        );
    }

    #[test]
    fn antigravity_parser_shaped_gemini_windows_recover_only_eligible_gemini_models() {
        let now = 1_800_000_000_000;
        let reset = "2035-01-01T00:00:00Z";
        let envelope = |groups: serde_json::Value| {
            serde_json::json!({
                "status": "SUCCESS",
                "num_turns": 0,
                "command": {"name": "usage", "data": {"groups": groups}}
            })
        };
        let mut gemini_ok_argon_spent = super::antigravity::antigravity_meters(&envelope(
            serde_json::json!([
                {"name": "Gemini", "buckets": [
                    {"id": "gemini-5h", "name": "5-hour", "window": "5h", "remaining_fraction": 1.0, "reset_time": reset},
                    {"id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.9}
                ]},
                {"displayName": "Gemini 4 Argon", "buckets": [
                    {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 0.0, "disabled": false}
                ]}
            ]),
        ))
        .expect("parser meters");
        for window in &mut gemini_ok_argon_spent.windows {
            window.observed_at = Some(now - 1_000);
        }
        let report = fresh_report(gemini_ok_argon_spent.windows, now - 1_000);
        assert_eq!(
            capacity_fetched_at(
                &report,
                Provider::Antigravity,
                "antigravity:gemini-3.5-pro",
                now
            ),
            Some(now - 1_000)
        );
        assert_eq!(
            capacity_fetched_at(
                &report,
                Provider::Antigravity,
                "antigravity:gemini-4-neon",
                now
            ),
            Some(now - 1_000)
        );
        assert_eq!(
            capacity_fetched_at(
                &report,
                Provider::Antigravity,
                "antigravity:gemini-4-argon",
                now
            ),
            None
        );
        assert_eq!(
            capacity_fetched_at(
                &report,
                Provider::Antigravity,
                "antigravity:claude-sonnet-4-5",
                now
            ),
            None
        );
        assert_eq!(
            capacity_fetched_at(
                &report,
                Provider::Antigravity,
                "antigravity:gpt-oss-120b",
                now
            ),
            None
        );

        let mut argon_missing = super::antigravity::antigravity_meters(&envelope(
            serde_json::json!([
                {"name": "Gemini", "buckets": [
                    {"id": "gemini-5h", "name": "5-hour", "window": "5h", "remaining_fraction": 1.0, "reset_time": reset},
                    {"id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.8}
                ]},
                {"displayName": "Gemini 4 Argon", "buckets": [
                    {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 1.0, "disabled": true}
                ]}
            ]),
        ))
        .expect("parser meters");
        for window in &mut argon_missing.windows {
            window.observed_at = Some(now - 1_000);
        }
        let argon_missing_report = fresh_report(argon_missing.windows, now - 1_000);
        assert_eq!(
            capacity_fetched_at(
                &argon_missing_report,
                Provider::Antigravity,
                "antigravity:gemini-4-argon",
                now
            ),
            None
        );

        let mut both_healthy = super::antigravity::antigravity_meters(&envelope(
            serde_json::json!([
                {"name": "Gemini", "buckets": [
                    {"id": "gemini-5h", "name": "5-hour", "window": "5h", "remaining_fraction": 0.5, "reset_time": reset},
                    {"id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.7}
                ]},
                {"displayName": "Gemini 4 Argon", "buckets": [
                    {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 0.6, "disabled": false}
                ]}
            ]),
        ))
        .expect("parser meters");
        for window in &mut both_healthy.windows {
            window.observed_at = Some(now - 1_000);
        }
        let both_healthy_report = fresh_report(both_healthy.windows, now - 1_000);
        assert_eq!(
            capacity_fetched_at(
                &both_healthy_report,
                Provider::Antigravity,
                "antigravity:gemini-4-argon",
                now
            ),
            Some(now - 1_000)
        );

        let mut gemini_spent_argon_ok = super::antigravity::antigravity_meters(&envelope(
            serde_json::json!([
                {"name": "Gemini", "buckets": [
                    {"id": "gemini-5h", "name": "5-hour", "window": "5h", "remaining_fraction": 0.0, "reset_time": reset}
                ]},
                {"displayName": "Gemini 4 Argon", "buckets": [
                    {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 0.6, "disabled": false}
                ]}
            ]),
        ))
        .expect("parser meters");
        for window in &mut gemini_spent_argon_ok.windows {
            window.observed_at = Some(now - 1_000);
        }
        let spent_report = fresh_report(gemini_spent_argon_ok.windows, now - 1_000);
        assert_eq!(
            capacity_fetched_at(
                &spent_report,
                Provider::Antigravity,
                "antigravity:gemini-3.5-pro",
                now
            ),
            None
        );
        assert_eq!(
            capacity_fetched_at(
                &spent_report,
                Provider::Antigravity,
                "antigravity:gemini-4-argon",
                now
            ),
            None
        );

        let mut stale_report = report.clone();
        stale_report.fetched_at = Some(now - FRESH_MS - 1);
        assert_eq!(
            capacity_fetched_at(
                &stale_report,
                Provider::Antigravity,
                "antigravity:gemini-3.5-pro",
                now
            ),
            None
        );
    }
}
