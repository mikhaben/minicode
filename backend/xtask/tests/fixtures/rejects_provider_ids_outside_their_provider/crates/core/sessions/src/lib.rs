
use fx_integrations::HarnessId;
use fx_integrations::claude;

pub fn default_harness() -> HarnessId {
    fx_integrations::claude::ID
}

pub fn imported() -> HarnessId {
    claude::ID
}

pub fn built() -> HarnessId {
    HarnessId::new("codex")
}
