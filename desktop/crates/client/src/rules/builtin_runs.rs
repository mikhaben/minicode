use std::collections::{HashMap, HashSet};

use minicode_protocol::sessions::{
    AgentStep, AgentStepKind, Block, HostSession, NativeAdmissionState, NativeAgent,
    NativeExecutionState, SessionStatus, ToolBlock,
};

use super::appearance::project_mascot;
use super::native_agents::{NativeStatusKind, native_agent_status};
use super::subagents::{subagent_brief, subagent_name};
use super::work_status::{
    CallState, WorkCall, WorkItem, WorkItemKind, WorkStatus, call_needs_approval, call_state,
    work_status,
};
use minicode_display::tool_title::is_agent_tool;
use minicode_kernel::js_trim;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinRunState {
    Working,
    Done,
    Failed,
    Stopped,
}

impl BuiltinRunState {
    pub fn as_str(self) -> &'static str {
        match self {
            BuiltinRunState::Working => "working",
            BuiltinRunState::Done => "done",
            BuiltinRunState::Failed => "failed",
            BuiltinRunState::Stopped => "stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltinRun {
    pub id: String,
    pub name: String,
    pub brief: String,
    pub model: Option<String>,
    pub mascot: &'static str,
    pub state: BuiltinRunState,
    pub status: WorkStatus,
    pub tag: Option<String>,
    pub report: Option<String>,
    pub started_at: Option<i64>,
    pub ended_by: Option<i64>,
    pub native: Option<NativeAgent>,
    pub block_id: Option<String>,
}

impl BuiltinRun {
    pub fn is_running(&self) -> bool {
        self.native
            .as_ref()
            .map_or(self.state == BuiltinRunState::Working, |agent| {
                native_agent_status(agent).kind == NativeStatusKind::Running
            })
    }

    pub fn spawning_block_id(&self) -> Option<&str> {
        match (&self.block_id, &self.native) {
            (Some(block), _) => Some(block),
            (None, None) => Some(&self.id),
            (None, Some(_)) => None,
        }
    }

    pub fn failure_reason(&self) -> Option<String> {
        self.native
            .as_ref()
            .and_then(|native| native.last_operation.as_ref())
            .filter(|operation| operation.admission == NativeAdmissionState::Refused)
            .and_then(|operation| operation.reason.clone())
            .or_else(|| self.report.clone())
    }
}

fn opened_turn(block: &Block) -> Option<i64> {
    match block {
        Block::User(user) if !user.draft => user.started_at,
        _ => None,
    }
}

fn spawn_turn_ends<'a>(blocks: &[&'a Block]) -> HashMap<&'a str, i64> {
    let mut ends = HashMap::new();
    let mut calls: Vec<&str> = Vec::new();
    let mut next_turn: Option<i64> = None;
    for block in blocks.iter().rev() {
        match block {
            Block::Tool(tool) if spawned_agent(tool) => calls.push(&tool.id),
            Block::User(user) => {
                let Some(opened) = opened_turn(block) else {
                    continue;
                };
                let end = user.turn.as_ref().and_then(|turn| turn.ended_at);
                let calls = std::mem::take(&mut calls);
                if let Some(end) = end.or(next_turn) {
                    ends.extend(calls.into_iter().map(|id| (id, end)));
                }
                next_turn = Some(opened);
            }
            _ => {}
        }
    }
    ends
}

fn step_item(step: &AgentStep) -> WorkItem<'_> {
    let kind = match step.kind {
        AgentStepKind::Tool => WorkItemKind::Call(WorkCall {
            title: &step.text,
            kind: step.tool_kind.as_deref(),
            status: step.status.as_deref(),
            preview: step.preview.as_ref(),
            background: false,
            streaming: false,
            approval: None,
        }),
        AgentStepKind::Reasoning if !js_trim(&step.text).is_empty() => WorkItemKind::Thought,
        AgentStepKind::Message if !js_trim(&step.text).is_empty() => WorkItemKind::Prose,
        _ => WorkItemKind::Other,
    };
    WorkItem { id: &step.id, kind }
}

