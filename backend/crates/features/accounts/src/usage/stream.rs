use std::sync::{Arc, Weak};

use minicode_harness::api::UsageIdentity;

use super::*;

#[derive(Clone)]
pub struct UsageIngress {
    pub(super) inner: Weak<Inner>,
}

pub struct UsageStream {
    ingress: UsageIngress,
    provider: AccountProvider,
    sender: watch::Sender<Vec<LimitWindow>>,
}

impl UsageService {
    pub fn ingress(&self) -> UsageIngress {
        UsageIngress {
            inner: Arc::downgrade(&self.inner),
        }
    }

    pub(super) async fn observe_stream(
        &self,
        identity: &UsageIdentity,
        windows: Vec<LimitWindow>,
    ) -> Result<(), BackendError> {
        let _guard = self.inner.lock.lock().await;
        let source = UsageSource::Place {
            provider: identity.provider,
            place_id: identity.place.clone(),
        };
        let key = source_key(&source)?;
        let mut reading = report(
            Meters {
                windows,
                resets: Vec::new(),
            },
            None,
        );
        reading.identity_key = Some(identity.identity.clone());
        if identity.generation != self.generation(&key)
            || !self.matches_source(&source, &reading).await?
        {
            return Ok(());
        }
        let targets = self
            .place_aliases(identity.provider, &identity.place, &identity.identity)
            .await?;
        let mut stored = Vec::with_capacity(targets.len());
        for (key, identity_key) in &targets {
            let previous = self
                .stored(key)
                .await
                .map_err(AccountsError::from)?
                .filter(|previous| previous.identity_key.as_ref() == Some(identity_key));
            if let Some(previous) = &previous {
                merge_windows(
                    &mut reading.windows,
                    &previous.windows,
                    previous.fetched_at,
                    None,
                );
            }
            stored.push(previous);
        }
        let mut topics = self.inner.topics.lock().await;
        for ((key, identity_key), previous) in targets.into_iter().zip(stored) {
            let mut next = reading.clone();
            next.identity_key = Some(identity_key);
            if let Some(previous) = previous {
                next.resets = previous.resets;
                next.retry_at = previous.retry_at;
                next.fetched_at = previous.fetched_at;
                next.failure = previous.failure;
            }
            self.save(&key, &next).await.map_err(AccountsError::from)?;
            if let Some(topic) = topics.get_mut(&key) {
                topic.revision += 1;
                topic.sender.send_replace(TopicItem {
                    data: serde_json::to_value(wire(next))
                        .map_err(|error| BackendError::new(ErrorCode::Internal, error.to_string()))?
                        .into(),
                    cursor: topic.revision.to_string(),
                });
            }
        }
        self.inner.changes.publish(());
        Ok(())
    }

    pub(super) async fn place_aliases(
        &self,
        provider: AccountProvider,
        place: &str,
        identity: &str,
    ) -> Result<Vec<(String, String)>, BackendError> {
        let provider = wire_provider(provider)?;
        let pool = self.inner.cli.pool();
        let credential = if provider == Provider::Claude {
            token_for_place(pool, place).await?.map(bare_token)
        } else {
            None
        };
        let credential = match credential {
            Some(credential) => Some(credential),
            None => pool.slot(provider, place).await?.read().await?,
        };
        let mut targets = vec![(place_key(provider, place), identity.to_owned())];
        if let Some(credential) = credential {
            for record in pool.records(provider).await? {
                if super::super::records::matches(&record, &credential)? {
                    targets.push((pool_key(provider, &record.id), record.identity_key));
                }
            }
        }
        Ok(targets)
    }
}

impl UsageIngress {
    pub fn generation(&self, provider: AccountProvider, place: &str) -> u64 {
        self.inner
            .upgrade()
            .and_then(|inner| {
                wire_provider(provider)
                    .ok()
                    .map(|provider| UsageService { inner }.generation(&place_key(provider, place)))
            })
            .unwrap_or_default()
    }

    pub fn bind(&self, identity: UsageIdentity) -> UsageStream {
        let (sender, mut receiver) = watch::channel(Vec::new());
        if let Some(inner) = self.inner.upgrade() {
            let service = UsageService {
                inner: Arc::clone(&inner),
            };
            let bound = identity.clone();
            let task = tokio::spawn(async move {
                let mut delivered: Vec<LimitWindow> = Vec::new();
                loop {
                    tokio::select! {
                        biased;
                        () = service.inner.stop.cancelled() => return,
                        changed = receiver.changed() => if changed.is_err() { return; },
                    }
                    let latest = receiver.borrow_and_update().clone();
                    let windows = latest
                        .iter()
                        .filter(|window| !delivered.contains(window))
                        .cloned()
                        .collect();
                    delivered = latest;
                    tokio::select! {
                        () = service.inner.stop.cancelled() => return,
                        result = service.observe_stream(&bound, windows) => {
                            if let Err(error) = result {
                                tracing::debug!(subsystem = "accounts", event = "accounts.usage_refresh", error_kind = %error.cause(), outcome = "error", "stream usage was not stored: {error}");
                            }
                        }
                    }
                }
            });
            let mut tasks = inner
                .refreshers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            tasks.retain(|task| !task.is_finished());
            tasks.push(task);
        }
        UsageStream {
            ingress: self.clone(),
            provider: identity.provider,
            sender,
        }
    }
}

impl UsageStream {
    pub fn observe(&self, value: &Value) {
        let Some(inner) = self.ingress.inner.upgrade() else {
            return;
        };
        let now = inner.cli.pool().now();
        let mut windows = match self.provider {
            AccountProvider::Codex => meters::codex_cli(value).windows,
            AccountProvider::Claude => claude_windows(value, now),
            _ => Vec::new(),
        };
        if windows.is_empty() {
            return;
        }
        for window in &mut windows {
            window.observed_at = Some(now);
        }
        self.sender.send_modify(|previous| {
            merge_windows(&mut windows, previous, None, None);
            *previous = windows;
        });
    }
}

fn claude_windows(value: &Value, now: i64) -> Vec<LimitWindow> {
    let Some(info) = value.get("rate_limit_info") else {
        return Vec::new();
    };
    let Some(used) = info
        .get("utilization")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
    else {
        return Vec::new();
    };
    let Some(kind) = info.get("rateLimitType").and_then(Value::as_str) else {
        return Vec::new();
    };
    if !matches!(kind, "five_hour" | "seven_day") && !kind.starts_with("seven_day_") {
        return Vec::new();
    }
    meters::claude(
        &json!({kind: {"utilization": used * 100.0, "resets_at": info.get("resetsAt")}})
            .to_string(),
        now,
    )
    .map(|meters| meters.windows)
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_stream_requires_numeric_utilization_and_converts_fractions() {
        let event = |info| json!({"rate_limit_info": info});
        assert!(
            claude_windows(
                &event(json!({"rateLimitType":"five_hour", "status":"allowed"})),
                100
            )
            .is_empty()
        );
        let windows = claude_windows(
            &event(json!({"rateLimitType":"five_hour", "utilization":0.84, "resetsAt":2000})),
            100,
        );
        assert_eq!(windows[0].used_percent, 84.0);
        assert_eq!(windows[0].resets_at, Some(2_000_000));
        let windows = claude_windows(
            &event(json!({"rateLimitType":"seven_day_fable", "utilization":0.1})),
            100,
        );
        assert_eq!(windows[0].model.as_deref(), Some("Fable"));
        assert_eq!(windows[0].used_percent, 10.0);
    }
}
