use super::identity::pi_identity;
use super::*;
use minicode_harness::api::accounts::ObservedLogin;

pub(crate) struct PlaceObservation {
    ingress: UsageIngress,
    provider: AccountProvider,
    place: String,
    revision: u64,
    identity: Option<String>,
}

impl UsageIngress {
    pub fn begin_binding(&self, provider: AccountProvider, place: &str) -> u64 {
        let (Some(inner), Ok(provider)) = (self.inner.upgrade(), wire_provider(provider)) else {
            return 0;
        };
        let mut bindings = inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let binding = bindings.entry(place_key(provider, place)).or_default();
        binding.sequence += 1;
        binding.sequence
    }

    pub fn note_binding(
        &self,
        provider: AccountProvider,
        place: &str,
        revision: u64,
        identity: Option<&str>,
    ) {
        let (Some(inner), Ok(provider)) = (self.inner.upgrade(), wire_provider(provider)) else {
            return;
        };
        let mut bindings = inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(binding) = bindings.get_mut(&place_key(provider, place))
            && revision > binding.runtime_revision
            && !binding.changing
        {
            binding.runtime_revision = revision;
            binding.runtime_identity = identity.map(str::to_owned);
        }
    }

    pub(crate) fn observe_place(&self, provider: Provider, place: &str) -> PlaceObservation {
        let provider = provider.into();
        PlaceObservation {
            ingress: self.clone(),
            provider,
            place: place.to_owned(),
            revision: self.begin_binding(provider, place),
            identity: None,
        }
    }
}

impl PlaceObservation {
    pub(crate) fn record(mut self, identity: Option<String>) {
        self.identity = identity;
    }

    pub(crate) fn record_slot(self, login: &ObservedLogin, records: &[Record]) {
        let identity = if self.place == PI {
            pi_identity(login, records)
                .ok()
                .flatten()
                .filter(|_| login.subscription)
        } else if self.provider == AccountProvider::Claude
            && let Some(assigned) = records.iter().find(|record| {
                record.kind == RecordKind::Token && record.token_place_ids.contains(&self.place)
            })
        {
            assigned.token_fingerprint.as_ref().and_then(|digest| {
                let expected = format!("token:{digest}");
                let inner = self.ingress.inner.upgrade()?;
                let bindings = inner
                    .bindings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let binding = bindings.get(&place_key(Provider::Claude, &self.place))?;
                (binding.runtime_identity.as_deref() == Some(&expected)).then_some(expected)
            })
        } else {
            login
                .credential
                .as_ref()
                .and_then(|credential| usage_identity(credential).ok().flatten())
        };
        self.record(identity);
    }
}

impl Drop for PlaceObservation {
    fn drop(&mut self) {
        self.ingress.note_binding(
            self.provider,
            &self.place,
            self.revision,
            self.identity.as_deref(),
        );
    }
}

impl UsageService {
    pub(crate) async fn invalidate_place(&self, provider: Provider, place: &str, changing: bool) {
        self.invalidate_key(place_key(provider, place), changing, !changing)
            .await;
        if place == PI
            && let Some(source) = pi_source(provider)
            && let Ok(key) = source_key(&source)
        {
            self.invalidate_report(key, changing, !changing, false, false)
                .await;
        }
        if provider == Provider::Opencode {
            self.invalidate_key(OPENCODE_GO_KEY.to_owned(), changing, !changing)
                .await;
        }
    }

    pub(super) async fn until_due(
        &self,
        source: &UsageSource,
        key: &str,
        first: bool,
        tried: Option<i64>,
    ) -> Duration {
        let now = self.inner.cli.pool().now();
        let mut stored = self.stored_row(key).await.ok().flatten();
        if let Some((usage, _)) = &stored
            && !self.matches_source(source, usage).await.unwrap_or(false)
        {
            stored = None;
        }
        let retry = stored.as_ref().and_then(|(usage, _)| usage.retry_at);
        let read_at = stored
            .map(|(usage, at)| {
                usage
                    .windows
                    .iter()
                    .filter_map(|window| window.observed_at.or(usage.fetched_at))
                    .min()
                    .unwrap_or(at)
            })
            .max(tried);
        let due = next_read(now, read_at, retry, first);
        Duration::from_millis(u64::try_from(due.saturating_sub(now)).unwrap_or(0))
    }

    pub(super) async fn until_read(
        &self,
        source: &UsageSource,
        key: &str,
        first: bool,
        tried: Option<i64>,
        woken: bool,
    ) -> Duration {
        if !woken {
            return self.until_due(source, key, first, tried).await;
        }
        let now = self.inner.cli.pool().now();
        let mut held_until = None;
        if let Some((usage, _)) = self.stored_row(key).await.ok().flatten()
            && self.matches_source(source, &usage).await.unwrap_or(false)
        {
            held_until = usage.retry_at;
        }
        let held = held_until.map_or(0, |at| at.saturating_sub(now).clamp(0, RETRY_MIN_MS));
        Duration::from_millis(u64::try_from(held).unwrap_or(0))
    }
}

impl UsageIngress {
    pub(crate) async fn reread_failed(&self, provider: Provider) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let prefixes = [place_key(provider, ""), pool_key(provider, "")];
        let pi = pi_source(provider).and_then(|source| source_key(&source).ok());
        let topics = inner.topics.lock().await;
        for (key, published) in topics.iter() {
            let owned = prefixes
                .iter()
                .any(|prefix| key.starts_with(prefix.as_str()))
                || pi.as_deref() == Some(key.as_str());
            let shown = published.sender.borrow().data.to_value();
            let failing = matches!(
                serde_json::from_value::<UsageResult>(shown),
                Ok(UsageResult::Fetch(fetch)) if fetch.usage.failure.is_some()
            );
            if owned && failing {
                published.wake.notify_one();
            }
        }
    }
}