fn still(key: &str, label: &str) -> WorkStatus {
    WorkStatus {
        key: key.to_owned(),
        label: label.to_owned(),
        live: false,
        wave: false,
    }
}

fn run_status(state: BuiltinRunState, steps: &[AgentStep]) -> WorkStatus {
    match state {
        BuiltinRunState::Working => {
            let items: Vec<WorkItem> = steps.iter().map(step_item).collect();
            let status = work_status(&items, true, false, None);
            WorkStatus {
                key: status.label.clone(),
                ..status
            }
        }
        BuiltinRunState::Failed => still("failed", "Failed"),
        BuiltinRunState::Stopped => still("stopped", "Stopped"),
        BuiltinRunState::Done => still("done", "Done"),
    }
}

fn run_steps(block: Option<&ToolBlock>) -> &[AgentStep] {
    block
        .and_then(|block| block.agent_run.as_ref())
        .map_or(&[], |run| run.steps.as_slice())
}

fn run_label(block: &ToolBlock) -> &str {
    block
        .agent_run
        .as_ref()
        .map(|run| js_trim(&run.name))
        .filter(|name| !name.is_empty())
        .unwrap_or(&block.title)
}

fn run_brief(block: &ToolBlock) -> String {
    block
        .agent_run
        .as_ref()
        .and_then(|run| run.prompt.as_deref())
        .map(js_trim)
        .filter(|prompt| !prompt.is_empty())
        .map_or_else(|| subagent_brief(run_label(block)), str::to_owned)
}

fn report_of(block: &ToolBlock, state: BuiltinRunState) -> Option<String> {
    matches!(state, BuiltinRunState::Done | BuiltinRunState::Failed)
        .then(|| block.detail.as_deref().map(js_trim))
        .flatten()
        .filter(|report| !report.is_empty())
        .map(str::to_owned)
}

fn native_run(
    agent: &NativeAgent,
    block: Option<&ToolBlock>,
    turn_start: Option<i64>,
) -> BuiltinRun {
    let execution = agent.execution.as_ref();
    let state = match execution.map(|execution| execution.state) {
        Some(
            NativeExecutionState::Running
            | NativeExecutionState::Starting
            | NativeExecutionState::Waiting,
        ) => BuiltinRunState::Working,
        Some(NativeExecutionState::Settled) => BuiltinRunState::Done,
        Some(NativeExecutionState::Failed) => BuiltinRunState::Failed,
        _ => BuiltinRunState::Stopped,
    };
    let status = native_agent_status(agent);
    let words = match status.kind {
        NativeStatusKind::Running => run_status(BuiltinRunState::Working, run_steps(block)),
        kind => still(
            match kind {
                NativeStatusKind::Waiting => "needs",
                NativeStatusKind::Ended => "ended",
                NativeStatusKind::Unavailable => "unavailable",
                NativeStatusKind::Unknown | NativeStatusKind::Running => "unknown",
            },
            status.words.as_deref().unwrap_or_default(),
        ),
    };
    BuiltinRun {
        id: agent.id.clone(),
        name: agent.name.clone(),
        brief: block.map_or_else(String::new, run_brief),
        model: agent.model.clone().or_else(|| {
            block
                .and_then(|block| block.agent_run.as_ref())
                .and_then(|run| run.model.clone())
        }),
        mascot: project_mascot(&agent.name, None).name,
        state,
        status: if status.failed {
            WorkStatus {
                key: "failed".to_owned(),
                ..words
            }
        } else {
            words
        },
        tag: status
            .words
            .clone()
            .filter(|_| status.kind == NativeStatusKind::Running),
        report: block.and_then(|block| report_of(block, state)),
        started_at: execution
            .and_then(|execution| execution.started_at)
            .or(turn_start),
        ended_by: None,
        native: Some(agent.clone()),
        block_id: block.map(|block| block.id.clone()),
    }
}

