use minicode_protocol::agent::WatchedTombstone;
use minicode_protocol::sessions::{
    Actor, ActorKind, AgentAction, AgentMessage, AgentMessageKind, AgentMessageStatus,
    HostSessionSummary, LastUserChange, LatestTurn, SessionAttentionKind, SessionStatus,
    SettingChange, SettingKind, TurnState,
};

use super::labels::harness_title;
use super::work_status::{
    BackgroundTasks, BackgroundWork, WorkStatus, background_wait_status, background_work_of,
    work_status,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentStatusFields {
    pub status: Option<SessionStatus>,
    pub needs_input: bool,
    pub attention: Option<SessionAttentionKind>,
    pub latest_turn: Option<LatestTurn>,
    pub sending: bool,
    pub background_tasks: usize,
    pub background_agents: Option<u32>,
    pub archived: bool,
    pub archived_by: Option<Actor>,
    pub archived_at: Option<i64>,
    pub last_user_change: Option<LastUserChange>,
    pub tombstone: Option<WatchedTombstone>,
}

impl AgentStatusFields {
    pub fn of_summary(row: &HostSessionSummary) -> AgentStatusFields {
        AgentStatusFields {
            status: Some(row.status),
            needs_input: row.needs_input,
            attention: row.attention.as_ref().map(|attention| attention.kind),
            latest_turn: row.latest_turn.clone(),
            sending: row.sending,
            background_tasks: row.background_tasks.unwrap_or(0) as usize,
            background_agents: row.background_agents,
            archived: row.archived,
            archived_by: row.archived_by.clone(),
            archived_at: row.archived_at,
            last_user_change: row.last_user_change.clone(),
            tombstone: None,
        }
    }

    pub fn failure_reason(&self) -> Option<String> {
        self.latest_turn
            .as_ref()
            .and_then(|turn| turn.error.clone())
    }

    pub fn background_work(&self) -> Option<BackgroundWork> {
        background_work_of(
            BackgroundTasks::Count(self.background_tasks),
            self.background_agents,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentRowOutcome {
    Done,
    Failed,
    Stopped,
    Answered,
    Archived,
    Deleted,
    Changed,
}

impl AgentRowOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentRowOutcome::Done => "done",
            AgentRowOutcome::Failed => "failed",
            AgentRowOutcome::Stopped => "stopped",
            AgentRowOutcome::Answered => "answered",
            AgentRowOutcome::Archived => "archived",
            AgentRowOutcome::Deleted => "deleted",
            AgentRowOutcome::Changed => "changed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentRowStatus {
    Running {
        tag: Option<String>,
    },
    Sending {
        label: String,
    },
    Background {
        label: String,
        working: bool,
        tag: Option<String>,
    },
    Waiting {
        label: String,
    },
    Ended {
        outcome: AgentRowOutcome,
        label: String,
        failed: bool,
    },
    Sub {
        label: String,
        waiting: bool,
    },
    None,
}

const EFFORT_SETTING_IDS: [&str; 5] = [
    "effort",
    "reasoning",
    "reasoningEffort",
    "thinking",
    "variant",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportStatus {
    pub label: String,
    pub failed: bool,
}

fn by_user(actor: Option<&Actor>) -> bool {
    actor.is_some_and(|actor| actor.kind == ActorKind::User)
}

pub fn report_status(message: &AgentMessage) -> Option<ReportStatus> {
    let shown = |label: &str, failed| {
        Some(ReportStatus {
            label: label.to_owned(),
            failed,
        })
    };
    match message.kind {
        AgentMessageKind::Notice => {
            let label = match message.action? {
                AgentAction::Configure => {
                    return agent_setting_change_label(message.change.as_slice()).map(|label| {
                        ReportStatus {
                            label,
                            failed: false,
                        }
                    });
                }
                AgentAction::Message => "Messaged by you",
                AgentAction::Archive => "Archived by you",
                AgentAction::Unarchive => "Unarchived by you",
                AgentAction::Delete => "Deleted by you",
                AgentAction::Discard => "Discarded by you",
                AgentAction::Resume => "Resumed by you",
                AgentAction::Reset | AgentAction::Unknown => return None,
            };
            shown(label, false)
        }
        AgentMessageKind::Outcome | AgentMessageKind::Attention => match message.status? {
            AgentMessageStatus::Settled if by_user(message.origin.as_ref()) => {
                shown("Answered you", false)
            }
            AgentMessageStatus::Settled => shown("Done", false),
            AgentMessageStatus::Failed => shown("Failed", true),
            AgentMessageStatus::Stopped | AgentMessageStatus::Interrupted
                if by_user(message.stopped_by.as_ref()) =>
            {
                shown("Stopped by you", false)
            }
            AgentMessageStatus::Stopped | AgentMessageStatus::Interrupted => {
                shown("Stopped", false)
            }
            AgentMessageStatus::Approval => shown("Needs approval", false),
            AgentMessageStatus::Question => shown("Has a question", false),
            AgentMessageStatus::Unknown => None,
        },
        _ => None,
    }
}

pub fn agent_setting_change_label(changes: &[SettingChange]) -> Option<String> {
    if let Some(switched) = changes
        .iter()
        .find(|change| change.kind == SettingKind::Harness)
    {
        let title = switched
            .to
            .as_deref()
            .and_then(|to| serde_json::from_value(serde_json::json!(to)).ok())
            .and_then(|harness| harness_title(&harness));
        return Some(match title {
            Some(title) => format!("Switched to {title} by you"),
            None => "Harness changed by you".to_owned(),
        });
    }
    #[derive(PartialEq)]
    enum Group {
        Kind(SettingKind),
        Effort,
    }
    let mut kinds: Vec<Group> = Vec::new();
    for change in changes {
        let group = if change.kind == SettingKind::ModelSetting
            && EFFORT_SETTING_IDS.contains(&change.key.as_deref().unwrap_or(""))
        {
            Group::Effort
        } else {
            Group::Kind(change.kind)
        };
        if !kinds.contains(&group) {
            kinds.push(group);
        }
    }
    match kinds.as_slice() {
        [] => None,
        [Group::Kind(SettingKind::Model)] => Some("Model changed by you".to_owned()),
        [Group::Effort] => Some("Effort changed by you".to_owned()),
        [Group::Kind(SettingKind::RuntimeMode)] => Some("Access changed by you".to_owned()),
        _ => Some("Settings changed by you".to_owned()),
    }
}

pub fn archived_label(by: Option<&Actor>) -> &'static str {
    match by.map_or(ActorKind::User, |actor| actor.kind) {
        ActorKind::User => "Archived by you",
        ActorKind::Daemon => "Archived automatically",
        ActorKind::Agent => "Archived by an agent",
        _ => "Archived",
    }
}

fn intervention(row: &AgentStatusFields) -> Option<(String, Option<i64>)> {
    let turn = row.latest_turn.as_ref();
    let message_at = turn.and_then(|turn| turn.last_user_input_at);
    if let Some(change) = &row.last_user_change
        && let Some(label) = agent_setting_change_label(&change.changes)
        && message_at.is_none_or(|at| change.at >= at)
    {
        return Some((label, Some(change.at)));
    }
    let by_user = turn
        .and_then(|turn| turn.provenance.as_ref())
        .is_some_and(|provenance| provenance.initiated_by.kind == ActorKind::User);
    (message_at.is_some() || by_user).then(|| ("Messaged by you".to_owned(), message_at))
}

fn ended(outcome: AgentRowOutcome, label: &str) -> AgentRowStatus {
    AgentRowStatus::Ended {
        outcome,
        label: label.to_owned(),
        failed: outcome == AgentRowOutcome::Failed,
    }
}

pub fn agent_row_status(row: &AgentStatusFields) -> AgentRowStatus {
    if row.needs_input {
        return AgentRowStatus::Waiting {
            label: if row.attention == Some(SessionAttentionKind::Question) {
                "Asking a question…"
            } else {
                "Waiting for approval…"
            }
            .to_owned(),
        };
    }
    let turn = row.latest_turn.as_ref();
    if turn.is_some_and(|turn| turn.state == TurnState::Failed) {
        return ended(AgentRowOutcome::Failed, "Failed");
    }
    if let Some(tombstone) = &row.tombstone {
        let label = if tombstone.deleted_by.kind == ActorKind::User {
            "Deleted by you"
        } else {
            "Deleted"
        };
        return ended(AgentRowOutcome::Deleted, label);
    }
    if row.archived {
        return ended(
            AgentRowOutcome::Archived,
            archived_label(row.archived_by.as_ref()),
        );
    }
    let tag = intervention(row).map(|(label, _)| label);
    if row.status == Some(SessionStatus::Running) {
        return AgentRowStatus::Running { tag };
    }
    let background = row.background_work();
    let working = background.is_some() && row.background_agents.unwrap_or(0) > 0;
    if row.sending && !working {
        return AgentRowStatus::Sending {
            label: "Sending…".to_owned(),
        };
    }
    if let Some(background) = background {
        return AgentRowStatus::Background {
            label: background_wait_status(&background).label,
            working,
            tag,
        };
    }
    if let Some(change) = &row.last_user_change
        && turn
            .and_then(|turn| turn.ended_at)
            .is_none_or(|ended_at| change.at >= ended_at)
    {
        let label = agent_setting_change_label(&change.changes)
            .unwrap_or_else(|| "Settings changed by you".to_owned());
        return ended(AgentRowOutcome::Changed, &label);
    }
    match turn.map(|turn| turn.state) {
        Some(TurnState::Settled) => {
            let by_user = turn
                .and_then(|turn| turn.provenance.as_ref())
                .is_some_and(|provenance| provenance.initiated_by.kind == ActorKind::User);
            if by_user {
                ended(AgentRowOutcome::Answered, "Answered you")
            } else {
                ended(AgentRowOutcome::Done, "Done")
            }
        }
        Some(TurnState::Stopped | TurnState::Interrupted) => {
            let by_user = turn
                .and_then(|turn| turn.stopped_by.as_ref())
                .is_some_and(|actor| actor.kind == ActorKind::User);
            ended(
                AgentRowOutcome::Stopped,
                if by_user { "Stopped by you" } else { "Stopped" },
            )
        }
        _ if row.status == Some(SessionStatus::Interrupted) => {
            ended(AgentRowOutcome::Stopped, "Stopped")
        }
        _ => AgentRowStatus::None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentRowTime {
    pub at: Option<i64>,
    pub worked_ms: Option<i64>,
}

pub fn agent_row_time(row: &AgentStatusFields, created_at: Option<i64>) -> AgentRowTime {
    let at = |at: Option<i64>| AgentRowTime {
        at,
        worked_ms: None,
    };
    let turn = row.latest_turn.as_ref();
    match agent_row_status(row) {
        AgentRowStatus::None | AgentRowStatus::Sending { .. } => AgentRowTime::default(),
        AgentRowStatus::Ended {
            outcome: AgentRowOutcome::Deleted,
            ..
        } => at(row.tombstone.as_ref().map(|tombstone| tombstone.deleted_at)),
        AgentRowStatus::Ended {
            outcome: AgentRowOutcome::Archived,
            ..
        } => at(row.archived_at),
        AgentRowStatus::Ended {
            outcome: AgentRowOutcome::Changed,
            ..
        } => at(row.last_user_change.as_ref().map(|change| change.at)),
        AgentRowStatus::Ended { .. } => match turn.and_then(|turn| turn.ended_at) {
            None => AgentRowTime::default(),
            Some(ended_at) => AgentRowTime {
                at: Some(ended_at),
                worked_ms: turn
                    .and_then(|turn| turn.started_at)
                    .filter(|started_at| ended_at >= *started_at)
                    .map(|started_at| ended_at - started_at),
            },
        },
        status => match matches!(status, AgentRowStatus::Running { .. })
            .then(|| intervention(row))
            .flatten()
        {
            Some((_, action_at)) => at(action_at),
            None => at(match turn {
                Some(turn) => turn.started_at,
                None => created_at,
            }),
        },
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FollowedAgentStatus {
    pub turn: Option<WorkStatus>,
    pub background: Option<BackgroundWork>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentLiveStatus {
    pub state: AgentRowStatus,
    pub work: WorkStatus,
}

fn still(key: &str, label: &str) -> WorkStatus {
    WorkStatus {
        key: key.to_owned(),
        label: label.to_owned(),
        live: false,
        wave: false,
    }
}

pub fn agent_live_status(
    row: &AgentStatusFields,
    followed: Option<&FollowedAgentStatus>,
) -> AgentLiveStatus {
    let state = agent_row_status(row);
    let work = match &state {
        AgentRowStatus::Running { .. } => match followed.and_then(|followed| followed.turn.clone())
        {
            Some(turn) => WorkStatus { live: true, ..turn },
            None => work_status(&[], true, false, None),
        },
        AgentRowStatus::Background { .. } => {
            let work = followed
                .and_then(|followed| followed.background.clone())
                .or_else(|| row.background_work())
                .expect("a background row has background work");
            background_wait_status(&work)
        }
        AgentRowStatus::Waiting { label } => still("needs", label),
        AgentRowStatus::Sending { label } => still("sending", label),
        AgentRowStatus::Ended { outcome, label, .. } => still(outcome.as_str(), label),
        AgentRowStatus::Sub { label, .. } => still("sub", label),
        AgentRowStatus::None => still("idle", ""),
    };
    AgentLiveStatus { state, work }
}
