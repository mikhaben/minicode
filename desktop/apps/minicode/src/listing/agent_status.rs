use std::borrow::Cow;

use super::*;
use minicode_app_client::rules::agent_tree::{
    ActiveAgentCounts, AgentTreeRow, RowAgentStatus, row_statuses,
};
use minicode_app_client::rules::session_list::{
    RowIndicatorKind, SessionRowIndicator, session_row_indicator,
};
use minicode_app_client::rules::work_hold::{
    WorkEntry, WorkHolds, hold_work, is_work_over, keeps_working_place,
};
use minicode_connection::minicode_protocol::agent::ActiveSession;

#[derive(Clone, Copy)]
pub(super) struct RowFacts {
    pub priority: PriorityFacts,
    pub placed: PriorityFacts,
    pub status: SessionRowStatus,
    pub agents: u32,
    pub agent_counts: ActiveAgentCounts,
}

pub(super) fn works_on(
    session: &HostSessionSummary,
    status: SessionRowStatus,
    agents: ActiveAgentCounts,
) -> Option<RowIndicatorKind> {
    if status != SessionRowStatus::Needs || session.needs_input || session.open_ask.is_none() {
        None
    } else if agents.running > 0
        || agents.sending > 0
        || is_session_working(session)
        || session.sending
    {
        Some(RowIndicatorKind::Working)
    } else {
        (agents.background > 0 || is_session_busy(session, false))
            .then_some(RowIndicatorKind::Background)
    }
}

pub(super) fn row_indicator(
    status: SessionRowStatus,
    agents: ActiveAgentCounts,
    draft: bool,
) -> SessionRowIndicator {
    match status {
        SessionRowStatus::Background if !agents.is_empty() => SessionRowIndicator {
            kind: RowIndicatorKind::Background,
            label: Some(format!("{} background...", agents.total())),
        },
        SessionRowStatus::Sending | SessionRowStatus::Failed => {
            session_row_indicator(status, 0, draft)
        }
        _ => session_row_indicator(status, agents.total(), draft),
    }
}

fn priority_facts_vec(
    sessions: &[&HostSessionSummary],
    active: Option<&str>,
    extras: &HashMap<String, Vec<AgentTreeRow>>,
    activity: &[ActiveSession],
) -> Vec<RowFacts> {
    row_statuses(sessions, activity, extras)
        .into_iter()
        .zip(sessions.iter())
        .map(
            |(
                RowAgentStatus {
                    status,
                    running,
                    counts,
                },
                session,
            )| {
                let priority = PriorityFacts {
                    needs_approval: status == SessionRowStatus::Needs,
                    busy: matches!(
                        status,
                        SessionRowStatus::Working
                            | SessionRowStatus::Sending
                            | SessionRowStatus::Background
                    ),
                    done: is_unseen(session) && active != Some(session.id.as_str()),
                };
                RowFacts {
                    status,
                    agents: running,
                    agent_counts: counts,
                    priority,
                    placed: priority,
                }
            },
        )
        .collect()
}

pub(super) fn facts_by_id<'a>(
    listed: &'a [Cow<'a, HostSessionSummary>],
    facts: &[RowFacts],
) -> HashMap<&'a str, RowFacts> {
    listed
        .iter()
        .zip(facts.iter().copied())
        .map(|(session, facts)| (session.id.as_str(), facts))
        .collect()
}

pub(super) fn priorities_for(
    shown: &[&HostSessionSummary],
    facts: &HashMap<&str, RowFacts>,
) -> Priorities {
    shown
        .iter()
        .map(|session| {
            let priority = session_priority(session, facts[session.id.as_str()].placed);
            (session.id.clone(), priority)
        })
        .collect()
}

pub struct PreparedListing<'a> {
    pub(super) listed: Vec<Cow<'a, HostSessionSummary>>,
    pub(super) facts: Vec<RowFacts>,
    pub(super) roots: Vec<usize>,
    pub(super) live: Priorities,
    holds: WorkHolds,
}

fn hold_places(facts: &mut [RowFacts], tree: &[&HostSessionSummary], holds: &WorkHolds) {
    for (facts, session) in facts.iter_mut().zip(tree) {
        if keeps_working_place(holds, &session.id) {
            facts.placed = PriorityFacts {
                needs_approval: false,
                busy: true,
                done: false,
            };
        }
    }
}