fn spawned_agent(tool: &ToolBlock) -> bool {
    let call = WorkCall::of_tool(tool);
    !call_needs_approval(&call) && is_agent_tool(call.kind, Some(call.title))
}

pub fn builtin_runs_of(value: &HostSession) -> Vec<BuiltinRun> {
    let session = &value.session;
    let blocks: Vec<&Block> = session.blocks.iter().map(|block| block.as_ref()).collect();
    let background = &session.background_tasks;
    let working = value.status == SessionStatus::Running || session.busy || !background.is_empty();
    let start = blocks
        .iter()
        .rposition(|block| opened_turn(block).is_some())
        .unwrap_or(0);
    let mut runs: Vec<&ToolBlock> = Vec::new();
    let mut live: HashSet<&str> = HashSet::new();
    let mut starts: HashMap<&str, i64> = HashMap::new();
    let mut turn_start: Option<i64> = None;
    for (index, block) in blocks.iter().enumerate() {
        if let Some(at) = opened_turn(block) {
            turn_start = Some(at);
            continue;
        }
        let Block::Tool(tool) = block else {
            continue;
        };
        if !spawned_agent(tool) {
            continue;
        }
        runs.push(tool);
        if let Some(at) = turn_start {
            starts.insert(&tool.id, at);
        }
        let pending = call_state(&WorkCall::of_tool(tool)) == CallState::Pending;
        if pending && ((working && index >= start) || background.contains(&tool.title)) {
            live.insert(&tool.id);
        }
    }
    let spawning = |agent: &NativeAgent| {
        runs.iter().rev().copied().find(|tool| {
            tool.call_id
                .as_ref()
                .is_some_and(|call| agent.source_call_ids.contains(call))
        })
    };
    let mut native_by_block: HashMap<&str, Vec<&NativeAgent>> = HashMap::new();
    let mut linked: HashSet<&str> = HashSet::new();
    for agent in &session.native_agents {
        if let Some(tool) = spawning(agent) {
            native_by_block.entry(&tool.id).or_default().push(agent);
            linked.insert(&agent.id);
        }
    }
    let ends = spawn_turn_ends(&blocks);
    let mut result: Vec<BuiltinRun> = Vec::new();
    for tool in &runs {
        let started_at = starts.get(tool.id.as_str()).copied();
        if let Some(agents) = native_by_block.get(tool.id.as_str()) {
            result.extend(
                agents
                    .iter()
                    .map(|agent| native_run(agent, Some(tool), started_at)),
            );
            continue;
        }
        let restart_of_a_shown_agent = tool.call_id.as_ref().is_some_and(|call| {
            session.native_agents.iter().any(|agent| {
                linked.contains(agent.id.as_str()) && agent.source_call_ids.contains(call)
            })
        });
        if restart_of_a_shown_agent {
            continue;
        }
        let label = run_label(tool);
        let name = subagent_name(label);
        let state = if live.contains(tool.id.as_str()) {
            BuiltinRunState::Working
        } else {
            match call_state(&WorkCall::of_tool(tool)) {
                CallState::Rejected => BuiltinRunState::Failed,
                CallState::Pending => BuiltinRunState::Stopped,
                CallState::Accepted => BuiltinRunState::Done,
            }
        };
        result.push(BuiltinRun {
            id: tool.id.clone(),
            brief: run_brief(tool),
            mascot: project_mascot(&name, None).name,
            name,
            state,
            status: run_status(state, run_steps(Some(tool))),
            model: tool.agent_run.as_ref().and_then(|run| run.model.clone()),
            tag: None,
            report: report_of(tool, state),
            started_at,
            ended_by: ends.get(tool.id.as_str()).copied(),
            native: None,
            block_id: None,
        });
    }
    result.extend(
        session
            .native_agents
            .iter()
            .filter(|agent| !linked.contains(agent.id.as_str()))
            .map(|agent| native_run(agent, None, None)),
    );
    result
}
