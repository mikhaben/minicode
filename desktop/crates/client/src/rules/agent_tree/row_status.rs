use std::collections::{HashMap, HashSet};

use minicode_protocol::agent::{ActiveSession, WatchedRow};
use minicode_protocol::sessions::{HostSessionSummary, SessionStatus};

use super::{ActiveAgentCounts, ActiveAgentKind, AgentTreeRow, active_agent_kind};
use crate::rules::session_list::{SessionRowStatus, session_row_status_with_agents};
use crate::rules::stop_all::MAX_AGENT_DEPTH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowAgentStatus {
    pub status: SessionRowStatus,
    pub running: u32,
    pub counts: ActiveAgentCounts,
}

#[derive(Clone, Copy, Debug)]
struct NodeFlags {
    needs_input: bool,
    working: bool,
    sending: bool,
    busy: bool,
    active: Option<ActiveAgentKind>,
}

impl NodeFlags {
    fn from_fields(
        status: Option<SessionStatus>,
        needs_input: bool,
        sending: bool,
        background_tasks: usize,
        background_agents: Option<u32>,
    ) -> Self {
        let working = status == Some(SessionStatus::Running) || background_agents.unwrap_or(0) > 0;
        let busy = working || sending || background_tasks > 0;
        let active = active_agent_kind(
            status,
            needs_input,
            sending,
            background_tasks,
            background_agents,
        );
        Self {
            needs_input,
            working,
            sending,
            busy,
            active,
        }
    }

    fn of_summary(row: &HostSessionSummary) -> Self {
        Self::from_fields(
            Some(row.status),
            row.needs_input,
            row.sending,
            row.background_tasks.unwrap_or(0) as usize,
            row.background_agents,
        )
    }

    fn of_watched(row: &WatchedRow) -> Self {
        Self::from_fields(
            Some(row.status),
            row.needs_input,
            row.sending,
            row.background_tasks.unwrap_or(0) as usize,
            row.background_agents,
        )
    }

    fn of_agent(row: &AgentTreeRow) -> Self {
        Self::from_fields(
            row.fields.status,
            row.fields.needs_input,
            row.fields.sending,
            row.fields.background_tasks,
            row.fields.background_agents,
        )
    }
}

struct StatusNode {
    id: String,
    parent: Option<String>,
    flags: NodeFlags,
}

pub struct RowStatusTree {
    nodes: Vec<StatusNode>,
    children: HashMap<String, Vec<usize>>,
    counted_active: HashMap<String, ActiveAgentCounts>,
    extras: HashMap<String, Vec<StatusNode>>,
}

#[derive(Default)]
struct FlagRollup {
    needs: bool,
    working: bool,
    busy: bool,
}

impl FlagRollup {
    fn record(&mut self, flags: NodeFlags) {
        self.needs |= flags.needs_input;
        self.working |= flags.working || flags.sending;
        self.busy |= flags.busy;
    }

    fn combine(self, own: SessionRowStatus) -> SessionRowStatus {
        let aggregate = if own == SessionRowStatus::Needs || self.needs {
            SessionRowStatus::Needs
        } else if own == SessionRowStatus::Working || self.working {
            SessionRowStatus::Working
        } else if own == SessionRowStatus::Sending {
            SessionRowStatus::Sending
        } else if own == SessionRowStatus::Background || self.busy {
            SessionRowStatus::Background
        } else {
            own
        };
        match (own, aggregate) {
            (_, SessionRowStatus::Needs) => SessionRowStatus::Needs,
            (
                SessionRowStatus::Working | SessionRowStatus::Sending | SessionRowStatus::Failed,
                _,
            ) => own,
            (_, SessionRowStatus::Working | SessionRowStatus::Background) => {
                SessionRowStatus::Background
            }
            _ => own,
        }
    }
}

