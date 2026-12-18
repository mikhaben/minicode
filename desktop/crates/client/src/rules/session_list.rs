use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use minicode_protocol::sessions::{
    HostSessionSummary, SessionAttentionKind, SessionStatus, TurnState,
};

use crate::rules::collation::locale_compare;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionRowStatus {
    Needs,
    Failed,
    Unseen,
    Working,
    Sending,
    Background,
    Idle,
}

impl SessionRowStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionRowStatus::Needs => "needs",
            SessionRowStatus::Failed => "failed",
            SessionRowStatus::Unseen => "unseen",
            SessionRowStatus::Working => "working",
            SessionRowStatus::Sending => "sending",
            SessionRowStatus::Background => "background",
            SessionRowStatus::Idle => "idle",
        }
    }
}

pub struct RowLabel<'a> {
    pub title: &'a str,
    pub status: SessionRowStatus,
    pub scheduled_resume: Option<&'a str>,
    pub question: bool,
    pub agents: u32,
    pub pinned: bool,
    pub draft: bool,
}

pub fn session_row_label(row: RowLabel) -> String {
    let status = match row.status {
        SessionRowStatus::Needs if row.question => "Needs input: question",
        SessionRowStatus::Needs => "Needs input",
        SessionRowStatus::Failed => "Failed",
        SessionRowStatus::Working => "Working",
        SessionRowStatus::Sending => "Sending",
        SessionRowStatus::Background => "Background",
        SessionRowStatus::Unseen => "Done",
        SessionRowStatus::Idle => "Idle",
    };
    let agents = (row.agents > 0).then(|| {
        let plural = if row.agents == 1 { "" } else { "s" };
        format!("{} working subagent{plural}", row.agents)
    });
    let details: Vec<String> = [
        Some(
            row.scheduled_resume
                .map_or_else(|| status.to_owned(), |at| format!("Resumes {at}")),
        ),
        agents,
        row.pinned.then(|| "Pinned".to_owned()),
        row.draft.then(|| "Draft".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("{}, {}", row.title, details.join(", "))
}

pub fn is_session_working(session: &HostSessionSummary) -> bool {
    session.status == SessionStatus::Running || session.background_agents.unwrap_or(0) > 0
}

pub fn with_session_activity(
    sessions: &[&HostSessionSummary],
    active: &[minicode_protocol::agent::ActiveSession],
) -> Vec<HostSessionSummary> {
    let active: HashMap<_, _> = active.iter().map(|row| (row.id.as_str(), row)).collect();
    sessions
        .iter()
        .map(|session| {
            let mut summary = (**session).clone();
            if let Some(activity) = active.get(summary.id.as_str())
                && activity.revision > summary.revision
            {
                let row = &activity.row;
                summary.revision = activity.revision;
                summary.status = row.status;
                summary.needs_input = row.needs_input;
                summary.attention = row.attention.clone();
                summary.parent_session_id = row.parent_session_id.clone();
                summary.latest_turn = row.latest_turn.clone();
                summary.background_tasks = row.background_tasks;
                summary.background_agents = row.background_agents;
                summary.sending = row.sending;
            }
            summary
        })
        .collect()
}

pub fn is_row_busy(
    status: SessionStatus,
    background_agents: Option<u32>,
    sending: bool,
    background_tasks: Option<u32>,
) -> bool {
    status == SessionStatus::Running
        || background_agents.unwrap_or(0) > 0
        || sending
        || background_tasks.unwrap_or(0) > 0
}

pub fn is_sending(session: &HostSessionSummary, sent_here: bool) -> bool {
    sent_here || session.sending
}

pub fn is_session_busy(session: &HostSessionSummary, sent_here: bool) -> bool {
    sent_here
        || is_row_busy(
            session.status,
            session.background_agents,
            session.sending,
            session.background_tasks,
        )
}

fn is_finished(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Settled | TurnState::Failed | TurnState::Stopped
    )
}

pub fn waits_for_user(session: &HostSessionSummary) -> bool {
    session.needs_input || session.open_ask.is_some()
}

pub fn waits_for_answer(session: &HostSessionSummary) -> bool {
    let wait = if session.needs_input {
        &session.attention
    } else {
        &session.open_ask
    };
    wait.as_ref()
        .is_some_and(|wait| wait.kind == SessionAttentionKind::Question)
}

pub fn is_unseen(session: &HostSessionSummary) -> bool {
    !is_session_busy(session, false)
        && !waits_for_user(session)
        && session
            .latest_turn
            .as_ref()
            .is_some_and(|turn| is_finished(turn.state))
        && session.updated_at > session.seen_at.unwrap_or(0)
}

pub fn session_row_status(session: &HostSessionSummary) -> SessionRowStatus {
    if waits_for_user(session) {
        return SessionRowStatus::Needs;
    }
    let failed = session
        .latest_turn
        .as_ref()
        .is_some_and(|turn| turn.state == TurnState::Failed);
    if failed && !is_session_busy(session, false) {
        return SessionRowStatus::Failed;
    }
    if is_session_working(session) {
        return SessionRowStatus::Working;
    }
    if is_sending(session, false) {
        return SessionRowStatus::Sending;
    }
    if is_session_busy(session, false) {
        return SessionRowStatus::Background;
    }
    if is_unseen(session) {
        return SessionRowStatus::Unseen;
    }
    SessionRowStatus::Idle
}

pub fn session_row_status_with_agents(
    session: &HostSessionSummary,
    running: u32,
) -> SessionRowStatus {
    if running == 0 {
        session_row_status(session)
    } else if waits_for_user(session) {
        SessionRowStatus::Needs
    } else {
        SessionRowStatus::Working
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowIndicatorKind {
    Needs,
    Failed,
    Unseen,
    Working,
    Sending,
    Background,
    Draft,
    Time,
}

impl RowIndicatorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RowIndicatorKind::Needs => "needs",
            RowIndicatorKind::Failed => "failed",
            RowIndicatorKind::Unseen => "unseen",
            RowIndicatorKind::Working => "working",
            RowIndicatorKind::Sending => "sending",
            RowIndicatorKind::Background => "background",
            RowIndicatorKind::Draft => "draft",
            RowIndicatorKind::Time => "time",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRowIndicator {
    pub kind: RowIndicatorKind,
    pub label: Option<String>,
}

impl SessionRowIndicator {
    fn labelled(kind: RowIndicatorKind, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: Some(label.into()),
        }
    }
}

pub fn session_row_indicator(
    status: SessionRowStatus,
    agents_running: u32,
    draft: bool,
) -> SessionRowIndicator {
    use RowIndicatorKind as Kind;
    if status == SessionRowStatus::Needs {
        return SessionRowIndicator::labelled(Kind::Needs, "Need approval");
    }
    if status == SessionRowStatus::Working || agents_running > 0 {
        let label = if agents_running > 0 {
            format!("{agents_running} working...")
        } else {
            "Working...".to_owned()
        };
        return SessionRowIndicator::labelled(Kind::Working, label);
    }
    match status {
        SessionRowStatus::Sending => SessionRowIndicator::labelled(Kind::Sending, "Sending…"),
        SessionRowStatus::Background => {
            SessionRowIndicator::labelled(Kind::Background, "Background...")
        }
        SessionRowStatus::Failed => SessionRowIndicator::labelled(Kind::Failed, "Failed"),
        SessionRowStatus::Unseen => SessionRowIndicator::labelled(Kind::Unseen, "Done"),
        _ if draft => SessionRowIndicator::labelled(Kind::Draft, "Draft"),
        _ => SessionRowIndicator {
            kind: Kind::Time,
            label: None,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPriorities {
    pub needs: u8,
    pub working: u8,
    pub idle: u8,
}

pub const SESSION_PRIORITY: SessionPriorities = SessionPriorities {
    needs: 0,
    working: 1,
    idle: 2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPriorities {
    pub needs: u8,
    pub working: u8,
    pub done: u8,
    pub idle: u8,
}

pub const AGENT_PRIORITY: AgentPriorities = AgentPriorities {
    needs: SESSION_PRIORITY.needs,
    working: 1,
    done: 2,
    idle: 3,
};

pub fn status_priority(status: SessionRowStatus) -> u8 {
    match status {
        SessionRowStatus::Needs | SessionRowStatus::Failed => SESSION_PRIORITY.needs,
        SessionRowStatus::Working | SessionRowStatus::Sending | SessionRowStatus::Background => {
            SESSION_PRIORITY.working
        }
        SessionRowStatus::Unseen | SessionRowStatus::Idle => SESSION_PRIORITY.idle,
    }
}

pub const GROUP_RETURN_MS: i64 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeftPlace {
    pub priority: u8,
    pub index: i64,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPlace {
    pub priority: u8,
    pub index: i64,
    pub left: Option<LeftPlace>,
}

pub type SessionPlaces = HashMap<String, SessionPlace>;

pub fn session_activity_at(session: &HostSessionSummary) -> i64 {
    let turn = session.latest_turn.as_ref();
    [
        turn.and_then(|turn| turn.started_at),
        turn.and_then(|turn| turn.ended_at),
        turn.and_then(|turn| turn.last_user_input_at),
    ]
    .into_iter()
    .flatten()
    .fold(session.created_at, i64::max)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivityEntry<'a> {
    pub key: &'a str,
    pub pinned: bool,
    pub activity_at: i64,
    pub user_input_at: Option<i64>,
    pub priority: u8,
    pub waiting: bool,
}

pub fn order_sessions_by_activity(entries: &[ActivityEntry]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| {
        let (left, right) = (&entries[a], &entries[b]);
        right
            .pinned
            .cmp(&left.pinned)
            .then(left.priority.cmp(&right.priority))
            .then(right.waiting.cmp(&left.waiting))
            .then(right.activity_at.cmp(&left.activity_at))
            .then_with(|| locale_compare(left.key, right.key))
    });
    order
}

pub type WorkingKeys = HashMap<String, i64>;

pub fn hold_working_places(entries: &mut [ActivityEntry], previous: &WorkingKeys) -> WorkingKeys {
    let mut keys = WorkingKeys::new();
    for entry in entries
        .iter_mut()
        .filter(|entry| entry.priority == SESSION_PRIORITY.working)
    {
        entry.activity_at = previous
            .get(entry.key)
            .copied()
            .unwrap_or(entry.activity_at)
            .max(entry.user_input_at.unwrap_or(i64::MIN));
        keys.insert(entry.key.to_owned(), entry.activity_at);
    }
    keys
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderEntry<'a> {
    pub key: &'a str,
    pub pinned: bool,
    pub updated_at: i64,
    pub priority: u8,
}

fn place_in(place: Option<&SessionPlace>, priority: u8, now: i64) -> Option<i64> {
    let place = place?;
    if place.priority == priority {
        return Some(place.index);
    }
    place
        .left
        .filter(|left| left.priority == priority && now - left.at <= GROUP_RETURN_MS)
        .map(|left| left.index)
}

pub fn order_sessions_by_priority(
    entries: &[OrderEntry],
    previous: &SessionPlaces,
    now: i64,
) -> Vec<usize> {
    let indexes: Vec<Option<i64>> = entries
        .iter()
        .map(|entry| place_in(previous.get(entry.key), entry.priority, now))
        .collect();
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| {
        let (left, right) = (&entries[a], &entries[b]);
        right
            .pinned
            .cmp(&left.pinned)
            .then(left.priority.cmp(&right.priority))
            .then_with(|| match (indexes[a], indexes[b]) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => Ordering::Greater,
                (None, Some(_)) => Ordering::Less,
                (None, None) => Ordering::Equal,
            })
            .then(right.updated_at.cmp(&left.updated_at))
            .then_with(|| locale_compare(left.key, right.key))
    });
    order
}

pub fn session_places<'a>(
    ordered: impl IntoIterator<Item = &'a OrderEntry<'a>>,
    previous: &SessionPlaces,
    now: i64,
) -> SessionPlaces {
    let ordered: Vec<&OrderEntry> = ordered.into_iter().collect();
    let mut places = previous.clone();
    let lowest = previous
        .values()
        .map(|place| place.index)
        .min()
        .unwrap_or(0);
    let mut next = lowest.min(0) - ordered.len() as i64;
    for entry in ordered {
        let place = places.get(entry.key).copied();
        if place.is_some_and(|place| place.priority == entry.priority) {
            continue;
        }
        let index = place_in(place.as_ref(), entry.priority, now).unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        let left = place.map(|place| LeftPlace {
            priority: place.priority,
            index: place.index,
            at: now,
        });
        places.insert(
            entry.key.to_owned(),
            SessionPlace {
                priority: entry.priority,
                index,
                left,
            },
        );
    }
    places
}

pub fn flat_list_roots<'r, 's, T>(
    rows: &'r [T],
    tree: &[&HostSessionSummary],
    summary: impl Fn(&T) -> &'s HostSessionSummary,
) -> Vec<&'r T> {
    let mut parents: HashMap<&str, Option<&str>> = HashMap::with_capacity(tree.len());
    for session in tree {
        parents.insert(session.id.as_str(), session.parent_session_id.as_deref());
    }
    let mut shown: HashSet<&str> = HashSet::with_capacity(rows.len());
    for row in rows {
        shown.insert(summary(row).id.as_str());
    }
    rows.iter()
        .filter(|row| {
            let own = summary(row);
            let Some(first) = own.parent_session_id.as_deref().filter(|id| !id.is_empty()) else {
                return true;
            };
            if first == own.id.as_str() {
                return true;
            }
            if shown.contains(first) {
                return false;
            }
            let Some(mut parent) = parents.get(first).copied().flatten() else {
                return true;
            };
            let mut seen = HashSet::from([own.id.as_str(), first]);
            while !parent.is_empty() && seen.insert(parent) {
                if shown.contains(parent) {
                    return false;
                }
                let Some(next) = parents.get(parent).copied().flatten() else {
                    break;
                };
                parent = next;
            }
            true
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_agents_make_every_row_but_one_needing_the_user_working_with_their_count() {
        use SessionRowStatus as Status;
        for status in [
            Status::Idle,
            Status::Background,
            Status::Unseen,
            Status::Failed,
            Status::Sending,
            Status::Working,
        ] {
            let indicator = session_row_indicator(status, 2, false);
            assert_eq!(indicator.kind, RowIndicatorKind::Working, "{status:?}");
            assert_eq!(
                indicator.label.as_deref(),
                Some("2 working..."),
                "{status:?}"
            );
        }
        assert_eq!(
            session_row_indicator(Status::Needs, 2, false),
            SessionRowIndicator::labelled(RowIndicatorKind::Needs, "Need approval")
        );
        assert_eq!(
            session_row_indicator(Status::Background, 0, false),
            SessionRowIndicator::labelled(RowIndicatorKind::Background, "Background...")
        );
        assert_eq!(
            session_row_indicator(Status::Working, 0, false),
            SessionRowIndicator::labelled(RowIndicatorKind::Working, "Working...")
        );
    }

    #[test]
    fn running_agents_turn_an_idle_failed_or_sending_row_into_a_working_one() {
        let mut row: HostSessionSummary = serde_json::from_value(serde_json::json!({
            "id":"parent", "projectId":"p", "revision":1, "status":"idle", "createdAt":0,
            "updatedAt":10, "title":"Parent", "harness":"claude", "cwd":"/synthetic",
            "model":"", "runtimeMode":"supervised",
            "latestTurn":{"runId":"run", "state":"failed"}
        }))
        .expect("summary");
        assert_eq!(
            session_row_status_with_agents(&row, 0),
            SessionRowStatus::Failed
        );
        assert_eq!(
            session_row_status_with_agents(&row, 2),
            SessionRowStatus::Working
        );
        row.latest_turn = None;
        row.sending = true;
        assert_eq!(
            session_row_status_with_agents(&row, 0),
            SessionRowStatus::Sending
        );
        assert_eq!(
            session_row_status_with_agents(&row, 2),
            SessionRowStatus::Working
        );
        row.needs_input = true;
        assert_eq!(
            session_row_status_with_agents(&row, 2),
            SessionRowStatus::Needs
        );
    }

    #[test]
    fn activity_overrides_only_older_summaries_without_replacing_list_metadata() {
        let summary: HostSessionSummary = serde_json::from_value(serde_json::json!({
            "id":"parent", "projectId":"p", "revision":2, "status":"idle", "createdAt":0,
            "updatedAt":10, "title":"Listed title", "harness":"claude", "cwd":"/synthetic",
            "model":"", "runtimeMode":"supervised"
        }))
        .expect("a summary");
        for (revision, expected) in [
            (1, SessionStatus::Idle),
            (2, SessionStatus::Idle),
            (3, SessionStatus::Running),
        ] {
            let active: Vec<minicode_protocol::agent::ActiveSession> = serde_json::from_value(serde_json::json!([{
                "id":"parent", "revision":revision,
                "row":{"projectId":"p", "title":"Activity title", "status":"running", "needsInput":false, "createdAt":0}
            }])).expect("activity");
            let rows = with_session_activity(&[&summary], &active);
            assert_eq!(rows[0].status, expected);
            assert_eq!(rows[0].title, "Listed title");
            assert_eq!(rows[0].updated_at, 10);
        }
    }

    fn label(
        status: SessionRowStatus,
        question: bool,
        agents: u32,
        pinned: bool,
        draft: bool,
    ) -> String {
        session_row_label(RowLabel {
            title: "Polish the sidebar",
            status,
            scheduled_resume: None,
            question,
            agents,
            pinned,
            draft,
        })
    }

    #[test]
    fn a_row_reads_its_title_then_status_then_what_else_marks_it() {
        assert_eq!(
            label(SessionRowStatus::Idle, false, 0, false, false),
            "Polish the sidebar, Idle"
        );
        assert_eq!(
            label(SessionRowStatus::Needs, false, 0, true, false),
            "Polish the sidebar, Needs input, Pinned"
        );
        assert_eq!(
            label(SessionRowStatus::Needs, true, 1, false, true),
            "Polish the sidebar, Needs input: question, 1 working subagent, Draft"
        );
        assert_eq!(
            label(SessionRowStatus::Unseen, false, 2, false, false),
            "Polish the sidebar, Done, 2 working subagents"
        );
    }
}
