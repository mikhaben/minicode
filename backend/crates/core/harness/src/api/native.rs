use async_trait::async_trait;

use minicode_protocol::sessions::{
    NativeControlProfile, NativeExecutionState, NativeInteractionKind, NativeReporter, RequestId,
    UserQuestion,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeAgentPolicy {
    pub profiles: &'static [NativeControlProfile],
    pub reporter: NativeReporter,
}

impl Default for NativeAgentPolicy {
    fn default() -> Self {
        NativeAgentPolicy {
            profiles: &[],
            reporter: NativeReporter::Harness,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAgentObservation {
    pub key: String,
    pub parent_key: Option<String>,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub profile: NativeControlProfile,
    pub execution: Option<NativeExecutionObservation>,
    pub interactions: Vec<NativeInteractionObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeExecutionObservation {
    pub key: String,
    pub state: NativeExecutionState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeInteractionObservation {
    pub request_id: RequestId,
    pub kind: NativeInteractionKind,
    pub title: String,
    pub command: Option<String>,
    pub questions: Vec<UserQuestion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAgentOperation {
    pub operation_id: String,
    pub agent_key: String,
    pub execution_key: String,
    pub action: NativeAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAction {
    Stop,
    Steer { text: String },
    Start { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAdmission {
    Accepted,
    Delivered {
        agent_key: String,
        execution_key: Option<String>,
    },
    Refused {
        reason: NativeRefusal,
        message: String,
    },
    Uncertain {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeRefusal {
    Stale,
    Unsupported,
    Unavailable,
}

impl NativeRefusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Stale => "native_stale",
            Self::Unsupported => "native_unsupported",
            Self::Unavailable => "native_unavailable",
        }
    }
}

#[async_trait]
pub trait NativeAgentControl: Send + Sync {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission;
}