impl RowStatusTree {
    pub fn new(
        sessions: &[&HostSessionSummary],
        activity: &[ActiveSession],
        extras: &HashMap<String, Vec<AgentTreeRow>>,
    ) -> RowStatusTree {
        let active_by_id: HashMap<&str, &ActiveSession> = if activity.is_empty() {
            HashMap::new()
        } else {
            activity.iter().map(|row| (row.id.as_str(), row)).collect()
        };
        let mut nodes = Vec::with_capacity(sessions.len() + activity.len());
        let mut known: HashSet<&str> = if activity.is_empty() {
            HashSet::new()
        } else {
            HashSet::with_capacity(sessions.len())
        };
        for session in sessions {
            if !activity.is_empty() {
                known.insert(session.id.as_str());
            }
            let (parent, flags) = match active_by_id.get(session.id.as_str()) {
                Some(active) if active.revision > session.revision => (
                    active.row.parent_session_id.clone(),
                    NodeFlags::of_watched(&active.row),
                ),
                _ => (
                    session.parent_session_id.clone(),
                    NodeFlags::of_summary(session),
                ),
            };
            nodes.push(StatusNode {
                id: session.id.clone(),
                parent,
                flags,
            });
        }
        for active in activity {
            if !known.contains(active.id.as_str()) {
                nodes.push(StatusNode {
                    id: active.id.clone(),
                    parent: active.row.parent_session_id.clone(),
                    flags: NodeFlags::of_watched(&active.row),
                });
            }
        }
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(parent) = &node.parent {
                children.entry(parent.clone()).or_default().push(index);
            }
        }
        let compact_extras: HashMap<String, Vec<StatusNode>> = extras
            .iter()
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(owner, rows)| {
                let compact = rows
                    .iter()
                    .map(|row| StatusNode {
                        id: row.id.clone(),
                        parent: row.parent_session_id.clone(),
                        flags: NodeFlags::of_agent(row),
                    })
                    .collect();
                (owner.clone(), compact)
            })
            .collect();
        let mut counted_active: HashMap<String, ActiveAgentCounts> = HashMap::new();
        let mut by_id: HashMap<&str, (Option<&str>, NodeFlags)> =
            HashMap::with_capacity(nodes.len());
        for node in &nodes {
            by_id.insert(node.id.as_str(), (node.parent.as_deref(), node.flags));
        }
        for node in compact_extras.values().flatten() {
            by_id.insert(node.id.as_str(), (node.parent.as_deref(), node.flags));
        }
        for (parent, flags) in by_id.into_values() {
            if let Some(kind) = flags.active
                && let Some(parent) = parent
            {
                counted_active
                    .entry(parent.to_owned())
                    .or_default()
                    .record(kind);
            }
        }
        RowStatusTree {
            nodes,
            children,
            counted_active,
            extras: compact_extras,
        }
    }

    pub fn row_status(&self, session: &HostSessionSummary) -> RowAgentStatus {
        let counts = self
            .counted_active
            .get(&session.id)
            .copied()
            .unwrap_or_default()
            .with_running(session.running_subagents.unwrap_or(0));
        let running = counts.total();
        let own = session_row_status_with_agents(session, counts.running + counts.sending);
        if own == SessionRowStatus::Needs {
            return RowAgentStatus {
                status: SessionRowStatus::Needs,
                running,
                counts,
            };
        }
        let extra = self.extras.get(&session.id).map(Vec::as_slice);
        let rollup = match extra {
            None => self.rollup_base(&session.id),
            Some(extra) => self.rollup_with_extra(&session.id, extra),
        };
        RowAgentStatus {
            status: rollup.combine(own),
            running,
            counts,
        }
    }

    fn rollup_base(&self, root_id: &str) -> FlagRollup {
        let Some(direct) = self.children.get(root_id) else {
            return FlagRollup::default();
        };
        let mut rollup = FlagRollup::default();
        let mut seen: HashSet<&str> = HashSet::from([root_id]);
        let mut level: Vec<&str> = Vec::with_capacity(direct.len());
        for &index in direct {
            let child = &self.nodes[index];
            if seen.insert(child.id.as_str()) {
                rollup.record(child.flags);
                if rollup.needs {
                    return rollup;
                }
                level.push(child.id.as_str());
            }
        }
        for _ in 1..MAX_AGENT_DEPTH {
            if level.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for id in level {
                let Some(kids) = self.children.get(id) else {
                    continue;
                };
                for &index in kids {
                    let child = &self.nodes[index];
                    if seen.insert(child.id.as_str()) {
                        rollup.record(child.flags);
                        if rollup.needs {
                            return rollup;
                        }
                        next.push(child.id.as_str());
                    }
                }
            }
            level = next;
        }
        rollup
    }

    fn rollup_with_extra(&self, root_id: &str, extra: &[StatusNode]) -> FlagRollup {
        let mut rollup = FlagRollup::default();
        let mut extra_by_id: HashMap<&str, &StatusNode> = HashMap::with_capacity(extra.len());
        for node in extra {
            extra_by_id.insert(node.id.as_str(), node);
        }
        for (&id, node) in &extra_by_id {
            if id != root_id {
                rollup.record(node.flags);
                if rollup.needs {
                    return rollup;
                }
            }
        }
        let mut extra_children: HashMap<&str, Vec<&StatusNode>> = HashMap::new();
        for &node in extra_by_id.values() {
            if let Some(parent) = node.parent.as_deref() {
                extra_children.entry(parent).or_default().push(node);
            }
        }
        let mut seen: HashSet<&str> = HashSet::from([root_id]);
        let mut level: Vec<&str> = vec![root_id];
        for _ in 0..MAX_AGENT_DEPTH {
            if level.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for id in level {
                if let Some(kids) = self.children.get(id) {
                    for &index in kids {
                        let child = &self.nodes[index];
                        if extra_by_id.contains_key(child.id.as_str()) {
                            continue;
                        }
                        if seen.insert(child.id.as_str()) {
                            rollup.record(child.flags);
                            if rollup.needs {
                                return rollup;
                            }
                            next.push(child.id.as_str());
                        }
                    }
                }
                if let Some(kids) = extra_children.get(id) {
                    for &child in kids {
                        if seen.insert(child.id.as_str()) {
                            rollup.record(child.flags);
                            if rollup.needs {
                                return rollup;
                            }
                            next.push(child.id.as_str());
                        }
                    }
                }
            }
            level = next;
        }
        rollup
    }
}

