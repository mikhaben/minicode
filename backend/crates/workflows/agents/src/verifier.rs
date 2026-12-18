use std::sync::Arc;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::agent::AgentCall;
use minicode_runtime::{GrantPolicy, GrantScope, GrantVerifier};
use minicode_sessions::agents::grants::GrantResolver;

pub struct AgentGrantVerifier {
    grants: GrantResolver,
}

impl AgentGrantVerifier {
    pub fn new(grants: GrantResolver) -> AgentGrantVerifier {
        AgentGrantVerifier { grants }
    }
}

impl GrantVerifier for AgentGrantVerifier {
    fn verify(&self, grant: &str) -> Result<GrantScope, BackendError> {
        if self.grants.resolve(grant).is_none() {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "No active Minicode agent turn",
            ));
        }
        Ok(GrantScope {
            token: grant.to_owned(),
            policy: Arc::new(AgentPolicy),
        })
    }
}

struct AgentPolicy;

impl GrantPolicy for AgentPolicy {
    fn allows_method(&self, name: &str) -> bool {
        name == AgentCall::NAME
    }

    fn allows_topic(&self, _name: &str) -> bool {
        false
    }
}
