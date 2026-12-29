use std::collections::HashMap;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use minicode_harness::api::{
    NativeAction, NativeAdmission, NativeAgentObservation, NativeAgentPolicy,
};
use minicode_protocol::sessions::{
    Actor, AgentRun, Block, NativeAdmissionState, NativeAgent, NativeAvailability,
    NativeControlProfile, NativeExecution, NativeExecutionState, NativeInteraction,
    NativeInteractionKind, NativeMessageIntent, NativeOperation, NativeOperationKind,
    NativeReporter, RequestId, Session,
};
use minicode_transcript::apply::ChangedBlocks;

use crate::decide::CommandContext;
use crate::errors::{NativeFailure, SessionError};
use crate::ports::{ActionDetail, ActionFact};

pub(crate) fn agent_id(session: &str, key: &str) -> String {
    format!("na-{}", digest(&["agent", session, key]))
}

pub(crate) fn execution_id(session: &str, agent: &str, key: &str) -> String {
    format!("ne-{}", digest(&["execution", session, agent, key]))
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hex::encode(&hash.finalize()[..12])
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Bindings {
    agents: HashMap<String, Bound>,
}

#[derive(Debug, Clone)]
struct Bound {
    key: String,
    execution: Option<(String, String)>,
}

impl Bindings {
    pub(crate) fn target(&self, agent: &str, execution: &str) -> Option<(String, String)> {
        let bound = self.agents.get(agent)?;
        let (id, key) = bound.execution.as_ref()?;
        (id == execution).then(|| (bound.key.clone(), key.clone()))
    }
}

pub(crate) fn observe(
    session: &mut Session,
    obs: &NativeAgentObservation,
    policy: &NativeAgentPolicy,
    bindings: &mut Bindings,
    now: i64,
) -> ChangedBlocks {
    let id = agent_id(&session.id, &obs.key);
    let execution = obs.execution.as_ref().map(|execution| {
        let exec_id = execution_id(&session.id, &obs.key, &execution.key);
        (exec_id, execution.key.clone(), execution.state)
    });
    bindings.agents.insert(
        id.clone(),
        Bound {
            key: obs.key.clone(),
            execution: execution
                .as_ref()
                .map(|(exec_id, key, _)| (exec_id.clone(), key.clone())),
        },
    );
    let profile = if policy.profiles.contains(&obs.profile) {
        obs.profile
    } else {
        NativeControlProfile::ReadOnly
    };
    let parent = obs
        .parent_key
        .as_ref()
        .map(|key| agent_id(&session.id, key));
    let at = match session
        .native_agents
        .iter()
        .position(|agent| agent.id == id)
    {
        Some(at) => at,
        None => {
            session.native_agents.push(NativeAgent {
                id: id.clone(),
                parent_agent_id: None,
                source_call_ids: Vec::new(),
                name: String::new(),
                agent_type: None,
                model: None,
                effort: None,
                profile,
                availability: NativeAvailability::Addressable,
                execution: None,
                interactions: Vec::new(),
                last_operation: None,
            });
            session.native_agents.len() - 1
        }
    };
    let before = session.native_agents[at].clone();
    let record = &mut session.native_agents[at];
    if let Some(name) = obs.name.as_ref().filter(|name| !name.is_empty()) {
        record.name.clone_from(name);
    }
    if record.name.is_empty() {
        record.name = "Subagent".to_owned();
    }
    if parent.is_some() {
        record.parent_agent_id = parent;
    }
    if obs.agent_type.is_some() {
        record.agent_type.clone_from(&obs.agent_type);
    }
    if obs.model.is_some() {
        record.model.clone_from(&obs.model);
    }
    if obs.effort.is_some() {
        record.effort.clone_from(&obs.effort);
    }
    if let Some(call) = &obs.call_id
        && !record.source_call_ids.contains(call)
    {
        record.source_call_ids.push(call.clone());
    }
    record.profile = profile;
    record.availability = NativeAvailability::Addressable;
    if let Some((exec_id, _, state)) = &execution {
        let stopper = record
            .last_operation
            .as_ref()
            .filter(|operation| {
                operation.action == NativeOperationKind::Stop
                    && operation.execution_id.as_deref() == Some(exec_id.as_str())
                    && operation.admission != NativeAdmissionState::Refused
            })
            .map(|operation| operation.actor.clone());
        match &mut record.execution {
            Some(current) if current.id == *exec_id => current.state = *state,
            _ => {
                record.execution = Some(NativeExecution {
                    id: exec_id.clone(),
                    state: *state,
                    started_at: Some(now),
                    ended_at: None,
                    stopped_by: None,
                });
            }
        }
        if let Some(current) = &mut record.execution {
            if !state.live() && current.ended_at.is_none() {
                current.ended_at = Some(now);
            }
            if *state == NativeExecutionState::Stopped && current.stopped_by.is_none() {
                current.stopped_by = stopper;
            }
        }
    }
    let exec_id = record
        .execution
        .as_ref()
        .map(|execution| execution.id.clone());
    record.interactions = obs
        .interactions
        .iter()
        .map(|interaction| NativeInteraction {
            request_id: interaction.request_id.clone(),
            kind: interaction.kind,
            title: interaction.title.clone(),
            command: interaction.command.clone(),
            questions: interaction.questions.clone(),
            execution_id: exec_id.clone().unwrap_or_default(),
        })
        .collect();
    let mut changed = ChangedBlocks {
        ids: Vec::new(),
        fields: session.native_agents[at] != before,
    };
    if let Some(call) = &obs.call_id {
        changed.merge(link(session, call, &id));
    }
    changed
}

fn link(session: &mut Session, call: &str, id: &str) -> ChangedBlocks {
    let Some(index) = session.blocks.iter().position(
        |block| matches!(&**block, Block::Tool(tool) if tool.call_id.as_deref() == Some(call)),
    ) else {
        return ChangedBlocks::default();
    };
    if let Block::Tool(tool) = &*session.blocks[index]
        && tool
            .agent_run
            .as_ref()
            .is_some_and(|run| run.agent_ids.iter().any(|known| known == id))
    {
        return ChangedBlocks::default();
    }
    let Block::Tool(tool) = Arc::make_mut(&mut session.blocks[index]) else {
        return ChangedBlocks::default();
    };
    let title = tool.title.clone();
    let run = tool.agent_run.get_or_insert_with(|| AgentRun {
        name: title,
        ..AgentRun::default()
    });
    run.agent_ids.push(id.to_owned());
    ChangedBlocks {
        ids: vec![tool.id.clone()],
        fields: false,
    }
}

pub(crate) fn process_gone(session: &mut Session, now: i64) -> bool {
    let mut changed = false;
    for record in &mut session.native_agents {
        let unanswered = record
            .last_operation
            .as_mut()
            .filter(|operation| operation.admission == NativeAdmissionState::Requested);
        if let Some(operation) = unanswered {
            operation.admission = NativeAdmissionState::Uncertain;
            operation.reason = Some("the harness process ended before it answered".to_owned());
            changed = true;
        }
        if record.availability == NativeAvailability::ProcessGone && record.interactions.is_empty()
        {
            continue;
        }
        record.availability = NativeAvailability::ProcessGone;
        record.interactions.clear();
        if let Some(execution) = record
            .execution
            .as_mut()
            .filter(|execution| execution.state.live())
        {
            execution.state = NativeExecutionState::Interrupted;
            execution.ended_at = Some(now);
        }
        changed = true;
    }
    changed
}

pub(crate) fn admitted(
    session: &mut Session,
    operation: &str,
    admission: &NativeAdmission,
) -> bool {
    let Some(last) = session
        .native_agents
        .iter_mut()
        .filter_map(|record| record.last_operation.as_mut())
        .find(|last| last.operation_id == operation)
    else {
        return false;
    };
    let (state, reason) = match admission {
        NativeAdmission::Accepted => (NativeAdmissionState::Accepted, None),
        NativeAdmission::Delivered {
            agent_key,
            execution_key,
        } => {
            last.execution_id = execution_key
                .as_deref()
                .map(|key| execution_id(&session.id, agent_key, key));
            (NativeAdmissionState::Accepted, None)
        }
        NativeAdmission::Refused { reason, message } => (
            NativeAdmissionState::Refused,
            Some(format!("{}: {message}", reason.reason())),
        ),
        NativeAdmission::Uncertain { message } => {
            (NativeAdmissionState::Uncertain, Some(message.clone()))
        }
    };
    if last.admission == state && last.reason == reason {
        return false;
    }
    last.admission = state;
    last.reason = reason;
    true
}

pub(crate) fn daemon_notice(
    session: &Session,
    operation: &str,
    admission: &NativeAdmission,
    policy: NativeAgentPolicy,
) -> Option<ActionFact> {
    if let NativeAdmission::Delivered { agent_key, .. } = admission {
        if policy.reporter != NativeReporter::Daemon {
            return None;
        }
        let id = agent_id(&session.id, agent_key);
        let agent = session.native_agents.iter().find(|r| r.id == id)?;
        return Some(ActionFact {
            subject: session.id.clone(),
            actor: Actor::user(),
            operation: operation.to_owned(),
            action: ActionDetail::NativeMessage {
                agent_id: id,
                name: agent.name.clone(),
            },
        });
    }
    let record = session.native_agents.iter().find(|record| {
        record.last_operation.as_ref().is_some_and(|last| {
            last.operation_id == operation
                && last.action == NativeOperationKind::Stop
                && last.reported_by == NativeReporter::Daemon
                && last.admission == NativeAdmissionState::Accepted
        })
    })?;
    Some(ActionFact {
        subject: session.id.clone(),
        actor: Actor::user(),
        operation: operation.to_owned(),
        action: ActionDetail::NativeStop {
            agent_id: record.id.clone(),
            name: record.name.clone(),
        },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeCall {
    pub agent_id: String,
    pub execution_id: String,
    pub operation_id: String,
    pub action: NativeAction,
}

pub(crate) fn admit_call(
    next: &mut Session,
    agent_id: &str,
    execution_id: &str,
    action: NativeAction,
    policy: &NativeAgentPolicy,
    ctx: &CommandContext,
    now: i64,
) -> Result<NativeCall, SessionError> {
    user_only(ctx)?;
    let record = record_mut(next, agent_id)?;
    let (kind, offered, live) = match &action {
        NativeAction::Stop => (NativeOperationKind::Stop, record.profile.stops(), true),
        NativeAction::Steer { .. } => (NativeOperationKind::Steer, record.profile.steers(), true),
        NativeAction::Start { .. } => (NativeOperationKind::Start, record.profile.starts(), false),
    };
    let reporter = policy.reporter;
    if !offered || reporter == NativeReporter::Unknown {
        return Err(native(
            NativeFailure::Unsupported,
            format!("native subagent {agent_id} doesn't offer this"),
        ));
    }
    if record.availability != NativeAvailability::Addressable {
        return Err(unreachable(agent_id));
    }
    if !record
        .execution
        .as_ref()
        .is_some_and(|execution| execution.id == execution_id && execution.state.live() == live)
    {
        return Err(native(
            NativeFailure::Stale,
            format!("execution {execution_id} is not native subagent {agent_id}'s current one"),
        ));
    }
    record.last_operation = Some(NativeOperation {
        operation_id: ctx.command_id.0.clone(),
        action: kind,
        actor: Actor::user(),
        at: now,
        execution_id: Some(execution_id.to_owned()),
        admission: NativeAdmissionState::Requested,
        reported_by: reporter,
        reason: None,
    });
    Ok(NativeCall {
        agent_id: agent_id.to_owned(),
        execution_id: execution_id.to_owned(),
        operation_id: ctx.command_id.0.clone(),
        action,
    })
}

pub(crate) fn message_action(intent: NativeMessageIntent, text: &str) -> Option<NativeAction> {
    let text = text.to_owned();
    match intent {
        NativeMessageIntent::Steer => Some(NativeAction::Steer { text }),
        NativeMessageIntent::Start => Some(NativeAction::Start { text }),
        NativeMessageIntent::Unknown => None,
    }
}

pub(crate) fn admit_reply(
    next: &mut Session,
    agent_id: &str,
    execution_id: &str,
    request: &RequestId,
    kind: NativeInteractionKind,
    ctx: &CommandContext,
    now: i64,
) -> Result<NativeInteraction, SessionError> {
    user_only(ctx)?;
    let record = record_mut(next, agent_id)?;
    if record.availability != NativeAvailability::Addressable {
        return Err(unreachable(agent_id));
    }
    let Some(at) = record
        .interactions
        .iter()
        .position(|interaction| interaction.request_id == *request)
    else {
        return Err(SessionError::AlreadyResolved);
    };
    if record.interactions[at].execution_id != execution_id {
        return Err(native(
            NativeFailure::Stale,
            format!("request {} is not execution {execution_id}'s", request.0),
        ));
    }
    if record.interactions[at].kind != kind {
        return Err(SessionError::InvalidCommand(format!(
            "native request {} is not a {}",
            request.0,
            match kind {
                NativeInteractionKind::Approval => "permission request",
                _ => "question",
            }
        )));
    }
    let interaction = record.interactions.remove(at);
    record.last_operation = Some(NativeOperation {
        operation_id: ctx.command_id.0.clone(),
        action: match kind {
            NativeInteractionKind::Approval => NativeOperationKind::Approve,
            _ => NativeOperationKind::Answer,
        },
        actor: Actor::user(),
        at: now,
        execution_id: Some(execution_id.to_owned()),
        admission: NativeAdmissionState::Requested,
        reported_by: NativeReporter::Harness,
        reason: None,
    });
    Ok(interaction)
}

fn user_only(ctx: &CommandContext) -> Result<(), SessionError> {
    if ctx.user_origin && ctx.grant.is_none() && ctx.messages.is_empty() {
        return Ok(());
    }
    Err(native(
        NativeFailure::UserOnly,
        "only the user controls a native subagent".to_owned(),
    ))
}

fn record_mut<'a>(
    next: &'a mut Session,
    agent_id: &str,
) -> Result<&'a mut NativeAgent, SessionError> {
    next.native_agents
        .iter_mut()
        .find(|record| record.id == agent_id)
        .ok_or_else(|| {
            native(
                NativeFailure::NotFound,
                format!("the session has no native subagent {agent_id}"),
            )
        })
}

fn native(kind: NativeFailure, message: String) -> SessionError {
    SessionError::Native { kind, message }
}

pub(crate) fn unreachable(agent_id: &str) -> SessionError {
    native(
        NativeFailure::Unavailable,
        format!("no process of the session reaches native subagent {agent_id}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fixtures::value;
    use minicode_harness::api::NativeExecutionObservation;

    const POLICY: NativeAgentPolicy = NativeAgentPolicy {
        profiles: &[NativeControlProfile::StopOnly],
        reporter: minicode_protocol::sessions::NativeReporter::Harness,
    };

    fn seen(key: &str, execution: &str, state: NativeExecutionState) -> NativeAgentObservation {
        NativeAgentObservation {
            key: key.to_owned(),
            parent_key: None,
            call_id: None,
            name: None,
            agent_type: None,
            model: None,
            effort: None,
            profile: NativeControlProfile::StopOnly,
            execution: Some(NativeExecutionObservation {
                key: execution.to_owned(),
                state,
            }),
            interactions: Vec::new(),
        }
    }

    #[test]
    fn ids_follow_the_session_and_the_harness_key_only() {
        assert_eq!(agent_id("s1", "task-a"), agent_id("s1", "task-a"));
        assert_ne!(agent_id("s1", "task-a"), agent_id("s1", "task-b"));
        assert_ne!(agent_id("s1", "task-a"), agent_id("s2", "task-a"));
        assert_ne!(
            execution_id("s1", "task-a", "run-1"),
            execution_id("s1", "task-b", "run-1")
        );
        assert_eq!(agent_id("s1", "task-a").len(), "na-".len() + 24);
    }

    #[test]
    fn observations_update_one_record_and_never_widen_its_profile() {
        let mut session = value("s1", Vec::new()).session;
        let mut bindings = Bindings::default();
        let mut obs = seen("task-a", "run-1", NativeExecutionState::Running);
        obs.profile = NativeControlProfile::DirectConversation;
        assert!(observe(&mut session, &obs, &POLICY, &mut bindings, 1).fields);
        assert_eq!(
            session.native_agents[0].profile,
            NativeControlProfile::ReadOnly
        );
        assert!(!observe(&mut session, &obs, &POLICY, &mut bindings, 2).fields);
        let ended = seen("task-a", "run-1", NativeExecutionState::Settled);
        assert!(observe(&mut session, &ended, &POLICY, &mut bindings, 3).fields);
        assert_eq!(session.native_agents.len(), 1);
        let execution = session.native_agents[0].execution.clone().unwrap();
        assert_eq!(
            (execution.started_at, execution.ended_at),
            (Some(1), Some(3))
        );
        let id = &session.native_agents[0].id;
        assert_eq!(
            bindings.target(id, &execution.id),
            Some(("task-a".to_owned(), "run-1".to_owned()))
        );
        assert_eq!(bindings.target(id, "ne-other"), None);
    }

    #[test]
    fn an_observed_effort_stays_until_another_replaces_it() {
        let mut session = value("s1", Vec::new()).session;
        let mut bindings = Bindings::default();
        let mut obs = seen("task-a", "run-1", NativeExecutionState::Running);
        obs.effort = Some("high".to_owned());
        assert!(observe(&mut session, &obs, &POLICY, &mut bindings, 1).fields);
        assert_eq!(session.native_agents[0].effort.as_deref(), Some("high"));
        let silent = seen("task-a", "run-1", NativeExecutionState::Settled);
        observe(&mut session, &silent, &POLICY, &mut bindings, 2);
        assert_eq!(session.native_agents[0].effort.as_deref(), Some("high"));
    }
}