struct BorrowedNode<'a> {
    id: &'a str,
    parent: Option<&'a str>,
    flags: NodeFlags,
}

pub fn row_statuses(
    sessions: &[&HostSessionSummary],
    activity: &[ActiveSession],
    extras: &HashMap<String, Vec<AgentTreeRow>>,
) -> Vec<RowAgentStatus> {
    let active_by_id: HashMap<&str, &ActiveSession> = if activity.is_empty() {
        HashMap::new()
    } else {
        activity.iter().map(|row| (row.id.as_str(), row)).collect()
    };
    let mut nodes: Vec<BorrowedNode<'_>> = Vec::with_capacity(sessions.len() + activity.len());
    let mut known: HashSet<&str> = if activity.is_empty() {
        HashSet::new()
    } else {
        HashSet::with_capacity(sessions.len())
    };
    for session in sessions {
        if !activity.is_empty() {
            known.insert(session.id.as_str());
        }
        let (parent, flags) = match active_by_id.get(session.id.as_str()) {
            Some(active) if active.revision > session.revision => (
                active.row.parent_session_id.as_deref(),
                NodeFlags::of_watched(&active.row),
            ),
            _ => (
                session.parent_session_id.as_deref(),
                NodeFlags::of_summary(session),
            ),
        };
        nodes.push(BorrowedNode {
            id: session.id.as_str(),
            parent,
            flags,
        });
    }
    for active in activity {
        if !known.contains(active.id.as_str()) {
            nodes.push(BorrowedNode {
                id: active.id.as_str(),
                parent: active.row.parent_session_id.as_deref(),
                flags: NodeFlags::of_watched(&active.row),
            });
        }
    }
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(index);
        }
    }
    let has_extras = extras.values().any(|rows| !rows.is_empty());
    let mut counted_active: HashMap<&str, ActiveAgentCounts> = HashMap::new();
    let mut by_id: HashMap<&str, (Option<&str>, NodeFlags)> = HashMap::with_capacity(nodes.len());
    for node in &nodes {
        by_id.insert(node.id, (node.parent, node.flags));
    }
    if has_extras {
        for row in extras.values().flatten() {
            by_id.insert(
                row.id.as_str(),
                (row.parent_session_id.as_deref(), NodeFlags::of_agent(row)),
            );
        }
    }
    for (parent, flags) in by_id.into_values() {
        if let Some(kind) = flags.active
            && let Some(parent) = parent
        {
            counted_active.entry(parent).or_default().record(kind);
        }
    }
    sessions
        .iter()
        .map(|session| {
            let root_id = session.id.as_str();
            let counts = counted_active
                .get(root_id)
                .copied()
                .unwrap_or_default()
                .with_running(session.running_subagents.unwrap_or(0));
            let running = counts.total();
            let own = session_row_status_with_agents(session, counts.running + counts.sending);
            if own == SessionRowStatus::Needs {
                return RowAgentStatus {
                    status: SessionRowStatus::Needs,
                    running,
                    counts,
                };
            }
            let extra = if has_extras {
                extras
                    .get(root_id)
                    .filter(|rows| !rows.is_empty())
                    .map(Vec::as_slice)
            } else {
                None
            };
            let rollup = match extra {
                None => rollup_borrowed_base(&nodes, &children, root_id),
                Some(extra) => rollup_borrowed_extra(&nodes, &children, root_id, extra),
            };
            RowAgentStatus {
                status: rollup.combine(own),
                running,
                counts,
            }
        })
        .collect()
}

