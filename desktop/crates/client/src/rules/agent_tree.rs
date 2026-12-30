use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use minicode_protocol::HarnessId;
use minicode_protocol::agent::{ActiveSession, WatchRelation, WatchedRow, WatchedSession};
use minicode_protocol::sessions::{
    HostSession, HostSessionSummary, SessionAttentionKind, SessionStatus,
};

use super::agent_rows::{AgentRowStatus, AgentStatusFields, FollowedAgentStatus, agent_row_status};
use super::appearance::session_mascot;
use super::session_list::{AGENT_PRIORITY, SessionRowStatus};
use super::session_turns::{Turn, group_turns, session_background};
use super::stop_all::MAX_AGENT_DEPTH;
use super::turn_items::turn_work_status;

pub const SUB_AGENT_ASKING: &str = "Sub-agent asking\u{2026}";
pub const SUB_AGENT_APPROVAL: &str = "Sub-agent waiting for approval\u{2026}";
pub const SUB_AGENT_WORKING: &str = "Sub-agent working\u{2026}";
pub const SUB_AGENT_BACKGROUND: &str = "Sub-agent in background\u{2026}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveAgentKind {
    Running,
    Sending,
    Background,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActiveAgentCounts {
    pub running: u32,
    pub sending: u32,
    pub background: u32,
}

impl ActiveAgentCounts {
    pub fn total(self) -> u32 {
        self.running + self.sending + self.background
    }

    pub fn is_empty(self) -> bool {
        self.total() == 0
    }

    pub fn record(&mut self, kind: ActiveAgentKind) {
        match kind {
            ActiveAgentKind::Running => self.running += 1,
            ActiveAgentKind::Sending => self.sending += 1,
            ActiveAgentKind::Background => self.background += 1,
        }
    }

    pub fn with_running(mut self, extra: u32) -> Self {
        self.running += extra;
        self
    }

