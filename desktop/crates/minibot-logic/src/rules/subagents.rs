use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use minicode_app_client::rules::agent_rows::AgentStatusFields;
use minicode_app_client::rules::builtin_runs::{BuiltinRun, BuiltinRunState, builtin_runs_of};
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::models::is_effort_setting_id;
use minicode_app_client::rules::native_agents::{
    NativeControls, NativeRunActions, NativeStatusKind, native_agent_status, native_controls,
    native_run_actions,
};
use minicode_app_client::rules::session_list::AGENT_PRIORITY;
use minicode_app_client::rules::session_turns::group_turns;
use minicode_app_client::rules::subagents::turn_for_child;
use minicode_kernel::js_trim;
use minicode_protocol::HarnessId;
use minicode_protocol::agent::{WatchRelation, WatchedRow, WatchedSession, WatchedSessions};
use minicode_protocol::sessions::{
    AgentStep, AgentStepKind, Block, HostSession, HostSessionSummary, NativeAdmissionState,
    NativeInteraction,
};

use crate::rules::agent_reports::{Mascot, mascot_at, mascot_index};
use crate::rules::agent_status::{
    AgentStatusKind, AgentStatusView, AgentTone, agent_status, builtin_agent_status,
    session_agent_status,
};

pub const DEFAULT_SHAPE: &str = "squircle";
const UNTITLED: &str = "Untitled";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFace {
    pub shape: String,
    pub color: Option<usize>,
}