fn rollup_borrowed_base(
    nodes: &[BorrowedNode<'_>],
    children: &HashMap<&str, Vec<usize>>,
    root_id: &str,
) -> FlagRollup {
    let Some(direct) = children.get(root_id) else {
        return FlagRollup::default();
    };
    let mut rollup = FlagRollup::default();
    let mut seen: HashSet<&str> = HashSet::from([root_id]);
    let mut level: Vec<&str> = Vec::with_capacity(direct.len());
    for &index in direct {
        let child = &nodes[index];
        if seen.insert(child.id) {
            rollup.record(child.flags);
            if rollup.needs {
                return rollup;
            }
            level.push(child.id);
        }
    }
    for _ in 1..MAX_AGENT_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for id in level {
            let Some(kids) = children.get(id) else {
                continue;
            };
            for &index in kids {
                let child = &nodes[index];
                if seen.insert(child.id) {
                    rollup.record(child.flags);
                    if rollup.needs {
                        return rollup;
                    }
                    next.push(child.id);
                }
            }
        }
        level = next;
    }
    rollup
}

fn rollup_borrowed_extra(
    nodes: &[BorrowedNode<'_>],
    children: &HashMap<&str, Vec<usize>>,
    root_id: &str,
    extra: &[AgentTreeRow],
) -> FlagRollup {
    let mut rollup = FlagRollup::default();
    let mut extra_by_id: HashMap<&str, (Option<&str>, NodeFlags)> =
        HashMap::with_capacity(extra.len());
    for row in extra {
        extra_by_id.insert(
            row.id.as_str(),
            (row.parent_session_id.as_deref(), NodeFlags::of_agent(row)),
        );
    }
    for (&id, &(_, flags)) in &extra_by_id {
        if id != root_id {
            rollup.record(flags);
            if rollup.needs {
                return rollup;
            }
        }
    }
    let mut extra_children: HashMap<&str, Vec<(&str, NodeFlags)>> = HashMap::new();
    for (&id, &(parent, flags)) in &extra_by_id {
        if let Some(parent) = parent {
            extra_children.entry(parent).or_default().push((id, flags));
        }
    }
    let mut seen: HashSet<&str> = HashSet::from([root_id]);
    let mut level: Vec<&str> = vec![root_id];
    for _ in 0..MAX_AGENT_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for id in level {
            if let Some(kids) = children.get(id) {
                for &index in kids {
                    let child = &nodes[index];
                    if extra_by_id.contains_key(child.id) {
                        continue;
                    }
                    if seen.insert(child.id) {
                        rollup.record(child.flags);
                        if rollup.needs {
                            return rollup;
                        }
                        next.push(child.id);
                    }
                }
            }
            if let Some(kids) = extra_children.get(id) {
                for &(child_id, flags) in kids {
                    if seen.insert(child_id) {
                        rollup.record(flags);
                        if rollup.needs {
                            return rollup;
                        }
                        next.push(child_id);
                    }
                }
            }
        }
        level = next;
    }
    rollup
}
