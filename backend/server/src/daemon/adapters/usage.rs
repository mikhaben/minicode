use std::collections::BTreeMap;
use std::sync::Arc;

use futures::future::BoxFuture;
use serde_json::{Value, json};

use minicode_accounts::usage::UsageService;
use minicode_agents::AgentAccountUsage;
use minicode_kernel::error::BackendError;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::AgentModel;
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_runtime::settings::SettingsService;
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::ports::{ActiveCapacity, UsageResets};

pub(crate) struct CachedAgentUsage {
    pub(crate) usage: UsageService,
    pub(crate) settings: SettingsService,
    pub(crate) launcher: Arc<dyn SessionLauncher>,
}

impl CachedAgentUsage {
    async fn labels(&self) -> BTreeMap<String, String> {
        match self.settings.values(vec![SettingKey::AccountsLabels]).await {
            Ok(mut values) => match values.pop() {
                Some(SettingChange::AccountsLabels(labels)) => labels,
                _ => BTreeMap::new(),
            },
            Err(_) => BTreeMap::new(),
        }
    }
}

impl AgentAccountUsage for CachedAgentUsage {
    fn list<'a>(
        &'a self,
        provider: Option<&'a str>,
        include_parked: bool,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        Box::pin(async move {
            self.usage
                .cached_agent_accounts(provider, include_parked, &self.labels().await)
                .await
        })
    }

    fn launch<'a>(&'a self, model: &'a AgentModel) -> BoxFuture<'a, Value> {
        Box::pin(async move {
            if let Some(harness) = self.launcher.harness(model.harness)
                && let Some(hint) = self
                    .usage
                    .cached_agent_launch(
                        harness.as_ref(),
                        model.native_id.as_deref().unwrap_or(&model.id),
                        &self.labels().await,
                    )
                    .await
            {
                return hint;
            }
            json!({"binding":"unknown", "usageState":"unknown", "windows":[]})
        })
    }
}

pub(crate) struct AccountUsageResets {
    pub(crate) usage: UsageService,
    pub(crate) accounts: minicode_accounts::AccountEvents,
}

pub(crate) struct AccountUsageObservations(pub(crate) minicode_accounts::usage::UsageIngress);

impl minicode_harness::api::AccountUsage for AccountUsageObservations {
    fn generation(&self, provider: AccountProvider, place: &str) -> u64 {
        self.0.generation(provider, place)
    }

    fn begin_binding(&self, provider: AccountProvider, place: &str) -> u64 {
        self.0.begin_binding(provider, place)
    }

    fn note_binding(
        &self,
        provider: AccountProvider,
        place: &str,
        revision: u64,
        identity: Option<&str>,
    ) {
        self.0.note_binding(provider, place, revision, identity);
    }

    fn bind(
        &self,
        identity: minicode_harness::api::UsageIdentity,
    ) -> std::sync::Arc<dyn minicode_harness::api::UsageObserver> {
        std::sync::Arc::new(Stream(self.0.bind(identity)))
    }
}

struct Stream(minicode_accounts::usage::UsageStream);

impl minicode_harness::api::UsageObserver for Stream {
    fn observe(&self, value: &serde_json::Value) {
        self.0.observe(value);
    }
}

impl UsageResets for AccountUsageResets {
    fn exhausted_reset(
        &self,
        provider: AccountProvider,
        place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        Box::pin(self.usage.exhausted_reset(provider, place))
    }

    fn active_capacity(
        &self,
        provider: AccountProvider,
        place: String,
        model: String,
    ) -> BoxFuture<'_, Option<ActiveCapacity>> {
        Box::pin(async move {
            self.usage
                .active_capacity(provider, &place, &model)
                .await
                .map(|capacity| ActiveCapacity {
                    identity: capacity.identity,
                    fetched_at: capacity.fetched_at,
                })
        })
    }

    fn recovery_changes(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        let (tx, rx) = tokio::sync::watch::channel(());
        let mut usage = self.usage.ticks();
        let mut accounts = self.accounts.ticks();
        tokio::spawn(async move {
            loop {
                let changed = tokio::select! {
                    () = tx.closed() => return,
                    result = usage.changed() => result.is_ok(),
                    result = accounts.changed() => result.is_ok(),
                };
                if !changed {
                    return;
                }
                tx.send_replace(());
            }
        });
        Some(rx)
    }
}
