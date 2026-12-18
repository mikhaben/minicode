use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;

use super::secrets::{SecretPolicy, SecretStore};

pub struct PairingCodes(SecretStore<()>);

impl PairingCodes {
    pub fn new(clock: Clock) -> Self {
        Self(SecretStore::new(
            clock,
            SecretPolicy {
                ttl_ms: 300_000,
                outstanding: 8,
                limit_name: "pairing_codes",
                full_message: "too many outstanding pairing codes",
            },
        ))
    }

    pub fn mint(&self) -> Result<(String, i64), BackendError> {
        self.0.mint(())
    }

    pub fn redeem(&self, code: &str) -> bool {
        self.0.redeem(code).is_some()
    }
}
