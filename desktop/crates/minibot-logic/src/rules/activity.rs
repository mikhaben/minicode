use std::collections::HashMap;
use std::sync::Arc;

use minicode_app_client::rules::activity::{
    ActivityGroup, ActivityKind, ActivityStep, activity_groups,
};
use minicode_app_client::rules::session_turns::{AgentTurnView, ReplyPart, TurnViewState};
use minicode_app_client::rules::work_status::{
    CallState, WorkCall, call_state, work_items_of_blocks, work_summary_line,
};
use minicode_display::tool_title::is_agent_tool;
use minicode_protocol::sessions::{Block, NativeAgent};

use super::agent_status::{AgentStatusView, tool_agent_status, turn_agent_status};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundCommandRow {
    pub id: String,
    pub title: String,
    pub state: CallState,
    pub view: AgentStatusView,
}

pub fn background_command_rows(
    blocks: &[Arc<Block>],
    native_agents: Option<&[NativeAgent]>,
) -> Vec<BackgroundCommandRow> {
    blocks
        .iter()
        .filter_map(|block| {
            let Block::Tool(tool) = block.as_ref() else {
                return None;
            };
            let native = tool.call_id.as_ref().is_some_and(|call| {
                native_agents.is_some_and(|agents| {
                    agents
                        .iter()
                        .any(|agent| agent.source_call_ids.contains(call))
                })
            });
            if !tool.background
                || tool.agent_run.is_some()
                || is_agent_tool(tool.kind.as_deref(), Some(&tool.title))
                || native
            {
                return None;
            }
            let step = activity_groups(std::slice::from_ref(block), false)
                .into_iter()
                .next()?
                .steps
                .into_iter()
                .next()?;
            let state = call_state(&WorkCall::of_tool(tool));
            Some(BackgroundCommandRow {
                id: tool.id.clone(),
                title: step.title.clone(),
                state,
                view: tool_agent_status(state, &step),
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundOutput {
    pub step: ActivityStep,
    pub context: Vec<String>,
    pub output: Option<String>,
}

impl BackgroundOutput {
    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }
}

fn unique<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for value in values.into_iter().flatten() {
        if !value.is_empty() && !kept.iter().any(|seen| seen == value) {
            kept.push(value.to_owned());
        }
    }
    kept
}

pub fn background_output(
    blocks: &[Arc<Block>],
    native_agents: Option<&[NativeAgent]>,
    block_id: &str,
) -> Option<BackgroundOutput> {
    let block = blocks.iter().find(|block| block.id() == block_id)?;
    let Block::Tool(tool) = block.as_ref() else {
        return None;
    };
    background_command_rows(std::slice::from_ref(block), native_agents).first()?;
    let mut step = activity_groups(std::slice::from_ref(block), false)
        .into_iter()
        .next()?
        .steps
        .into_iter()
        .next()?;
    let preview = tool.preview.as_ref();
    let renamed = step.kind == ActivityKind::Run && step.title != tool.title;
    let context = unique([
        preview.and_then(|preview| preview.path.as_deref()),
        preview.and_then(|preview| preview.file_name.as_deref()),
        renamed.then_some(tool.title.as_str()),
    ]);
    let recorded = unique([
        preview.and_then(|preview| preview.output.as_deref()),
        tool.detail.as_deref(),
    ]);
    let detail = unique(
        context
            .iter()
            .chain(&recorded)
            .map(|line| Some(line.as_str())),
    );
    step.detail = (!detail.is_empty()).then(|| detail.join("\n\n"));
    let output = (!recorded.is_empty()).then(|| recorded.join("\n\n"));
    Some(BackgroundOutput {
        step,
        context,
        output,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityBatch {
    pub id: String,
    pub summary: String,
    pub failed: bool,
    pub steps: Vec<ActivityStep>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TurnEntry {
    Part(ReplyPart),
    Batch(ActivityBatch),
    Background(BackgroundCommandRow),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TurnActivity {
    pub entries: Vec<TurnEntry>,
    pub status: AgentStatusView,
    pub live: Option<Vec<ActivityStep>>,
}

fn batch_of(group: ActivityGroup, blocks: &[Arc<Block>]) -> ActivityBatch {
    let summary = if group.failed {
        group.summary
    } else {
        let ids: Vec<&str> = group.steps.iter().map(|step| step.id.as_str()).collect();
        let picked: Vec<Arc<Block>> = blocks
            .iter()
            .filter(|block| ids.contains(&block.id()))
            .cloned()
            .collect();
        work_summary_line(&work_items_of_blocks(&picked), false)
    };
    ActivityBatch {
        id: group.id,
        summary,
        failed: group.failed,
        steps: group.steps,
    }
}

fn part_id(part: &ReplyPart) -> &str {
    match part {
        ReplyPart::Markdown { id, .. }
        | ReplyPart::Tasks { id, .. }
        | ReplyPart::Image { id, .. }
        | ReplyPart::Visual { id, .. } => id,
    }
}

pub fn turn_activity(turn: &AgentTurnView, native_agents: Option<&[NativeAgent]>) -> TurnActivity {
    let status = turn_agent_status(turn);
    let running = turn.state == TurnViewState::Running && !turn.continues;
    let at: HashMap<&str, usize> = turn
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.id(), index))
        .collect();
    let position = |id: &str| at.get(id).copied().unwrap_or(turn.blocks.len());
    let rows = background_command_rows(&turn.blocks, native_agents);
    let mut groups = Vec::new();
    let mut segment: Vec<Arc<Block>> = Vec::new();
    for block in &turn.blocks {
        if rows.iter().any(|row| row.id == block.id()) {
            groups.extend(activity_groups(&segment, running));
            segment.clear();
        } else {
            segment.push(block.clone());
        }
    }
    groups.extend(activity_groups(&segment, running));
    let mut entries: Vec<(usize, TurnEntry)> = turn
        .parts
        .iter()
        .map(|part| (position(part_id(part)), TurnEntry::Part(part.clone())))
        .chain(groups.into_iter().map(|group| {
            (
                position(&group.id),
                TurnEntry::Batch(batch_of(group, &turn.blocks)),
            )
        }))
        .chain(
            rows.into_iter()
                .map(|row| (position(&row.id), TurnEntry::Background(row))),
        )
        .collect();
    entries.sort_by_key(|(at, _)| *at);
    let mut entries: Vec<TurnEntry> = entries.into_iter().map(|(_, entry)| entry).collect();
    if running && !turn.streaming && !turn.request_open {
        let steps = match entries.last() {
            Some(TurnEntry::Batch(_)) => match entries.pop() {
                Some(TurnEntry::Batch(batch)) => batch.steps,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        return TurnActivity {
            entries,
            status,
            live: Some(steps),
        };
    }
    TurnActivity {
        entries,
        status,
        live: None,
    }
}