impl From<Mascot> for SessionFace {
    fn from(mascot: Mascot) -> SessionFace {
        SessionFace {
            shape: mascot.shape.to_owned(),
            color: Some(mascot.color),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainFace {
    pub session_id: Option<String>,
    pub shape: Option<String>,
    pub color: Option<usize>,
}

pub fn agent_mascot(session_id: &str, parent: Option<&SessionFace>) -> Mascot {
    let own = mascot_index(session_id);
    let mascot = mascot_at(own);
    let taken = parent
        .is_some_and(|parent| parent.shape == mascot.shape && parent.color == Some(mascot.color));
    if taken { mascot_at(own + 1) } else { mascot }
}

pub fn session_mascot(
    session_id: &str,
    parent_of: &dyn Fn(&str) -> Option<String>,
    main: Option<&MainFace>,
) -> Option<SessionFace> {
    if let Some(main) = main.filter(|main| main.session_id.as_deref() == Some(session_id)) {
        return Some(SessionFace {
            shape: main
                .shape
                .clone()
                .unwrap_or_else(|| DEFAULT_SHAPE.to_owned()),
            color: main.color,
        });
    }
    let parent = parent_of(session_id)?;
    let above = session_mascot(&parent, parent_of, main);
    Some(agent_mascot(session_id, above.as_ref()).into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubagentFace {
    Session { session_id: String, mascot: Mascot },
    Helper,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SubagentKind {
    Agent {
        session_id: String,
        deleted: bool,
        fields: Box<AgentStatusFields>,
    },
    Builtin(Box<BuiltinRun>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubagentRow {
    pub id: String,
    pub title: String,
    pub face: SubagentFace,
    pub busy: bool,
    pub view: AgentStatusView,
    pub reason: Option<String>,
    pub needs_you: bool,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub priority: u8,
    pub active: bool,
    pub at: i64,
    pub turn_id: Option<String>,
    pub kind: SubagentKind,
}

impl SubagentRow {
    pub fn run(&self) -> Option<&BuiltinRun> {
        match &self.kind {
            SubagentKind::Builtin(run) => Some(run),
            SubagentKind::Agent { .. } => None,
        }
    }

    fn deleted(&self) -> bool {
        matches!(self.kind, SubagentKind::Agent { deleted: true, .. })
    }

    fn session_id(&self) -> Option<&str> {
        match &self.kind {
            SubagentKind::Agent { session_id, .. } => Some(session_id),
            SubagentKind::Builtin(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubagentPanel {
    pub agents: Vec<SubagentRow>,
    pub builtin: Vec<SubagentRow>,
    pub earlier: Vec<SubagentRow>,
    pub count: usize,
    pub children: Vec<SubagentRow>,
}

struct Words {
    view: AgentStatusView,
    needs_you: bool,
    busy: bool,
    active: bool,
    priority: u8,
}

fn row_words(view: AgentStatusView) -> Words {
    let needs_you = view.kind == AgentStatusKind::Waiting;
    let busy = matches!(
        view.kind,
        AgentStatusKind::Running | AgentStatusKind::Sending | AgentStatusKind::Background
    );
    let active = needs_you || busy;
    let priority = if needs_you || view.tone == AgentTone::Failed {
        AGENT_PRIORITY.needs
    } else if active {
        AGENT_PRIORITY.working
    } else if view.kind == AgentStatusKind::Ended {
        AGENT_PRIORITY.done
    } else {
        AGENT_PRIORITY.idle
    };
    Words {
        view,
        needs_you,
        busy,
        active,
        priority,
    }
}

fn rank(tone: AgentTone) -> u8 {
    match tone {
        AgentTone::Need => 0,
        AgentTone::Failed => 1,
        AgentTone::Run => 2,
        AgentTone::Background => 3,
        AgentTone::Done | AgentTone::Stopped | AgentTone::Quiet => 4,
    }
}

fn in_order(a: (usize, &SubagentRow), b: (usize, &SubagentRow)) -> Ordering {
    let ((a_index, a), (b_index, b)) = (a, b);
    a.priority
        .cmp(&b.priority)
        .then(rank(a.view.tone).cmp(&rank(b.view.tone)))
        .then(b.at.cmp(&a.at))
        .then(b_index.cmp(&a_index))
}

fn sorted(rows: Vec<SubagentRow>) -> Vec<SubagentRow> {
    let mut indexed: Vec<(usize, SubagentRow)> = rows.into_iter().enumerate().collect();
    indexed.sort_by(|a, b| in_order((a.0, &a.1), (b.0, &b.1)));
    indexed.into_iter().map(|(_, row)| row).collect()
}

fn watched_fields(row: &WatchedRow) -> AgentStatusFields {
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

struct Child<'a> {
    session_id: &'a str,
    title: String,
    harness: Option<HarnessId>,
    model_settings: Option<&'a BTreeMap<String, String>>,
    at: i64,
    fields: AgentStatusFields,
    deleted: bool,
}

impl<'a> Child<'a> {
    fn watched(item: &'a WatchedSession) -> Option<Child<'a>> {
        match (&item.row, &item.tombstone) {
            (Some(row), tombstone) => {
                let harness = row
                    .harness
                    .or_else(|| tombstone.as_ref().and_then(|tombstone| tombstone.harness));
                Some(Child {
                    session_id: &item.session_id,
                    title: titled(&row.title, harness.as_ref()),
                    harness,
                    model_settings: Some(&row.model_settings),
                    at: row.created_at,
                    fields: AgentStatusFields {
                        tombstone: tombstone.clone(),
                        ..watched_fields(row)
                    },
                    deleted: false,
                })
            }
            (None, Some(tombstone)) => Some(Child {
                session_id: &item.session_id,
                title: tombstone.title.clone(),
                harness: tombstone.harness,
                model_settings: None,
                at: tombstone.created_at.unwrap_or(tombstone.deleted_at),
                fields: AgentStatusFields {
                    tombstone: Some(tombstone.clone()),
                    ..AgentStatusFields::default()
                },
                deleted: true,
            }),
            (None, None) => None,
        }
    }

    fn listed(row: &'a HostSessionSummary) -> Child<'a> {
        Child {
            session_id: &row.id,
            title: titled(&row.title, Some(&row.harness)),
            harness: Some(row.harness),
            model_settings: Some(&row.model_settings),
            at: row.created_at,
            fields: AgentStatusFields::of_summary(row),
            deleted: false,
        }
    }
}

fn titled(title: &str, harness: Option<&HarnessId>) -> String {
    let shown = harness.map_or(title, |harness| session_display_title(title, harness));
    if shown.is_empty() { UNTITLED } else { shown }.to_owned()
}

fn agent_row(
    child: Child,
    turn_at: &dyn Fn(i64) -> Option<String>,
    mascot: Mascot,
    followed: Option<&HostSession>,
) -> SubagentRow {
    let effort = child.model_settings.and_then(|settings| {
        settings
            .iter()
            .find(|(key, _)| is_effort_setting_id(key))
            .map(|(_, value)| value.clone())
    });
    let session = followed
        .map(|followed| &followed.session)
        .filter(|session| session.id == child.session_id);
    let view = match session {
        Some(session) => {
            let turns = group_turns(&session.blocks, session, None);
            session_agent_status(&child.fields, session, turns.list())
        }
        None => agent_status(&child.fields, None),
    };
    let words = row_words(view);
    let reason = child
        .fields
        .failure_reason()
        .filter(|_| words.view.tone == AgentTone::Failed);
    SubagentRow {
        id: format!("agent:{}", child.session_id),
        title: child.title,
        face: SubagentFace::Session {
            session_id: child.session_id.to_owned(),
            mascot,
        },
        busy: words.busy,
        view: words.view,
        reason,
        needs_you: words.needs_you,
        harness: child.harness.map(|harness| harness.to_string()),
        model: session
            .map(|session| session.model.clone())
            .filter(|model| !model.is_empty()),
        effort,
        priority: words.priority,
        active: words.active,
        at: child.at,
        turn_id: turn_at(child.at),
        kind: SubagentKind::Agent {
            session_id: child.session_id.to_owned(),
            deleted: child.deleted,
            fields: Box::new(child.fields),
        },
    }
}

fn builtin_words(run: &BuiltinRun) -> Words {
    let words = row_words(builtin_agent_status(run));
    let native = run.native.as_ref().map(native_agent_status);
    let priority = match native {
        Some(native)
            if matches!(
                native.kind,
                NativeStatusKind::Unknown | NativeStatusKind::Unavailable
            ) =>
        {
            if native.failed {
                AGENT_PRIORITY.needs
            } else {
                AGENT_PRIORITY.done
            }
        }
        Some(native) if native.kind == NativeStatusKind::Running && native.failed => {
            AGENT_PRIORITY.needs
        }
        _ => words.priority,
    };
    Words { priority, ..words }
}

struct HomeTurns {
    ids: Vec<String>,
    starts: Vec<i64>,
    block_turn: HashMap<String, usize>,
}

fn home_turns(home: &HostSession) -> HomeTurns {
    let mut turns = HomeTurns {
        ids: Vec::new(),
        starts: Vec::new(),
        block_turn: HashMap::new(),
    };
    for block in &home.session.blocks {
        if let Block::User(user) = block.as_ref()
            && !user.draft
            && let Some(at) = user.started_at
        {
            turns.ids.push(user.id.clone());
            turns.starts.push(at);
        }
        turns
            .block_turn
            .insert(block.id().to_owned(), turns.ids.len().saturating_sub(1));
    }
    turns
}

pub fn subagent_panel(
    home: &HostSession,
    watching: Option<&WatchedSessions>,
    followed: &HashMap<String, HostSession>,
    listed: &[HostSessionSummary],
    main: Option<&MainFace>,
) -> SubagentPanel {
    let mut parents: HashMap<&str, Option<&str>> = listed
        .iter()
        .map(|row| (row.id.as_str(), row.parent_session_id.as_deref()))
        .collect();
    parents.insert(&home.session.id, home.session.parent_session_id.as_deref());
    let parent_of = |id: &str| parents.get(id).copied().flatten().map(str::to_owned);
    let invoker = session_mascot(&home.session.id, &parent_of, main);
    let mascot_of = |id: &str| agent_mascot(id, invoker.as_ref());
    let turns = home_turns(home);
    let turn_index: HashMap<&str, usize> = turns
        .ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    let turn_at = |at: i64| turn_for_child(&turns.starts, at).map(|index| turns.ids[index].clone());
    let children: Vec<SubagentRow> = watching
        .map_or(&[][..], |watching| watching.sessions.as_slice())
        .iter()
        .filter(|item| item.relation == WatchRelation::Child)
        .filter_map(|item| {
            let child = Child::watched(item)?;
            Some(agent_row(
                child,
                &turn_at,
                mascot_of(&item.session_id),
                followed.get(&item.session_id),
            ))
        })
        .collect();
    let watched: HashSet<&str> = children
        .iter()
        .filter_map(SubagentRow::session_id)
        .collect();
    let archived: Vec<SubagentRow> = listed
        .iter()
        .filter(|row| {
            row.archived
                && row.parent_session_id.as_deref() == Some(home.session.id.as_str())
                && !watched.contains(row.id.as_str())
        })
        .map(|row| agent_row(Child::listed(row), &turn_at, mascot_of(&row.id), None))
        .collect();
    let agents: Vec<SubagentRow> = children
        .iter()
        .filter(|row| !row.deleted())
        .cloned()
        .collect();
    let builtin: Vec<SubagentRow> = builtin_runs_of(home)
        .into_iter()
        .map(|run| {
            let turn = match run.spawning_block_id() {
                Some(block) => turns.block_turn.get(block).copied(),
                None => run
                    .started_at
                    .and_then(|at| turn_for_child(&turns.starts, at)),
            };
            let words = builtin_words(&run);
            let reason = run
                .failure_reason()
                .filter(|_| words.view.tone == AgentTone::Failed);
            SubagentRow {
                id: format!("builtin:{}", run.id),
                title: run.name.clone(),
                face: SubagentFace::Helper,
                busy: words.busy,
                view: words.view,
                reason,
                needs_you: words.needs_you,
                harness: Some(home.session.harness.to_string()),
                model: run.model.clone(),
                effort: run.native.as_ref().and_then(|native| native.effort.clone()),
                priority: words.priority,
                active: words.active,
                at: run.started_at.unwrap_or(0),
                turn_id: turn.and_then(|turn| turns.ids.get(turn).cloned()),
                kind: SubagentKind::Builtin(Box::new(run)),
            }
        })
        .collect();
    let turn_of = |row: &SubagentRow| -> i64 {
        row.turn_id
            .as_deref()
            .and_then(|id| turn_index.get(id))
            .map_or(-1, |index| *index as i64)
    };
    let latest = agents
        .iter()
        .chain(&builtin)
        .map(turn_of)
        .max()
        .unwrap_or(-1);
    let folds = |row: &SubagentRow| !row.active && turn_of(row) < latest;
    let mut earlier: Vec<(usize, &SubagentRow)> = agents
        .iter()
        .chain(&builtin)
        .enumerate()
        .filter(|(_, row)| folds(row))
        .collect();
    earlier.sort_by(|(a_index, a), (b_index, b)| {
        turn_of(b)
            .cmp(&turn_of(a))
            .then(b.at.cmp(&a.at))
            .then(b_index.cmp(a_index))
    });
    let earlier: Vec<SubagentRow> = earlier.into_iter().map(|(_, row)| row.clone()).collect();
    let count = agents.len() + builtin.len();
    SubagentPanel {
        agents: sorted(agents.iter().filter(|row| !folds(row)).cloned().collect()),
        builtin: sorted(builtin.iter().filter(|row| !folds(row)).cloned().collect()),
        earlier,
        count,
        children: children.into_iter().chain(archived).collect(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubagentSummary<'r> {
    pub count: usize,
    pub needs_you: usize,
    pub working: usize,
    pub background: usize,
    pub failed: usize,
    pub done: usize,
    pub attention: bool,
    pub faces: Vec<&'r SubagentRow>,
    pub lead: Option<&'r SubagentRow>,
}

pub fn subagent_summary<'r>(rows: &[&'r SubagentRow]) -> SubagentSummary<'r> {
    let count = |tone: AgentTone| rows.iter().filter(|row| row.view.tone == tone).count();
    let needs_you = rows.iter().filter(|row| row.needs_you).count();
    let mut faces: Vec<(usize, &SubagentRow)> = rows.iter().copied().enumerate().collect();
    faces.sort_by(|a, b| in_order(*a, *b));
    let faces: Vec<&SubagentRow> = faces.into_iter().take(3).map(|(_, row)| row).collect();
    SubagentSummary {
        count: rows.len(),
        needs_you,
        working: count(AgentTone::Run),
        background: count(AgentTone::Background),
        failed: count(AgentTone::Failed),
        done: count(AgentTone::Done),
        attention: needs_you > 0,
        lead: faces.first().copied(),
        faces,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentRuntime {
    pub harness: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentRunView {
    pub brief: String,
    pub steps: Vec<AgentStep>,
    pub result: Option<String>,
    pub ending: Option<String>,
    pub refusal: Option<String>,
    pub interactions: Vec<NativeInteraction>,
    pub controls: Option<NativeControls>,
    pub actions: NativeRunActions,
    pub runtime: SubagentRuntime,
}

fn steps_text(count: usize) -> String {
    format!("{count} step{}", if count == 1 { "" } else { "s" })
}

pub fn subagent_run_view(home: &HostSession, row: &SubagentRow) -> Option<SubagentRunView> {
    let run = row.run()?;
    let block = run
        .spawning_block_id()
        .and_then(|id| home.session.blocks.iter().find(|block| block.id() == id));
    let trail: &[AgentStep] = match block.map(|block| block.as_ref()) {
        Some(Block::Tool(tool)) => tool.agent_run.as_ref().map_or(&[], |run| &run.steps),
        _ => &[],
    };
    let settled = !row.active;
    let closing = trail.last().filter(|last| {
        settled
            && run.report.is_none()
            && last.kind == AgentStepKind::Message
            && !js_trim(&last.text).is_empty()
    });
    let shown = if closing.is_some() {
        &trail[..trail.len() - 1]
    } else {
        trail
    };
    let result = settled
        .then(|| {
            run.report
                .clone()
                .or_else(|| closing.map(|last| js_trim(&last.text).to_owned()))
        })
        .flatten()
        .filter(|result| !result.is_empty());
    let tools = trail
        .iter()
        .filter(|step| step.kind == AgentStepKind::Tool)
        .count();
    let ending = settled.then(|| match row.view.tone {
        AgentTone::Done => format!("Done · {}", steps_text(tools)),
        AgentTone::Failed => format!("Failed after {}", steps_text(tools)),
        _ => row.view.work.label.clone(),
    });
    let controls = run.native.as_ref().map(native_controls);
    let refusal = run
        .native
        .as_ref()
        .and_then(|native| native.last_operation.as_ref())
        .filter(|operation| {
            matches!(
                operation.admission,
                NativeAdmissionState::Refused | NativeAdmissionState::Uncertain
            )
        })
        .map(|operation| {
            operation
                .reason
                .clone()
                .unwrap_or_else(|| row.view.work.label.clone())
        });
    Some(SubagentRunView {
        brief: run.brief.clone(),
        steps: shown.to_vec(),
        result,
        ending,
        refusal,
        interactions: controls
            .as_ref()
            .map_or_else(Vec::new, |controls| controls.interactions.clone()),
        controls,
        actions: run.native.as_ref().map_or_else(
            || NativeRunActions {
                live: run.state == BuiltinRunState::Working,
                stop: false,
                message: false,
            },
            native_run_actions,
        ),
        runtime: SubagentRuntime {
            harness: home.session.harness.to_string(),
            model: row.model.clone(),
            effort: row.effort.clone(),
        },
    })
}

pub fn archived_side_chats(rows: &[HostSessionSummary]) -> Vec<&HostSessionSummary> {
    let mut chats: Vec<&HostSessionSummary> = rows
        .iter()
        .filter(|row| row.archived && row.parent_session_id.is_none())
        .collect();
    chats.sort_by_key(|row| std::cmp::Reverse(row.updated_at));
    chats
}
