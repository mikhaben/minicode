use std::path::PathBuf;

use minicode_protocol::sessions::{FallbackReason, Wake};

use super::{HarnessError, HarnessEvent, NativeAgentObservation, ResumeRef};

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "almost every signal is an `Event`; boxing it would allocate per event to shrink the rare ones"
)]
pub enum HarnessSignal {
    InputCapability {
        supported: bool,
    },
    InputLifecycle {
        id: String,
        state: String,
    },
    Event(HarnessEvent),
    ExecutionState {
        running: Vec<String>,
        agents: Vec<String>,
        known: bool,
    },
    Bound {
        resume: ResumeRef,
        model: Option<String>,
        transcript: Option<PathBuf>,
    },
    TurnStarted {
        wake: Wake,
    },
    BackgroundFinished {
        summary: String,
    },
    TurnSettled {
        outcome: TurnOutcome,
    },
    NativeAgent(NativeAgentObservation),
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Failed {
        message: String,
        auth_required: bool,
        unavailable: Option<FallbackReason>,
    },
    FailedBy {
        message: String,
        cause: HarnessError,
    },
    Cancelled,
}

impl TurnOutcome {
    pub fn failed(message: String) -> Self {
        Self::failed_as(message, false)
    }

    pub fn failed_as(message: String, signed_out: bool) -> Self {
        Self::Failed {
            auth_required: signed_out || super::is_auth_failure(&message),
            message,
            unavailable: None,
        }
    }

    pub fn after_exit(failure: Option<HarnessError>, stopped: bool, message: String) -> Self {
        match failure {
            Some(error) => Self::failed_by(error),
            None if stopped => Self::Cancelled,
            None => Self::failed(message),
        }
    }

    pub fn failed_by(cause: HarnessError) -> Self {
        Self::FailedBy {
            message: cause.to_string(),
            cause,
        }
    }

    pub fn auth_required(&self) -> bool {
        match self {
            Self::Failed { auth_required, .. } => *auth_required,
            Self::FailedBy { cause, .. } => matches!(cause, HarnessError::NotAuthenticated { .. }),
            Self::Completed | Self::Cancelled => false,
        }
    }

    pub fn error_kind(&self) -> Option<std::borrow::Cow<'static, str>> {
        match self {
            Self::Failed { .. } => Some("harness.Failed".into()),
            Self::FailedBy { cause, .. } => Some(minicode_kernel::LogCause::cause(cause)),
            Self::Completed | Self::Cancelled => None,
        }
    }

    pub fn with_unavailable(self, reason: Option<FallbackReason>) -> Self {
        match self {
            Self::Failed {
                message,
                auth_required,
                ..
            } => Self::Failed {
                message,
                auth_required,
                unavailable: reason,
            },
            other => other,
        }
    }

    pub fn unavailable(&self) -> Option<FallbackReason> {
        match self {
            Self::Failed {
                unavailable: Some(reason),
                ..
            } => Some(*reason),
            Self::FailedBy {
                cause: HarnessError::Unavailable { reason, .. },
                ..
            } => Some(*reason),
            _ if self.unanswered() => Some(FallbackReason::Unreachable),
            _ if self.auth_required() => Some(FallbackReason::SignIn),
            _ => None,
        }
    }

    pub fn unanswered(&self) -> bool {
        matches!(
            self,
            Self::FailedBy {
                cause: HarnessError::Unanswered { .. },
                ..
            }
        )
    }

    pub fn start_timed_out(&self) -> bool {
        matches!(
            self,
            Self::FailedBy {
                cause: HarnessError::StartTimedOut { .. },
                ..
            }
        )
    }
}
