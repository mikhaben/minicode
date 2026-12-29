use std::collections::BTreeMap;

use super::{Admission, ResumeRef, TurnConfig};
use minicode_protocol::sessions::RequestId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractionReply {
    Approval(PermissionDecision),
    Answer(UserQuestionReply),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Deny { message: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserQuestionReply {
    Answered {
        answers: BTreeMap<String, Vec<String>>,
        custom: BTreeMap<String, String>,
    },
    Skipped,
}

pub type SteerOutcome = Admission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputWrite {
    Written,
    BoundaryClosed,
    Refused { reason: String },
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionControl {
    Compact {
        config: TurnConfig,
        instructions: Option<String>,
        objectives: Option<String>,
    },
    IdleCompact {
        config: TurnConfig,
        instructions: Option<String>,
        objectives: Option<String>,
    },
    Rewind {
        provider_turn_id: Option<String>,
    },
    KeepQuestionOpen {
        request_id: RequestId,
    },
}

impl SessionControl {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Compact { .. } => "compact",
            Self::IdleCompact { .. } => "idle_compact",
            Self::Rewind { .. } => "rewind",
            Self::KeepQuestionOpen { .. } => "keep_question_open",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlOutcome {
    Compaction(Admission),
    Rewound { resume: Option<ResumeRef> },
    RewindUncertain { reason: String },
    QuestionKeptOpen { notice: Option<String> },
}
