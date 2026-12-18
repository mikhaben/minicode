use std::fmt;
use std::sync::Arc;

use minicode_kernel::error::BackendError;

pub trait GrantVerifier: Send + Sync {
    fn verify(&self, grant: &str) -> Result<GrantScope, BackendError>;
}

pub trait GrantPolicy: Send + Sync {
    fn allows_method(&self, name: &str) -> bool;
    fn allows_topic(&self, name: &str) -> bool;
}

#[derive(Clone)]
pub struct GrantScope {
    pub token: String,
    pub policy: Arc<dyn GrantPolicy>,
}

impl fmt::Debug for GrantScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrantScope").finish_non_exhaustive()
    }
}
