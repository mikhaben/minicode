use std::sync::Arc;

use minicode_protocol::accounts::AccountProvider;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageIdentity {
    pub provider: AccountProvider,
    pub place: String,
    pub identity: String,
    pub generation: u64,
}

pub trait UsageObserver: Send + Sync {
    fn observe(&self, value: &Value);
}

pub trait AccountUsage: Send + Sync {
    fn generation(&self, provider: AccountProvider, place: &str) -> u64;
    fn begin_binding(&self, provider: AccountProvider, place: &str) -> u64;
    fn note_binding(
        &self,
        provider: AccountProvider,
        place: &str,
        revision: u64,
        identity: Option<&str>,
    );
    fn bind(&self, identity: UsageIdentity) -> Arc<dyn UsageObserver>;
}

#[derive(Clone)]
pub struct UsageObservation {
    pub identity: UsageIdentity,
    pub observer: Arc<dyn UsageObserver>,
}

impl PartialEq for UsageObservation {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

impl Eq for UsageObservation {}