    pub fn breakdown(self) -> Option<String> {
        let mut parts = Vec::new();
        if self.running > 0 {
            parts.push(format!("{} running", self.running));
        }
        if self.sending > 0 {
            parts.push(format!("{} sending", self.sending));
        }
        if self.background > 0 {
            parts.push(format!("{} background", self.background));
        }
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

pub fn active_agent_kind(
    status: Option<SessionStatus>,
    needs_input: bool,
    sending: bool,
    background_tasks: usize,
    background_agents: Option<u32>,
) -> Option<ActiveAgentKind> {
    if needs_input {
        return None;
    }
    if status == Some(SessionStatus::Running) || background_agents.unwrap_or(0) > 0 {
        Some(ActiveAgentKind::Running)
    } else if sending {
        Some(ActiveAgentKind::Sending)
    } else if background_tasks > 0 {
        Some(ActiveAgentKind::Background)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentTreeRow {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub parent_session_id: Option<String>,
    pub mascot: Option<String>,
    pub cwd: String,
    pub project_id: Option<String>,
    pub harness: Option<HarnessId>,
    pub fields: AgentStatusFields,
}

impl AgentTreeRow {
    pub fn of_summary(id: String, row: &HostSessionSummary) -> AgentTreeRow {
        AgentTreeRow {
            id,
            title: row.title.clone(),
            created_at: row.created_at,
            parent_session_id: row.parent_session_id.clone(),
            mascot: session_mascot(&row.attributes).map(str::to_owned),
            cwd: row.cwd.clone(),
            project_id: Some(row.project_id.clone()),
            harness: Some(row.harness),
            fields: AgentStatusFields::of_summary(row),
        }
    }

    pub fn of_watched(id: String, row: &WatchedRow, cwd: String) -> AgentTreeRow {
        AgentTreeRow {
            id,
            title: row.title.clone(),
            created_at: row.created_at,
            parent_session_id: row.parent_session_id.clone(),
            mascot: session_mascot(&row.attributes).map(str::to_owned),
            cwd,
            project_id: Some(row.project_id.clone()),
            harness: row.harness,
            fields: AgentStatusFields {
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
            },
        }
    }

    pub fn is_tombstone(&self) -> bool {
        self.fields.tombstone.is_some()
    }

    pub fn is_working(&self) -> bool {
        self.fields.status == Some(SessionStatus::Running)
            || self.fields.background_agents.unwrap_or(0) > 0
    }

    pub fn is_busy(&self) -> bool {
        self.is_working() || self.fields.sending || self.fields.background_tasks > 0
    }

    pub fn active_kind(&self) -> Option<ActiveAgentKind> {
        active_agent_kind(
            self.fields.status,
            self.fields.needs_input,
            self.fields.sending,
            self.fields.background_tasks,
            self.fields.background_agents,
        )
    }
}

fn by_creation(a: &AgentTreeRow, b: &AgentTreeRow) -> Ordering {
    a.created_at
        .cmp(&b.created_at)
        .then_with(|| a.id.cmp(&b.id))
}

pub fn with_active_agents(
    sessions: &[&HostSessionSummary],
    active: &[ActiveSession],
) -> Vec<AgentTreeRow> {
    let summaries = super::session_list::with_session_activity(sessions, active);
    let mut rows: Vec<_> = summaries
        .iter()
        .map(|row| AgentTreeRow::of_summary(row.id.clone(), row))
        .collect();
    let known: HashSet<_> = rows.iter().map(|row| row.id.clone()).collect();
    rows.extend(
        active
            .iter()
            .filter(|row| !known.contains(&row.id))
            .map(|row| AgentTreeRow::of_watched(row.id.clone(), &row.row, String::new())),
    );
    rows
}

pub fn children_of<'a>(
    rows: &'a [AgentTreeRow],
    parent_id: &str,
    order: Option<&[String]>,
) -> Vec<&'a AgentTreeRow> {
    let mut children: Vec<&AgentTreeRow> = rows
        .iter()
        .filter(|row| row.parent_session_id.as_deref() == Some(parent_id))
        .collect();
    children.sort_by(|a, b| by_creation(a, b));
    if let Some(order) = order {
        let rank: HashMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect();
        let at = |row: &AgentTreeRow| rank.get(row.id.as_str()).copied().unwrap_or(usize::MAX);
        children.sort_by(|a, b| at(a).cmp(&at(b)).then_with(|| by_creation(a, b)));
    }
    children
}

pub const CHAIN_SEPARATOR: &str = " \u{203a} ";

pub fn chain_label(rows: &[AgentTreeRow], root_id: &str, session_id: &str) -> String {
    let by_id: HashMap<&str, &AgentTreeRow> =
        rows.iter().map(|row| (row.id.as_str(), row)).collect();
    let Some(own) = by_id.get(session_id).copied() else {
        return String::new();
    };
    let mut chain: Vec<&AgentTreeRow> = Vec::new();
    let mut row = Some(own);
    while let Some(current) = row.filter(|_| chain.len() < MAX_AGENT_DEPTH) {
        chain.insert(0, current);
        if current.parent_session_id.as_deref() == Some(root_id) {
            return chain
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>()
                .join(CHAIN_SEPARATOR);
        }
        row = by_id
            .get(current.parent_session_id.as_deref().unwrap_or_default())
            .copied();
    }
    own.title.clone()
}

pub fn descendants_of<'a>(rows: &'a [AgentTreeRow], root_id: &str) -> Vec<&'a AgentTreeRow> {
    let mut by_parent: HashMap<&str, Vec<&AgentTreeRow>> = HashMap::new();
    for row in rows {
        if let Some(parent) = row.parent_session_id.as_deref() {
            by_parent.entry(parent).or_default().push(row);
        }
    }
    let mut seen: HashSet<&str> = HashSet::from([root_id]);
    let mut found = Vec::new();
    let mut level = vec![root_id];
    for _ in 0..MAX_AGENT_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for id in level {
            let Some(children) = by_parent.get_mut(id) else {
                continue;
            };
            if children.len() > 1 {
                children.sort_by(|a, b| by_creation(a, b));
            }
            for &child in children.iter() {
                if seen.insert(child.id.as_str()) {
                    next.push(child.id.as_str());
                    found.push(child);
                }
            }
        }
        level = next;
    }
    found
}

