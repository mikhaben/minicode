use std::sync::Arc;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::agent::AgentCall;
use minicode_protocol::jobs::{
    JobsFinished, JobsFollowTopic, JobsGet, JobsList, JobsStarted, JobsStop, JobsSubmit,
};
use minicode_protocol::{Method, Topic};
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
        if self.grants.session_of(grant).is_none() {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "No live Minicode agent session",
            ));
        }
        Ok(GrantScope {
            token: grant.to_owned(),
            policy: Arc::new(AgentPolicy {
                grants: self.grants.clone(),
                token: grant.to_owned(),
            }),
        })
    }
}

struct AgentPolicy {
    grants: GrantResolver,
    token: String,
}

impl GrantPolicy for AgentPolicy {
    fn allows_method(&self, name: &str) -> bool {
        if name == AgentCall::NAME {
            return self.grants.resolve(&self.token).is_some();
        }
        if matches!(
            name,
            JobsSubmit::NAME
                | JobsStarted::NAME
                | JobsFinished::NAME
                | JobsStop::NAME
                | JobsList::NAME
                | JobsGet::NAME
                | "jobs.log"
                | "jobs.files.list"
                | "jobs.files.read"
        ) {
            return self.grants.session_of(&self.token).is_some();
        }
        false
    }

    fn allows_topic(&self, name: &str) -> bool {
        name == JobsFollowTopic::NAME && self.grants.session_of(&self.token).is_some()
    }
}
