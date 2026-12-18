use minicode_app_client::rules::activity::ActivityStep;
use minicode_app_client::rules::agent_rows::{
    AgentLiveStatus, AgentRowOutcome, AgentRowStatus, AgentStatusFields, FollowedAgentStatus,
    agent_live_status,
};
use minicode_app_client::rules::builtin_runs::{BuiltinRun, BuiltinRunState};
use minicode_app_client::rules::native_agents::{NativeStatusKind, native_agent_status};
use minicode_app_client::rules::session_turns::{AgentTurnView, Turn, TurnViewState, turn_status};
use minicode_app_client::rules::work_status::{
    BackgroundTasks, CallState, WorkStatus, background_work_of,
};
use minicode_protocol::sessions::{HostSession, Session};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentTone {
    Run,
    Background,
    Need,
    Done,
    Failed,
    Stopped,
    Quiet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStatusKind {
    Running,
    Sending,
    Background,
    Waiting,
    Ended,
    Quiet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStatusView {
    pub kind: AgentStatusKind,
    pub work: WorkStatus,
    pub tone: AgentTone,
    pub outcome: Option<AgentRowOutcome>,
    pub tag: Option<String>,
}

pub fn tool_agent_status(state: CallState, step: &ActivityStep) -> AgentStatusView {
    let live = state == CallState::Pending;
    let tone = match state {
        CallState::Rejected => AgentTone::Failed,
        CallState::Pending => AgentTone::Run,
        CallState::Accepted => AgentTone::Done,
    };
    let key = match state {
        CallState::Pending => "pending",
        CallState::Accepted => "accepted",
        CallState::Rejected => "rejected",
    };
    AgentStatusView {
        kind: if live {
            AgentStatusKind::Background
        } else {
            AgentStatusKind::Ended
        },
        work: WorkStatus {
            key: format!("{}:{key}", step.id),
            label: step.status.clone(),
            live,
            wave: live,
        },
        tone,
        outcome: (!live).then_some(if tone == AgentTone::Failed {
            AgentRowOutcome::Failed
        } else {
            AgentRowOutcome::Done
        }),
        tag: None,
    }
}

pub fn agent_tone(state: &AgentRowStatus) -> AgentTone {
    match state {
        AgentRowStatus::Running { .. } | AgentRowStatus::Sending { .. } => AgentTone::Run,
        AgentRowStatus::Background { .. } => AgentTone::Background,
        AgentRowStatus::Waiting { .. } => AgentTone::Need,
        AgentRowStatus::Ended { outcome, .. } => match outcome {
            AgentRowOutcome::Failed => AgentTone::Failed,
            AgentRowOutcome::Stopped => AgentTone::Stopped,
            AgentRowOutcome::Done | AgentRowOutcome::Answered => AgentTone::Done,
            _ => AgentTone::Quiet,
        },
        AgentRowStatus::Sub { waiting: true, .. } => AgentTone::Need,
        AgentRowStatus::Sub { .. } | AgentRowStatus::None => AgentTone::Quiet,
    }
}

fn row_view(AgentLiveStatus { state, work }: AgentLiveStatus) -> AgentStatusView {
    let (kind, outcome, tag) = match &state {
        AgentRowStatus::Running { tag } => (AgentStatusKind::Running, None, tag.clone()),
        AgentRowStatus::Sending { .. } => (AgentStatusKind::Sending, None, None),
        AgentRowStatus::Background { tag, .. } => (AgentStatusKind::Background, None, tag.clone()),
        AgentRowStatus::Waiting { .. } => (AgentStatusKind::Waiting, None, None),
        AgentRowStatus::Ended { outcome, .. } => (AgentStatusKind::Ended, Some(*outcome), None),
        AgentRowStatus::Sub { .. } | AgentRowStatus::None => (AgentStatusKind::Quiet, None, None),
    };
    let work = if state == AgentRowStatus::None {
        WorkStatus {
            label: "Idle".to_owned(),
            ..work
        }
    } else {
        work
    };
    AgentStatusView {
        kind,
        work,
        tone: agent_tone(&state),
        outcome,
        tag,
    }
}

pub fn agent_status(
    row: &AgentStatusFields,
    followed: Option<&FollowedAgentStatus>,
) -> AgentStatusView {
    row_view(agent_live_status(row, followed))
}

pub fn session_agent_status(
    row: &AgentStatusFields,
    session: &Session,
    turns: &[Turn],
) -> AgentStatusView {
    let turn = turns.iter().rev().find_map(|turn| match turn {
        Turn::Agent(agent) if !agent.compact => Some(agent),
        _ => None,
    });
    let work = turn.map(|turn| {
        let work = turn_status(&AgentTurnView {
            state: TurnViewState::Running,
            ..AgentTurnView::clone(turn)
        });
        WorkStatus {
            key: if work.live {
                work.label.clone()
            } else {
                work.key.clone()
            },
            ..work
        }
    });
    let background = background_work_of(
        BackgroundTasks::Titles(session.background_tasks.clone()),
        (session.background_agents > 0).then_some(session.background_agents),
    );
    agent_status(
        row,
        Some(&FollowedAgentStatus {
            turn: work,
            background,
        }),
    )
}

pub fn turn_agent_status(turn: &AgentTurnView) -> AgentStatusView {
    let work = turn_status(turn);
    let running = turn.state == TurnViewState::Running;
    let waiting = running && turn.request_open;
    let tone = if waiting {
        AgentTone::Need
    } else {
        match turn.state {
            TurnViewState::Failed => AgentTone::Failed,
            TurnViewState::Stopped => AgentTone::Stopped,
            TurnViewState::Running => AgentTone::Run,
            TurnViewState::Done if turn.background.is_some() => AgentTone::Background,
            TurnViewState::Done => AgentTone::Done,
        }
    };
    let kind = if waiting {
        AgentStatusKind::Waiting
    } else if running {
        AgentStatusKind::Running
    } else if turn.background.is_some() {
        AgentStatusKind::Background
    } else {
        AgentStatusKind::Ended
    };
    let outcome = match turn.state {
        TurnViewState::Failed => Some(AgentRowOutcome::Failed),
        TurnViewState::Stopped => Some(AgentRowOutcome::Stopped),
        TurnViewState::Done if turn.background.is_none() => Some(AgentRowOutcome::Done),
        _ => None,
    };
    AgentStatusView {
        kind,
        work,
        tone,
        outcome,
        tag: None,
    }
}

pub fn conversation_status(
    row: Option<&AgentStatusFields>,
    value: Option<&HostSession>,
    turns: &[Turn],
) -> AgentStatusView {
    let sending = row.is_some_and(|row| row.sending)
        || value.is_some_and(|value| {
            value
                .session
                .sending
                .iter()
                .any(|message| message.refused.is_none())
        });
    let current = turns.iter().rev().find_map(|turn| match turn {
        Turn::Agent(agent) if !agent.compact => Some(agent),
        _ => None,
    });
    let archived = value.is_some_and(|value| value.archived);
    if let Some(current) = current
        && !archived
        && (value.is_some_and(|value| value.session.busy)
            || (!sending && current.background.is_some()))
    {
        return turn_agent_status(current);
    }
    let mut fields = row.cloned().unwrap_or_default();
    if let Some(value) = value {
        fields.status = Some(value.status);
        fields.sending = sending;
        fields.background_tasks = value.session.background_tasks.len();
        fields.background_agents =
            (value.session.background_agents > 0).then_some(value.session.background_agents);
        if value.archived {
            fields.archived = true;
            fields.archived_by = value.archived_by.clone();
        }
    }
    agent_status(&fields, None)
}

pub fn builtin_agent_status(run: &BuiltinRun) -> AgentStatusView {
    let native = run.native.as_ref().map(native_agent_status);
    let view = |kind, work, tone, outcome, tag| AgentStatusView {
        kind,
        work,
        tone,
        outcome,
        tag,
    };
    match native.map(|native| native.kind) {
        Some(NativeStatusKind::Unknown | NativeStatusKind::Unavailable) => {
            return view(
                AgentStatusKind::Quiet,
                run.status.clone(),
                AgentTone::Quiet,
                None,
                None,
            );
        }
        Some(NativeStatusKind::Waiting) => {
            return view(
                AgentStatusKind::Waiting,
                run.status.clone(),
                AgentTone::Need,
                None,
                None,
            );
        }
        _ => {}
    }
    let (tone, outcome) = match run.state {
        BuiltinRunState::Working => {
            return view(
                AgentStatusKind::Running,
                run.status.clone(),
                AgentTone::Run,
                None,
                run.tag.clone(),
            );
        }
        BuiltinRunState::Done => (AgentTone::Done, AgentRowOutcome::Done),
        BuiltinRunState::Failed => (AgentTone::Failed, AgentRowOutcome::Failed),
        BuiltinRunState::Stopped => (AgentTone::Stopped, AgentRowOutcome::Stopped),
    };
    view(
        AgentStatusKind::Ended,
        WorkStatus {
            key: run.state.as_str().to_owned(),
            ..run.status.clone()
        },
        tone,
        Some(outcome),
        None,
    )
}