pub fn aggregate_row_status(
    rows: &[AgentTreeRow],
    root_id: &str,
    extra: &[String],
    own: SessionRowStatus,
) -> SessionRowStatus {
    aggregate_members(descendants_of(rows, root_id), rows, root_id, extra, own)
}

fn aggregate_members<'a>(
    mut members: Vec<&'a AgentTreeRow>,
    rows: &'a [AgentTreeRow],
    root_id: &str,
    extra: &[String],
    own: SessionRowStatus,
) -> SessionRowStatus {
    for id in extra {
        if id != root_id
            && !members.iter().any(|row| row.id == *id)
            && let Some(row) = rows.iter().find(|row| row.id == *id)
        {
            members.push(row);
        }
    }
    if own == SessionRowStatus::Needs || members.iter().any(|row| row.fields.needs_input) {
        SessionRowStatus::Needs
    } else if own == SessionRowStatus::Working
        || members
            .iter()
            .any(|row| row.is_working() || row.fields.sending)
    {
        SessionRowStatus::Working
    } else if own == SessionRowStatus::Sending {
        SessionRowStatus::Sending
    } else if own == SessionRowStatus::Background || members.iter().any(|row| row.is_busy()) {
        SessionRowStatus::Background
    } else {
        own
    }
}

mod row_status;
pub use row_status::{RowAgentStatus, RowStatusTree, row_statuses};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubAgentStatus {
    Needs { label: &'static str },
    Working,
    Background,
}

pub fn sub_agent_status(below: &[&AgentTreeRow]) -> Option<SubAgentStatus> {
    if let Some(waiting) = below.iter().find(|row| row.fields.needs_input) {
        let question = waiting.fields.attention == Some(SessionAttentionKind::Question);
        return Some(SubAgentStatus::Needs {
            label: if question {
                SUB_AGENT_ASKING
            } else {
                SUB_AGENT_APPROVAL
            },
        });
    }
    if below
        .iter()
        .any(|row| row.is_working() || row.fields.sending)
    {
        return Some(SubAgentStatus::Working);
    }
    below
        .iter()
        .any(|row| row.is_busy())
        .then_some(SubAgentStatus::Background)
}

pub fn overview_agent_status(agent: &AgentTreeRow, below: &[&AgentTreeRow]) -> AgentRowStatus {
    let own = agent_row_status(&agent.fields);
    if agent.is_tombstone() || agent.fields.archived {
        return own;
    }
    if matches!(
        own,
        AgentRowStatus::Waiting { .. }
            | AgentRowStatus::Running { .. }
            | AgentRowStatus::Ended { failed: true, .. }
    ) {
        return own;
    }
    let sub = sub_agent_status(below);
    let needs = matches!(sub, Some(SubAgentStatus::Needs { .. }));
    let working = sub == Some(SubAgentStatus::Working);
    if matches!(own, AgentRowStatus::Sending { .. }) && !needs && !working {
        return own;
    }
    if let AgentRowStatus::Background {
        working: own_working,
        ..
    } = own
        && !needs
        && (own_working || !working)
    {
        return own;
    }
    match sub {
        Some(SubAgentStatus::Needs { label }) => AgentRowStatus::Sub {
            label: label.to_owned(),
            waiting: true,
        },
        Some(SubAgentStatus::Working) => AgentRowStatus::Sub {
            label: SUB_AGENT_WORKING.to_owned(),
            waiting: false,
        },
        Some(SubAgentStatus::Background) => AgentRowStatus::Sub {
            label: SUB_AGENT_BACKGROUND.to_owned(),
            waiting: false,
        },
        None => own,
    }
}

pub fn overview_agent_priority(agent: &AgentTreeRow, below: &[&AgentTreeRow]) -> u8 {
    let own = agent_row_status(&agent.fields);
    if matches!(
        own,
        AgentRowStatus::Waiting { .. } | AgentRowStatus::Ended { failed: true, .. }
    ) {
        return AGENT_PRIORITY.needs;
    }
    if agent.is_tombstone() || agent.fields.archived {
        return AGENT_PRIORITY.done;
    }
    let sub = sub_agent_status(below);
    if matches!(sub, Some(SubAgentStatus::Needs { .. })) {
        return AGENT_PRIORITY.needs;
    }
    if agent.is_busy() || sub.is_some() {
        return AGENT_PRIORITY.working;
    }
    if matches!(own, AgentRowStatus::Ended { .. }) {
        AGENT_PRIORITY.done
    } else {
        AGENT_PRIORITY.idle
    }
}

pub fn count_active_agents(agents: &[&AgentTreeRow]) -> ActiveAgentCounts {
    let mut seen: HashSet<&str> = HashSet::with_capacity(agents.len());
    let mut counts = ActiveAgentCounts::default();
    for agent in agents {
        if seen.insert(agent.id.as_str())
            && let Some(kind) = agent.active_kind()
        {
            counts.record(kind);
        }
    }
    counts
}

pub fn count_running(agents: &[&AgentTreeRow]) -> usize {
    agents
        .iter()
        .filter(|agent| !agent.fields.needs_input && agent.is_working())
        .count()
}

pub fn is_operator_entry(entry: &WatchedSession) -> bool {
    matches!(
        entry.relation,
        WatchRelation::Started | WatchRelation::Watched
    )
}

pub fn lineage(rows: &[AgentTreeRow], root_id: &str) -> Vec<AgentTreeRow> {
    let by_id: HashMap<&str, &AgentTreeRow> =
        rows.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut found: Vec<AgentTreeRow> = Vec::new();
    let mut at = by_id.get(root_id).copied();
    while let Some(row) = at {
        if found.len() > MAX_AGENT_DEPTH || found.iter().any(|entry| entry.id == row.id) {
            break;
        }
        found.push(row.clone());
        at = row
            .parent_session_id
            .as_deref()
            .and_then(|parent| by_id.get(parent).copied());
    }
    found
}

pub fn followed_agent_status(host: &HostSession) -> FollowedAgentStatus {
    let session = &host.session;
    let turns = group_turns(&session.blocks, session, None);
    let background = session_background(session);
    let turn = match turns.list().last() {
        Some(Turn::Agent(turn)) => turn_work_status(
            &turn.blocks,
            true,
            session.pending_question.is_some(),
            background.as_ref(),
        ),
        _ => turn_work_status(
            &[],
            true,
            session.pending_question.is_some(),
            background.as_ref(),
        ),
    };
    FollowedAgentStatus {
        turn: Some(turn),
        background,
    }
}

pub struct AgentSources<'a> {
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub operator: bool,
    pub watched: &'a [WatchedSession],
    pub lineage: &'a [AgentTreeRow],
    pub active: &'a [ActiveSession],
    pub path_of: &'a dyn Fn(&str) -> Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionAgents {
    pub tree: Vec<AgentTreeRow>,
    pub children: Vec<AgentTreeRow>,
    pub extra: Vec<String>,
    children_by_parent: HashMap<String, Vec<usize>>,
}

