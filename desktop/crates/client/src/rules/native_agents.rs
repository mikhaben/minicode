use minicode_protocol::sessions::{
    ActorKind, NativeAdmissionState, NativeAgent, NativeAvailability, NativeControlProfile,
    NativeExecutionState, NativeInteraction, NativeInteractionKind, NativeOperation,
    NativeOperationKind,
};

const SEPARATOR: &str = " \u{b7} ";
pub const NATIVE_DONE: &str = "Done";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeStatusKind {
    Running,
    Waiting,
    Ended,
    Unavailable,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeAgentStatus {
    pub kind: NativeStatusKind,
    pub words: Option<String>,
    pub failed: bool,
}

pub fn native_agents_for_call<'a>(
    agents: &'a [NativeAgent],
    call_id: &str,
) -> Vec<&'a NativeAgent> {
    agents
        .iter()
        .filter(|agent| agent.source_call_ids.iter().any(|id| id == call_id))
        .collect()
}

fn joined(parts: [Option<&str>; 2]) -> String {
    parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

fn operation_words(operation: Option<&NativeOperation>) -> Option<String> {
    let operation = operation?;
    if operation.admission == NativeAdmissionState::Accepted {
        match operation.action {
            NativeOperationKind::Approve | NativeOperationKind::Answer => return None,
            NativeOperationKind::Steer | NativeOperationKind::Start => {
                return (operation.actor.kind == ActorKind::User)
                    .then(|| "Messaged by you".to_owned());
            }
            NativeOperationKind::Stop | NativeOperationKind::Unknown => {}
        }
    }
    let action = match operation.action {
        NativeOperationKind::Stop => "Stop",
        NativeOperationKind::Steer => "Message",
        NativeOperationKind::Start => "Start",
        NativeOperationKind::Approve => "Approval",
        NativeOperationKind::Answer => "Answer",
        NativeOperationKind::Unknown => "Operation",
    };
    let outcome = match operation.admission {
        NativeAdmissionState::Requested => "requested",
        NativeAdmissionState::Accepted => "accepted",
        NativeAdmissionState::Refused => "refused",
        NativeAdmissionState::Uncertain => "uncertain",
        NativeAdmissionState::Unknown => "outcome unknown",
    };
    let reason = matches!(
        operation.admission,
        NativeAdmissionState::Refused | NativeAdmissionState::Uncertain
    )
    .then_some(operation.reason.as_deref())
    .flatten();
    Some(joined([Some(&format!("{action} {outcome}")), reason]))
}

fn status(kind: NativeStatusKind, words: impl Into<String>, failed: bool) -> NativeAgentStatus {
    NativeAgentStatus {
        kind,
        words: Some(words.into()),
        failed,
    }
}

pub fn native_agent_status(agent: &NativeAgent) -> NativeAgentStatus {
    let operation = operation_words(agent.last_operation.as_ref());
    let failed = agent
        .last_operation
        .as_ref()
        .is_some_and(|operation| operation.admission == NativeAdmissionState::Refused);
    let availability = match agent.availability {
        NativeAvailability::Addressable => None,
        NativeAvailability::Unaddressable => Some("Not addressable"),
        NativeAvailability::ProcessGone => Some("Process ended"),
        NativeAvailability::Unknown => Some("Availability unknown"),
    };
    if let Some(availability) = availability {
        let label = joined([Some(availability), operation.as_deref()]);
        return status(NativeStatusKind::Unavailable, label, failed);
    }
    let asks = |kind| {
        agent
            .interactions
            .iter()
            .any(|interaction| interaction.kind == kind)
    };
    if asks(NativeInteractionKind::Approval) {
        return status(
            NativeStatusKind::Waiting,
            "Waiting for approval\u{2026}",
            false,
        );
    }
    if asks(NativeInteractionKind::Question) {
        return status(
            NativeStatusKind::Waiting,
            "Asking a question\u{2026}",
            false,
        );
    }
    let Some(execution) = agent.execution.as_ref() else {
        return status(NativeStatusKind::Unknown, "State unknown", failed);
    };
    let ended = match execution.state {
        NativeExecutionState::Waiting => {
            return status(NativeStatusKind::Waiting, "Waiting\u{2026}", false);
        }
        NativeExecutionState::Failed => return status(NativeStatusKind::Ended, "Failed", true),
        NativeExecutionState::Running | NativeExecutionState::Starting => {
            return NativeAgentStatus {
                kind: NativeStatusKind::Running,
                words: operation,
                failed,
            };
        }
        NativeExecutionState::Unknown => {
            return status(NativeStatusKind::Unknown, "State unknown", failed);
        }
        NativeExecutionState::Settled => NATIVE_DONE,
        NativeExecutionState::Stopped | NativeExecutionState::Interrupted => {
            if execution
                .stopped_by
                .as_ref()
                .is_some_and(|actor| actor.kind == ActorKind::User)
            {
                "Stopped by you"
            } else {
                "Stopped"
            }
        }
    };
    let accepted = agent
        .last_operation
        .as_ref()
        .is_some_and(|operation| operation.admission == NativeAdmissionState::Accepted);
    let pending = operation.as_deref().filter(|_| !accepted);
    status(
        NativeStatusKind::Ended,
        joined([pending, Some(ended)]),
        failed,
    )
}

fn live_state(state: NativeExecutionState) -> bool {
    matches!(
        state,
        NativeExecutionState::Starting
            | NativeExecutionState::Running
            | NativeExecutionState::Waiting
    )
}

fn steerable(profile: NativeControlProfile) -> bool {
    matches!(
        profile,
        NativeControlProfile::RunningSteer | NativeControlProfile::DirectConversation
    )
}

fn controllable(profile: NativeControlProfile) -> bool {
    !matches!(
        profile,
        NativeControlProfile::ReadOnly | NativeControlProfile::Unknown
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeRunActions {
    pub live: bool,
    pub stop: bool,
    pub message: bool,
}

pub fn native_run_actions(agent: &NativeAgent) -> NativeRunActions {
    let state = agent.execution.as_ref().map(|execution| execution.state);
    let live = state.is_some_and(live_state);
    let message = if live {
        steerable(agent.profile)
    } else {
        agent.profile == NativeControlProfile::DirectConversation
            && state.is_some_and(|state| state != NativeExecutionState::Unknown)
    };
    NativeRunActions {
        live,
        stop: controllable(agent.profile) && live,
        message,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeBlocked {
    Unaddressable,
    ProcessGone,
    Unknown,
    Pending,
}

impl NativeBlocked {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeBlocked::Unaddressable => "unaddressable",
            NativeBlocked::ProcessGone => "process_gone",
            NativeBlocked::Unknown => "unknown",
            NativeBlocked::Pending => "pending",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeControls {
    pub stop: Option<String>,
    pub steer: Option<String>,
    pub start: Option<String>,
    pub interactions: Vec<NativeInteraction>,
    pub blocked: Option<NativeBlocked>,
}

pub fn native_controls(agent: &NativeAgent) -> NativeControls {
    let blocked = match agent.availability {
        NativeAvailability::Addressable => None,
        NativeAvailability::Unaddressable => Some(NativeBlocked::Unaddressable),
        NativeAvailability::ProcessGone => Some(NativeBlocked::ProcessGone),
        NativeAvailability::Unknown => Some(NativeBlocked::Unknown),
    };
    if blocked.is_some() {
        return NativeControls {
            blocked,
            ..NativeControls::default()
        };
    }
    let execution = agent.execution.as_ref();
    let mut controls = NativeControls {
        interactions: agent
            .interactions
            .iter()
            .filter(|interaction| {
                matches!(
                    interaction.kind,
                    NativeInteractionKind::Approval | NativeInteractionKind::Question
                )
            })
            .cloned()
            .collect(),
        ..NativeControls::default()
    };
    let pending = agent.last_operation.as_ref().is_some_and(|operation| {
        operation.admission == NativeAdmissionState::Requested
            && operation.execution_id.as_deref().is_none_or(|id| {
                id.is_empty() || Some(id) == execution.map(|execution| execution.id.as_str())
            })
    });
    if pending {
        controls.blocked = Some(NativeBlocked::Pending);
        return controls;
    }
    let Some(execution) = execution.filter(|_| controllable(agent.profile)) else {
        return controls;
    };
    let target = Some(execution.id.clone());
    if live_state(execution.state) {
        controls.stop = target.clone();
        if steerable(agent.profile) {
            controls.steer = target;
        }
    } else if agent.profile == NativeControlProfile::DirectConversation
        && execution.state != NativeExecutionState::Unknown
    {
        controls.start = target;
    }
    controls
}

pub fn native_interaction_label(interaction: &NativeInteraction) -> &str {
    match (interaction.kind, &interaction.command) {
        (NativeInteractionKind::Approval, Some(command)) => command,
        _ => &interaction.title,
    }
}

pub fn native_interaction_request(
    interaction: &NativeInteraction,
) -> Option<super::requests::TurnRequest> {
    use super::requests::{ApprovalRequest, TurnRequest};
    match interaction.kind {
        NativeInteractionKind::Approval => Some(TurnRequest::Approval(ApprovalRequest {
            request_id: interaction.request_id.clone(),
            run_id: None,
            title: interaction.title.clone(),
            command: interaction.command.clone(),
            decided: None,
        })),
        NativeInteractionKind::Question => Some(TurnRequest::Question {
            run_id: None,
            question: minicode_protocol::sessions::PendingQuestion {
                request_id: interaction.request_id.clone(),
                title: Some(interaction.title.clone()),
                questions: interaction.questions.clone(),
                auto_resolve_at: None,
            },
        }),
        NativeInteractionKind::Unknown => None,
    }
}
