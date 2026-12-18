use std::sync::Arc;

use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    ApprovalDecision, Block, HostSession, PendingQuestion, PreviewKind, RequestId,
    SessionCancelParams, SessionStatus, ToolBlock, TurnState, UserBlock,
};

use super::tool_calls::edit_verb;
use minicode_display::paths::display_path;
use minicode_display::tool_title::{
    ToolTitle, compose_tool_title, is_execute_tool, is_weak_tool_title,
};
use minicode_kernel::js_trim;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub request_id: RequestId,
    pub run_id: Option<String>,
    pub title: String,
    pub command: Option<String>,
    pub decided: Option<ApprovalDecision>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnRequest {
    Approval(ApprovalRequest),
    Question {
        run_id: Option<String>,
        question: PendingQuestion,
    },
}

impl TurnRequest {
    pub fn run_id(&self) -> Option<&str> {
        match self {
            TurnRequest::Approval(approval) => approval.run_id.as_deref(),
            TurnRequest::Question { run_id, .. } => run_id.as_deref(),
        }
    }

    pub fn is_waiting(&self) -> bool {
        !matches!(self, TurnRequest::Approval(approval) if approval.decided.is_some())
    }
}

pub fn decided_word(decision: ApprovalDecision) -> &'static str {
    match decision {
        ApprovalDecision::Allow => "Allowed",
        ApprovalDecision::Deny => "Denied",
        ApprovalDecision::Cancelled | ApprovalDecision::Unknown => "Cancelled",
    }
}

fn run_of(run_id: Option<&str>) -> Option<String> {
    run_id.filter(|run| !run.is_empty()).map(str::to_owned)
}

pub fn approval_command(tool: &ToolBlock) -> Option<String> {
    let preview = tool.preview.as_ref();
    if let Some(command) = preview.and_then(|preview| preview.command.as_ref()) {
        return Some(command.clone());
    }
    let shell = preview.is_some_and(|preview| preview.kind == PreviewKind::Shell)
        || is_execute_tool(tool.kind.as_deref(), Some(&tool.title));
    if !shell {
        return None;
    }
    tool.detail
        .as_deref()
        .map(js_trim)
        .filter(|detail| !detail.is_empty())
        .map(str::to_owned)
}

pub fn approval_request(block: &Block, run_id: Option<&str>, cwd: &str) -> Option<ApprovalRequest> {
    let tool = match block {
        Block::Approval(approval) => {
            return Some(ApprovalRequest {
                request_id: approval.request_id.clone(),
                run_id: run_of(run_id),
                title: approval.text.clone(),
                command: None,
                decided: approval.decided,
            });
        }
        Block::Tool(tool) => tool,
        _ => return None,
    };
    let approval = tool.approval.as_ref()?;
    let preview = tool.preview.as_ref();
    let path = preview.and_then(|preview| match preview.path.as_deref() {
        Some(path) if !path.is_empty() => Some(display_path(path, Some(cwd)).to_owned()),
        _ => preview.file_name.clone(),
    });
    let composed = compose_tool_title(ToolTitle {
        kind: tool.kind.as_deref(),
        title: Some(&tool.title),
        path: path.as_deref(),
        query: preview.and_then(|preview| preview.query.as_deref()),
        preview_kind: preview.map(|preview| preview.kind),
        cwd: Some(cwd),
        ..ToolTitle::default()
    });
    let composed = if composed.is_empty() {
        tool.title.clone()
    } else {
        composed
    };
    let title = match path.as_deref() {
        Some(path)
            if !path.is_empty()
                && preview.is_some_and(|preview| preview.kind == PreviewKind::Write)
                && is_weak_tool_title(&composed) =>
        {
            format!("{} {path}", edit_verb(&composed))
        }
        _ => composed,
    };
    Some(ApprovalRequest {
        request_id: approval.request_id.clone(),
        run_id: run_of(run_id),
        title,
        command: approval_command(tool),
        decided: approval.decided,
    })
}

fn users(blocks: &[Arc<Block>]) -> impl DoubleEndedIterator<Item = &UserBlock> {
    blocks.iter().filter_map(|block| match block.as_ref() {
        Block::User(user) => Some(user),
        _ => None,
    })
}

fn turn_runs(state: TurnState) -> bool {
    matches!(state, TurnState::Submitted | TurnState::Running)
}

fn started_by<'a>(value: &'a HostSession, run_id: &str) -> Option<&'a UserBlock> {
    users(&value.session.blocks)
        .rev()
        .find(|user| user.turn.as_ref().is_some_and(|turn| turn.run_id == run_id))
}

