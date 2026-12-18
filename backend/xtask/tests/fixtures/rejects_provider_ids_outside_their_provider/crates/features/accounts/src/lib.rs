
use fx_integrations::HarnessId;

pub mod usage;

pub fn provider_harness() -> HarnessId {
    HarnessId::new("claude")
}
