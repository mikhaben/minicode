pub mod device_key;
pub mod peers;
mod reserved;
pub use device_key::DeviceKey;
pub use peers::*;
pub use reserved::{RESERVED_ENVIRONMENT, ReservedEnvironment, refuse_reserved};

pub fn dev_namespace(debug: bool, value: Option<&str>) -> Result<bool, PeerError> {
    match value {
        Some("dev") => Ok(true),
        Some("prod") => Ok(false),
        None => Ok(debug),
        Some(_) => Err(PeerError::new(
            "unavailable",
            "MINICODE_NAMESPACE must be dev or prod",
        )),
    }
}

#[derive(Default)]
pub struct MemorySecrets(std::sync::Mutex<std::collections::BTreeMap<String, String>>);
impl SecretStore for MemorySecrets {
    fn load(&self) -> Result<std::collections::BTreeMap<String, String>, PeerError> {
        self.0
            .lock()
            .map(|tokens| tokens.clone())
            .map_err(|_| PeerError::new("unavailable", "Memory secrets lock failed"))
    }
    fn save(&self, tokens: &std::collections::BTreeMap<String, String>) -> Result<(), PeerError> {
        *self
            .0
            .lock()
            .map_err(|_| PeerError::new("unavailable", "Memory secrets lock failed"))? =
            tokens.clone();
        Ok(())
    }
}