pub fn active_run(value: &HostSession) -> Option<&str> {
    if value.status != SessionStatus::Running {
        return None;
    }
    let run_id = value.run_id.as_deref().filter(|run| !run.is_empty())?;
    let turn = started_by(value, run_id)?.turn.as_ref()?;
    turn_runs(turn.state).then_some(run_id)
}

pub fn plan_cancel(value: &HostSession, all: bool) -> Option<SessionCancelParams> {
    let cancel = |run_id: Option<String>, agents: Option<bool>| SessionCancelParams {
        session_id: value.session.id.clone(),
        run_id,
        agents,
        app: None,
    };
    if all {
        return Some(cancel(None, Some(true)));
    }
    if let Some(run_id) = active_run(value) {
        return Some(cancel(Some(run_id.to_owned()), None));
    }
    (value.status != SessionStatus::Running && !value.session.background_tasks.is_empty())
        .then(|| cancel(None, None))
}

pub fn running_turn_harness(value: &HostSession) -> Option<&HarnessId> {
    let run_id = active_run(value)?;
    Some(&started_by(value, run_id)?.turn_model.as_ref()?.harness)
}

pub fn approvals(value: &HostSession) -> Vec<ApprovalRequest> {
    let mut run_id: Option<&str> = None;
    let mut requests = Vec::new();
    for block in &value.session.blocks {
        if let Block::User(UserBlock {
            turn: Some(turn), ..
        }) = block.as_ref()
        {
            run_id = Some(&turn.run_id);
        }
        if let Some(request) = approval_request(block, run_id, &value.session.cwd)
            && request.decided.is_none()
        {
            requests.push(request);
        }
    }
    requests
}

pub fn waiting_requests(value: &HostSession) -> Vec<TurnRequest> {
    let Some(run_id) = active_run(value) else {
        return Vec::new();
    };
    let mut requests: Vec<TurnRequest> = approvals(value)
        .into_iter()
        .filter(|request| request.run_id.as_deref() == Some(run_id))
        .map(TurnRequest::Approval)
        .collect();
    if let Some(question) = &value.session.pending_question {
        requests.push(TurnRequest::Question {
            run_id: Some(run_id.to_owned()),
            question: question.clone(),
        });
    }
    requests
}

fn open_turn_start(blocks: &[Arc<Block>]) -> Option<usize> {
    let mut latest = None;
    for (index, block) in blocks.iter().enumerate().rev() {
        let Block::User(user) = block.as_ref() else {
            continue;
        };
        if user.turn.is_some() {
            return Some(index);
        }
        latest = latest.or(Some(index));
        if user.draft {
            break;
        }
    }
    latest
}

pub fn running_turn_start(blocks: &[Arc<Block>], busy: bool) -> Option<usize> {
    let start = open_turn_start(blocks);
    let state = start.and_then(|at| match blocks[at].as_ref() {
        Block::User(user) => user.turn.as_ref().map(|turn| turn.state),
        _ => None,
    });
    let running = state.map_or(busy, turn_runs);
    running.then(|| start.unwrap_or(0))
}

pub fn turn_request(
    blocks: &[Arc<Block>],
    run_id: Option<&str>,
    cwd: &str,
    pending: Option<&PendingQuestion>,
) -> Option<TurnRequest> {
    let mut request = None;
    let mut waiting = None;
    for block in blocks {
        if let Some(found) = approval_request(block, run_id, cwd) {
            if found.decided.is_none() {
                waiting = Some(found.clone());
            }
            request = Some(found);
        }
    }
    match (waiting, pending) {
        (Some(waiting), _) => Some(TurnRequest::Approval(waiting)),
        (None, Some(question)) => Some(TurnRequest::Question {
            run_id: run_of(run_id),
            question: question.clone(),
        }),
        (None, None) => request.map(TurnRequest::Approval),
    }
}

pub fn open_request(session: &minicode_protocol::sessions::Session) -> Option<TurnRequest> {
    let blocks = &session.blocks;
    if blocks.is_empty() {
        return None;
    }
    let start = running_turn_start(blocks, session.busy)?;
    let (run_id, from) = match blocks.get(start).map(AsRef::as_ref) {
        Some(Block::User(user)) => (
            user.turn.as_ref().map(|turn| turn.run_id.as_str()),
            start + 1,
        ),
        _ => (None, start),
    };
    turn_request(
        &blocks[from..],
        run_id,
        &session.cwd,
        session.pending_question.as_ref(),
    )
    .filter(TurnRequest::is_waiting)
}