impl PreparedListing<'_> {
    pub fn hold_work(&mut self, previous: &WorkHolds, now: i64) -> WorkHolds {
        let tree: Vec<&HostSessionSummary> = self.listed.iter().map(Cow::as_ref).collect();
        let entries: Vec<WorkEntry> = tree
            .iter()
            .zip(&self.facts)
            .map(|(session, facts)| WorkEntry {
                key: &session.id,
                status: facts.status,
                over: is_work_over(session),
            })
            .collect();
        self.holds = hold_work(&entries, previous, now);
        hold_places(&mut self.facts, &tree, &self.holds);
        for (session, facts) in tree.iter().zip(&self.facts) {
            if let Some(priority) = self.live.get_mut(&session.id) {
                *priority = session_priority(session, facts.placed);
            }
        }
        self.holds.clone()
    }

    pub fn take_live(&mut self) -> Priorities {
        std::mem::take(&mut self.live)
    }
}

fn listed<'a>(list: &'a SessionList, machine: &MachineScope) -> Vec<Cow<'a, HostSessionSummary>> {
    let activity = list.active_sessions(machine);
    let by_id: HashMap<&str, _> = if activity.is_empty() {
        HashMap::new()
    } else {
        activity.iter().map(|row| (row.id.as_str(), row)).collect()
    };
    list.projects()
        .iter()
        .filter(|project| machine.shows(project.env.as_deref()))
        .flat_map(|project| {
            project.rows.iter().map(|session| {
                let newer = by_id
                    .get(session.id.as_str())
                    .filter(|active| active.revision > session.revision);
                let local_send = list.local_sends.contains_key(&session.id);
                if session.cwd == project.cwd && newer.is_none() && (!local_send || session.sending)
                {
                    return Cow::Borrowed(session);
                }
                let mut summary = HostSessionSummary {
                    cwd: project.cwd.clone(),
                    ..session.clone()
                };
                if let Some(active) = newer {
                    let row = &active.row;
                    summary.revision = active.revision;
                    summary.status = row.status;
                    summary.needs_input = row.needs_input;
                    summary.attention = row.attention.clone();
                    summary.parent_session_id = row.parent_session_id.clone();
                    summary.latest_turn = row.latest_turn.clone();
                    summary.background_tasks = row.background_tasks;
                    summary.background_agents = row.background_agents;
                    summary.sending = row.sending;
                }
                summary.sending |= local_send;
                gpui::frame_stats::count("listing summaries copied");
                Cow::Owned(summary)
            })
        })
        .collect()
}

pub(super) fn machine_facts<'a>(
    list: &'a SessionList,
    machine: &MachineScope,
    active: Option<&str>,
    prepared: Option<&PreparedListing>,
) -> (Vec<Cow<'a, HostSessionSummary>>, Vec<RowFacts>) {
    let listed = listed(list, machine);
    let tree: Vec<&HostSessionSummary> = listed.iter().map(Cow::as_ref).collect();
    let activity = list.active_sessions(machine);
    let mut facts = priority_facts_vec(&tree, active, list.operator_extras(), &activity);
    if let Some(prepared) = prepared {
        hold_places(&mut facts, &tree, &prepared.holds);
    }
    (listed, facts)
}

pub fn prepare_live<'a>(list: &'a SessionList, active: Option<&str>) -> PreparedListing<'a> {
    let listed = listed(list, &MachineScope::All);
    let tree: Vec<&HostSessionSummary> = listed.iter().map(Cow::as_ref).collect();
    let activity = list.active_sessions(&MachineScope::All);
    let facts = priority_facts_vec(&tree, active, list.operator_extras(), &activity);
    let indices: Vec<usize> = (0..tree.len()).collect();
    let roots: Vec<usize> = flat_list_roots(&indices, &tree, |&index| tree[index])
        .into_iter()
        .copied()
        .collect();
    let live: Priorities = roots
        .iter()
        .copied()
        .filter(|&index| keeps_archive(tree[index], false))
        .map(|index| {
            let session = tree[index];
            let priority = session_priority(session, facts[index].priority);
            (session.id.clone(), priority)
        })
        .collect();
    PreparedListing {
        listed,
        facts,
        roots,
        live,
        holds: WorkHolds::new(),
    }
}