impl SessionAgents {
    pub fn below(&self, agent_id: &str) -> Vec<&AgentTreeRow> {
        let Some(first) = self.children_by_parent.get(agent_id) else {
            return Vec::new();
        };
        let mut seen: HashSet<&str> = HashSet::from([agent_id]);
        let mut found = Vec::with_capacity(first.len());
        let mut level: Vec<&str> = Vec::with_capacity(first.len());
        for &index in first {
            let child = &self.tree[index];
            if seen.insert(child.id.as_str()) {
                level.push(child.id.as_str());
                found.push(child);
            }
        }
        for _ in 1..MAX_AGENT_DEPTH {
            if level.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for id in level {
                let Some(kids) = self.children_by_parent.get(id) else {
                    continue;
                };
                for &index in kids {
                    let child = &self.tree[index];
                    if seen.insert(child.id.as_str()) {
                        next.push(child.id.as_str());
                        found.push(child);
                    }
                }
            }
            level = next;
        }
        found
    }
}

pub fn session_agents(sources: AgentSources) -> SessionAgents {
    let AgentSources {
        session_id,
        cwd,
        operator,
        watched,
        lineage,
        active,
        path_of,
    } = sources;
    let own = lineage.first().filter(|row| row.id == session_id);
    let path = |project_id: &str| {
        path_of(project_id).or_else(|| {
            own.filter(|own| own.project_id.as_deref() == Some(project_id))
                .map(|own| own.cwd.clone())
        })
    };
    let resolve = |entry: &WatchedSession| -> Option<AgentTreeRow> {
        if let Some(row) = &entry.row {
            return path(&row.project_id)
                .map(|cwd| AgentTreeRow::of_watched(entry.session_id.clone(), row, cwd));
        }
        if let Some(remote) = &entry.remote {
            let status = match remote.state.as_str() {
                "preparing" | "running" | "waiting_for_user" | "waitingForUser" | "archiving" => {
                    SessionStatus::Running
                }
                _ => SessionStatus::Idle,
            };
            let needs_input =
                matches!(remote.state.as_str(), "waiting_for_user" | "waitingForUser");
            return Some(AgentTreeRow {
                id: entry.session_id.clone(),
                title: format!("{} ({})", remote.title, remote.machine_name),
                created_at: remote.last_seen_at.unwrap_or(0),
                parent_session_id: (entry.relation == WatchRelation::Child)
                    .then(|| session_id.to_owned()),
                mascot: None,
                cwd: cwd.to_owned(),
                project_id: None,
                harness: remote.harness,
                fields: AgentStatusFields {
                    status: Some(status),
                    needs_input,
                    ..AgentStatusFields::default()
                },
            });
        }
        let tombstone = entry.tombstone.as_ref()?;
        let created_at = tombstone.created_at?;
        Some(AgentTreeRow {
            id: entry.session_id.clone(),
            title: tombstone.title.clone(),
            created_at,
            parent_session_id: (entry.relation == WatchRelation::Child)
                .then(|| session_id.to_owned()),
            mascot: tombstone.mascot.clone(),
            cwd: cwd.to_owned(),
            project_id: None,
            harness: tombstone.harness,
            fields: AgentStatusFields {
                status: Some(SessionStatus::Idle),
                tombstone: Some(tombstone.clone()),
                ..AgentStatusFields::default()
            },
        })
    };
    let direct: Vec<AgentTreeRow> = watched
        .iter()
        .filter(|entry| entry.relation == WatchRelation::Child)
        .filter_map(resolve)
        .collect();
    let extra_rows: Vec<AgentTreeRow> = if operator {
        watched
            .iter()
            .filter(|entry| is_operator_entry(entry))
            .filter_map(resolve)
            .collect()
    } else {
        Vec::new()
    };
    let known: HashSet<&str> = std::iter::once(session_id)
        .chain(direct.iter().map(|row| row.id.as_str()))
        .collect();
    let feed: Vec<AgentTreeRow> = active
        .iter()
        .filter(|agent| !known.contains(agent.id.as_str()))
        .filter_map(|agent| {
            path(&agent.row.project_id)
                .map(|cwd| AgentTreeRow::of_watched(agent.id.clone(), &agent.row, cwd))
        })
        .collect();
    let above: Vec<AgentTreeRow> = lineage.iter().skip(1).cloned().collect();
    let own_rows: Vec<AgentTreeRow> = own.into_iter().cloned().chain(above).collect();
    let everything: Vec<AgentTreeRow> = own_rows
        .iter()
        .chain(direct.iter())
        .chain(feed.iter())
        .cloned()
        .collect();
    let feed_index: HashMap<&str, usize> = feed
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id.as_str(), index))
        .collect();
    let deeper: Vec<AgentTreeRow> = descendants_of(&everything, session_id)
        .into_iter()
        .filter(|row| !known.contains(row.id.as_str()))
        .filter_map(|row| feed_index.get(row.id.as_str()).map(|&i| feed[i].clone()))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let tree: Vec<AgentTreeRow> = own_rows
        .into_iter()
        .chain(direct)
        .chain(deeper)
        .chain(extra_rows)
        .filter(|row| seen.insert(row.id.clone()))
        .collect();
    let mut children_by_parent: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, row) in tree.iter().enumerate() {
        if let Some(parent) = &row.parent_session_id {
            children_by_parent
                .entry(parent.clone())
                .or_default()
                .push(index);
        }
    }
    for kids in children_by_parent.values_mut() {
        if kids.len() > 1 {
            kids.sort_by(|&a, &b| by_creation(&tree[a], &tree[b]));
        }
    }
    let order: Vec<String> = watched
        .iter()
        .map(|entry| entry.session_id.clone())
        .collect();
    let children = children_of(&tree, session_id, Some(&order))
        .into_iter()
        .cloned()
        .collect();
    let extra = if operator {
        watched
            .iter()
            .filter(|entry| is_operator_entry(entry))
            .map(|entry| entry.session_id.clone())
            .collect()
    } else {
        Vec::new()
    };
    SessionAgents {
        tree,
        children,
        extra,
        children_by_parent,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn watched(value: Value) -> Vec<WatchedSession> {
        serde_json::from_value(value).expect("watched sessions")
    }

    fn row(title: &str, project: &str, parent: Option<&str>, extra: Value) -> Value {
        let mut row = json!({
            "projectId": project, "title": title, "status": "idle", "needsInput": false,
            "createdAt": 1, "parentSessionId": parent
        });
        row.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("extra").clone());
        row
    }

    fn sources<'a>(
        watched: &'a [WatchedSession],
        active: &'a [ActiveSession],
        operator: bool,
        path_of: &'a dyn Fn(&str) -> Option<String>,
    ) -> AgentSources<'a> {
        AgentSources {
            session_id: "root",
            cwd: "/work/p",
            operator,
            watched,
            lineage: &[],
            active,
            path_of,
        }
    }

    #[test]
    fn a_session_lists_its_watched_children_and_tombstones_with_deeper_agents_from_the_feed() {
        let list = watched(json!([
            { "sessionId": "late", "relation": "child", "reports": true,
              "row": row("Late", "p", Some("root"), json!({ "createdAt": 9 })) },
            { "sessionId": "gone", "relation": "child", "reports": true,
              "tombstone": { "title": "Gone", "createdAt": 2, "deletedAt": 3,
                             "deletedBy": { "kind": "user" }, "affected": 1 } },
            { "sessionId": "elsewhere", "relation": "child", "reports": true,
              "row": row("Unlisted", "q", Some("root"), json!({})) },
            { "sessionId": "picked", "relation": "started", "reports": false,
              "row": row("Picked", "p", None, json!({})) }
        ]));
        let active: Vec<ActiveSession> = serde_json::from_value(json!([
            { "id": "deep", "revision": 1,
              "row": row("Deep", "p", Some("late"), json!({ "needsInput": true })) },
            { "id": "stranger", "revision": 1, "row": row("Stranger", "p", Some("other"), json!({})) }
        ]))
        .expect("active sessions");
        let path_of = |project: &str| (project == "p").then(|| "/work/p".to_owned());
        let agents = session_agents(sources(&list, &active, false, &path_of));
        let ids = |rows: &[AgentTreeRow]| rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        assert_eq!(
            ids(&agents.children),
            ["late", "gone"],
            "the watch's order, unlisted projects left out"
        );
        assert_eq!(ids(&agents.tree), ["late", "gone", "deep"]);
        assert!(agents.children[1].is_tombstone());
        assert!(agents.extra.is_empty());
        let late = &agents.children[0];
        assert_eq!(
            overview_agent_status(late, &agents.below("late")),
            AgentRowStatus::Sub {
                label: SUB_AGENT_APPROVAL.to_owned(),
                waiting: true
            },
            "a waiting sub-agent lifts its parent"
        );
        assert_eq!(
            overview_agent_priority(late, &agents.below("late")),
            AGENT_PRIORITY.needs
        );
        let operator = session_agents(sources(&list, &active, true, &path_of));
        assert_eq!(operator.extra, ["picked"]);
        assert!(operator.tree.iter().any(|row| row.id == "picked"));
    }

    #[test]
    fn an_agents_own_wait_or_run_outranks_what_happens_below_it() {
        let summary = |id: &str, parent: Option<&str>, status: &str, needs: bool| {
            AgentTreeRow::of_watched(
                id.to_owned(),
                &serde_json::from_value(row(
                    id,
                    "p",
                    parent,
                    json!({ "status": status, "needsInput": needs }),
                ))
                .expect("a watched row"),
                "/work/p".to_owned(),
            )
        };
        let tree = vec![
            summary("a", Some("root"), "running", false),
            summary("b", Some("a"), "idle", true),
        ];
        let below = descendants_of(&tree, "a");
        assert!(matches!(
            overview_agent_status(&tree[0], &below),
            AgentRowStatus::Running { .. }
        ));
        assert_eq!(count_running(&tree.iter().collect::<Vec<_>>()), 1);
    }

    #[test]
    fn an_agent_left_with_background_work_counts_as_busy_until_it_needs_the_user() {
        let agent = |id: &str, extra: Value| {
            AgentTreeRow::of_watched(
                id.to_owned(),
                &serde_json::from_value(row(id, "p", Some("root"), extra)).expect("a watched row"),
                "/work/p".to_owned(),
            )
        };
        let tree = [
            agent("command", json!({ "backgroundTasks": 1 })),
            agent(
                "asking",
                json!({ "backgroundTasks": 1, "needsInput": true }),
            ),
            agent("settled", json!({})),
        ];
        let agents: Vec<&AgentTreeRow> = tree.iter().collect();
        assert_eq!(count_running(&agents), 0);
        assert_eq!(
            count_active_agents(&agents),
            ActiveAgentCounts {
                running: 0,
                sending: 0,
                background: 1,
            }
        );
        assert_eq!(count_active_agents(&agents).total(), 1);
    }

    #[test]
    fn active_agent_counts_deduplicate_ids_classify_each_once_and_format_breakdown() {
        let agent = |id: &str, extra: Value| {
            AgentTreeRow::of_watched(
                id.to_owned(),
                &serde_json::from_value(row(id, "p", Some("root"), extra)).expect("a watched row"),
                "/work/p".to_owned(),
            )
        };
        let mut rows = vec![
            agent(
                "run",
                json!({ "status": "running", "sending": true, "backgroundTasks": 2 }),
            ),
            agent("run", json!({ "status": "running" })),
            agent("send", json!({ "sending": true, "backgroundTasks": 1 })),
            agent(
                "wait",
                json!({ "status": "running", "needsInput": true, "backgroundTasks": 1 }),
            ),
        ];
        for index in 0..7 {
            rows.push(agent(
                &format!("bg-{index}"),
                json!({ "backgroundTasks": 1 }),
            ));
        }
        let refs: Vec<&AgentTreeRow> = rows.iter().collect();
        let counts = count_active_agents(&refs);
        assert_eq!(
            counts,
            ActiveAgentCounts {
                running: 1,
                sending: 1,
                background: 7,
            }
        );
        assert_eq!(counts.total(), 9);
        assert_eq!(
            counts.breakdown().as_deref(),
            Some("1 running \u{b7} 1 sending \u{b7} 7 background")
        );
        assert_eq!(
            ActiveAgentCounts {
                running: 1,
                sending: 0,
                background: 7,
            }
            .breakdown()
            .as_deref(),
            Some("1 running \u{b7} 7 background")
        );
        assert_eq!(ActiveAgentCounts::default().breakdown(), None);
    }

    #[test]
    fn a_followed_agent_names_what_its_latest_turn_does_now() {
        let host: HostSession = serde_json::from_value(json!({
            "projectId": "p", "app": "minicode", "revision": 1, "status": "running",
            "createdAt": 1, "updatedAt": 2,
            "session": {
                "id": "s", "harness": "claude", "model": "opus", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Agent", "cwd": "/work/p", "busy": true,
                "blocks": [
                    { "role": "user", "id": "u1", "text": "First" },
                    { "role": "tool", "id": "t1", "title": "Grep", "kind": "search",
                      "status": "completed", "preview": { "kind": "search", "query": "old" } },
                    { "role": "assistant", "id": "a1", "text": "Done." },
                    { "role": "user", "id": "u2", "text": "Second" },
                    { "role": "tool", "id": "t2", "title": "Read", "kind": "read",
                      "status": "in_progress", "preview": { "kind": "read", "path": "/work/p/now.rs" } }
                ]
            }
        }))
        .expect("a host session");
        let turn = followed_agent_status(&host)
            .turn
            .expect("a running turn's work");
        assert_eq!(turn.key, "t2", "{turn:?}");
        assert!(turn.live);
    }

    #[test]
    fn session_agents_handles_1000_children_and_below_matches_descendants_of() {
        let list = watched(json!(
            (0..1000)
                .map(|index| {
                    let extra = match index {
                        0 => json!({ "createdAt": index + 1, "status": "running" }),
                        1..=7 => json!({ "createdAt": index + 1, "backgroundTasks": 1 }),
                        8 => json!({ "createdAt": index + 1, "sending": true }),
                        9 => json!({ "createdAt": index + 1, "status": "running", "needsInput": true }),
                        _ => json!({ "createdAt": index + 1 }),
                    };
                    json!({
                        "sessionId": format!("c-{index}"),
                        "relation": "child",
                        "reports": true,
                        "row": row(&format!("Child {index}"), "p", Some("root"), extra)
                    })
                })
                .collect::<Vec<_>>()
        ));
        let active: Vec<ActiveSession> = serde_json::from_value(json!([{
            "id": "deep-0", "revision": 1,
            "row": row("Deep", "p", Some("c-500"), json!({ "needsInput": true }))
        }]))
        .expect("active");
        let path_of = |project: &str| (project == "p").then(|| "/work/p".to_owned());
        let agents = session_agents(sources(&list, &active, false, &path_of));
        assert_eq!(agents.children.len(), 1000);
        assert_eq!(agents.tree.len(), 1001);
        let child_refs: Vec<&AgentTreeRow> = agents.children.iter().collect();
        assert_eq!(
            count_active_agents(&child_refs),
            ActiveAgentCounts {
                running: 1,
                sending: 1,
                background: 7,
            }
        );
        assert_eq!(agents.below("c-0").len(), 0);
        let below_500 = agents.below("c-500");
        assert_eq!(below_500.len(), 1);
        assert_eq!(below_500[0].id, "deep-0");
        assert_eq!(below_500, descendants_of(&agents.tree, "c-500"));
    }

    #[test]
    fn session_agents_retains_remote_child_without_local_row() {
        let raw = r#"[{"sessionId":"rem-child-1","relation":"child","reports":true,"remote":{"environmentId":"env-remote","machineName":"Other Mac","remoteSessionId":"rs-1","title":"Build tests","harness":"claude","model":"claude-sonnet","state":"running","offline":false,"lastSeenAt":1234}}]"#;
        let list = watched(serde_json::from_str(raw).expect("valid remote child fixture"));
        let agents = session_agents(sources(&list, &[], false, &|_| None));
        assert_eq!(agents.children.len(), 1);
        assert_eq!(agents.children[0].id, "rem-child-1");
        assert_eq!(agents.children[0].title, "Build tests (Other Mac)");
        assert_eq!(
            agents.children[0].fields.status,
            Some(SessionStatus::Running)
        );
    }
}
