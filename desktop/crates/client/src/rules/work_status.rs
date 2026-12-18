use std::sync::Arc;

use minicode_protocol::sessions::{
    ApprovalDecision, Block, PreviewKind, ToolBlock, ToolPreview, Wake, WakeReason,
};

use super::tool_calls::is_failed_status;
use minicode_display::tool_title::{
    ToolTitle, compose_tool_title, is_agent_tool, is_edit_tool, is_execute_tool, is_read_tool,
    is_search_tool,
};
use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Research,
    Edit,
    Run,
    Agent,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkCall<'a> {
    pub title: &'a str,
    pub kind: Option<&'a str>,
    pub status: Option<&'a str>,
    pub preview: Option<&'a ToolPreview>,
    pub background: bool,
    pub streaming: bool,
    pub approval: Option<Option<ApprovalDecision>>,
}

impl<'a> WorkCall<'a> {
    pub fn of_tool(tool: &'a ToolBlock) -> Self {
        WorkCall {
            title: &tool.title,
            kind: tool.kind.as_deref(),
            status: tool.status.as_deref(),
            preview: tool.preview.as_ref(),
            background: tool.background,
            streaming: tool.streaming,
            approval: tool.approval.as_ref().map(|approval| approval.decided),
        }
    }

    fn preview_kind(&self) -> Option<PreviewKind> {
        self.preview.map(|preview| preview.kind)
    }

    fn preview_path(&self) -> Option<&'a str> {
        self.preview
            .and_then(|preview| preview.path.as_deref().or(preview.file_name.as_deref()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkItemKind<'a> {
    Thought,
    Prose,
    Note,
    Status,
    Other,
    Call(WorkCall<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkItem<'a> {
    pub id: &'a str,
    pub kind: WorkItemKind<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkStatus {
    pub key: String,
    pub label: String,
    pub live: bool,
    pub wave: bool,
}

const THINKING: [&str; 4] = [
    "Thinking…",
    "Pondering…",
    "Considering…",
    "Working it through…",
];

pub fn work_items_of_blocks(blocks: &[Arc<Block>]) -> Vec<WorkItem<'_>> {
    blocks
        .iter()
        .map(|block| {
            let kind = match block.as_ref() {
                Block::Reasoning(reasoning) if !js_trim(&reasoning.text).is_empty() => {
                    WorkItemKind::Thought
                }
                Block::Assistant(assistant) if !js_trim(&assistant.text).is_empty() => {
                    WorkItemKind::Prose
                }
                Block::System(system) if system.question_answer.is_some() => WorkItemKind::Other,
                Block::System(system) if system.interjection.is_some() => WorkItemKind::Note,
                Block::System(_) => WorkItemKind::Status,
                Block::Approval(approval) => WorkItemKind::Call(WorkCall {
                    title: &approval.text,
                    kind: None,
                    status: None,
                    preview: None,
                    background: false,
                    streaming: false,
                    approval: Some(approval.decided),
                }),
                Block::Tool(tool)
                    if !tool
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("tasks")) =>
                {
                    WorkItemKind::Call(WorkCall::of_tool(tool))
                }
                _ => WorkItemKind::Other,
            };
            WorkItem {
                id: block.id(),
                kind,
            }
        })
        .collect()
}

pub fn call_needs_approval(call: &WorkCall) -> bool {
    matches!(call.approval, Some(None))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Pending,
    Accepted,
    Rejected,
}

pub fn call_state(call: &WorkCall) -> CallState {
    let status = call.status.unwrap_or("").to_lowercase();
    let decided = call.approval.flatten();
    if decided == Some(ApprovalDecision::Deny) || is_failed_status(Some(&status)) {
        return CallState::Rejected;
    }
    if call_needs_approval(call) {
        return CallState::Pending;
    }
    if status == "completed" || status == "success" {
        return CallState::Accepted;
    }
    if call.streaming || matches!(status.as_str(), "in_progress" | "pending" | "running") {
        return CallState::Pending;
    }
    if matches!(
        decided,
        Some(ApprovalDecision::Allow | ApprovalDecision::Cancelled)
    ) || status.is_empty()
    {
        return CallState::Accepted;
    }
    CallState::Pending
}

fn call_label(call: &WorkCall) -> String {
    let label = compose_tool_title(ToolTitle {
        kind: call.kind,
        title: Some(call.title),
        path: call.preview_path(),
        query: call.preview.and_then(|preview| preview.query.as_deref()),
        command: None,
        skill: None,
        preview_kind: call.preview_kind(),
        cwd: None,
    });
    if label.is_empty() {
        "Working".to_owned()
    } else {
        label
    }
}

fn starts_with_word_ci<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    words.iter().find_map(|word| {
        let head = text.get(..word.len())?;
        head.eq_ignore_ascii_case(word).then(|| &text[word.len()..])
    })
}

fn word_then_target<'a>(label: &'a str, words: &[&str]) -> Option<&'a str> {
    let rest = starts_with_word_ci(label, words)?;
    let target = rest.trim_start_matches(js_space);
    (target.len() < rest.len() && !target.is_empty()).then_some(target)
}

fn labelled_target<'a>(label: &'a str, words: &[&str]) -> Option<&'a str> {
    word_then_target(label, words).filter(|target| !target.contains(is_js_line_break))
}

fn is_js_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn starts_with_whole_word(label: &str, words: &[&str]) -> bool {
    starts_with_word_ci(label, words).is_some_and(|rest| {
        !rest
            .chars()
            .next()
            .is_some_and(|next| next.is_ascii_alphanumeric() || next == '_')
    })
}

pub fn work_call_kind(call: &WorkCall) -> WorkKind {
    let label = call_label(call);
    let preview = call.preview_kind();
    let title = Some(call.title);
    if is_agent_tool(call.kind, title) {
        return WorkKind::Agent;
    }
    if is_edit_tool(call.kind, title, preview) {
        return WorkKind::Edit;
    }
    if is_search_tool(call.kind, title, preview) || is_read_tool(call.kind, title, preview) {
        return WorkKind::Research;
    }
    if word_then_target(&label, &["Edit", "Write"]).is_some() {
        return WorkKind::Edit;
    }
    if starts_with_whole_word(&label, &["Read", "List", "Find"]) {
        return WorkKind::Research;
    }
    if is_execute_tool(call.kind, title) {
        return WorkKind::Run;
    }
    WorkKind::Other
}

pub fn subagent_failure_summary(items: &[WorkItem]) -> Option<String> {
    let failed = items
        .iter()
        .filter(|item| match &item.kind {
            WorkItemKind::Call(call) => {
                is_agent_tool(call.kind, Some(call.title))
                    && call_state(call) == CallState::Rejected
            }
            _ => false,
        })
        .count();
    match failed {
        0 => None,
        1 => Some("Subagent failed".to_owned()),
        count => Some(format!("{count} subagents failed")),
    }
}

#[derive(Default)]
struct Tally {
    order: Vec<WorkKind>,
    reads: Vec<String>,
    edits: Vec<String>,
    searches: usize,
    runs: usize,
    background: usize,
    background_live: usize,
    agents: usize,
    others: usize,
    notes: usize,
}

fn add_target(targets: &mut Vec<String>, target: String) {
    if !targets.contains(&target) {
        targets.push(target);
    }
}

fn tally(items: &[WorkItem]) -> Tally {
    let mut result = Tally::default();
    for item in items {
        let call = match &item.kind {
            WorkItemKind::Note => {
                result.notes += 1;
                continue;
            }
            WorkItemKind::Call(call) => call,
            _ => continue,
        };
        let label = call_label(call);
        let labelled = labelled_target(&label, &["Read", "List", "Edit", "Write"]);
        let target = call
            .preview_path()
            .or(labelled)
            .unwrap_or(item.id)
            .to_owned();
        let kind = work_call_kind(call);
        if !result.order.contains(&kind) {
            result.order.push(kind);
        }
        match kind {
            WorkKind::Edit => add_target(&mut result.edits, target),
            WorkKind::Agent => result.agents += 1,
            WorkKind::Run if call.background => {
                result.background += 1;
                if call_state(call) == CallState::Pending {
                    result.background_live += 1;
                }
            }
            WorkKind::Run => result.runs += 1,
            WorkKind::Research => {
                if starts_with_whole_word(&label, &["Find"])
                    || is_search_tool(call.kind, Some(call.title), call.preview_kind())
                {
                    result.searches += 1;
                } else {
                    add_target(&mut result.reads, target);
                }
            }
            WorkKind::Other => result.others += 1,
        }
    }
    result
}

fn leaf_name(path: &str) -> &str {
    path.trim_matches('\t')
        .trim_end_matches(['/', '\\'])
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or("")
}

fn file_label(order: &[String]) -> String {
    match order {
        [only] => {
            let leaf = leaf_name(only);
            if leaf.is_empty() {
                only.clone()
            } else {
                leaf.to_owned()
            }
        }
        _ => format!("{} files", order.len()),
    }
}

fn tense(live: bool, now: &str, done: &str) -> String {
    if live { now } else { done }.to_owned()
}

fn kind_summary(kind: WorkKind, counts: &Tally, live: bool) -> String {
    match kind {
        WorkKind::Edit => format!(
            "{} {}",
            tense(live, "Editing", "Edited"),
            file_label(&counts.edits)
        ),
        WorkKind::Research if !counts.reads.is_empty() && counts.searches == 0 => format!(
            "{} {}",
            tense(live, "Reading", "Read"),
            file_label(&counts.reads)
        ),
        WorkKind::Research if counts.reads.is_empty() => {
            tense(live, "Searching the project", "Searched the project")
        }
        WorkKind::Research => tense(live, "Exploring the project", "Explored the project"),
        WorkKind::Run if counts.background_live > 0 => "Running in background".to_owned(),
        WorkKind::Run if counts.runs == 0 && counts.background > 0 => {
            "Finished in background".to_owned()
        }
        WorkKind::Run if counts.runs == 1 => tense(live, "Running a command", "Ran a command"),
        WorkKind::Run => format!("{} {} commands", tense(live, "Running", "Ran"), counts.runs),
        WorkKind::Agent if counts.agents == 1 => {
            tense(live, "Running a subagent", "Ran a subagent")
        }
        WorkKind::Agent => format!(
            "{} {} subagents",
            tense(live, "Running", "Ran"),
            counts.agents
        ),
        WorkKind::Other if counts.others == 1 => tense(live, "Running a tool", "Ran a tool"),
        WorkKind::Other => format!("{} {} tools", tense(live, "Running", "Ran"), counts.others),
    }
}

pub fn work_summary_line(items: &[WorkItem], live: bool) -> String {
    let counts = tally(items);
    let notes = match counts.notes {
        0 => None,
        1 => Some("1 note".to_owned()),
        count => Some(format!("{count} notes")),
    };
    if counts.order.is_empty() {
        if let Some(notes) = notes {
            return notes;
        }
        if !items.is_empty() && items.iter().all(|item| item.kind == WorkItemKind::Status) {
            return "Status update".to_owned();
        }
        return tense(live, "Thinking", "Thought");
    }
    let running = live
        .then(|| {
            items.iter().rev().find_map(|item| match &item.kind {
                WorkItemKind::Call(call) => Some(work_call_kind(call)),
                _ => None,
            })
        })
        .flatten();
    counts
        .order
        .iter()
        .map(|kind| kind_summary(*kind, &counts, Some(*kind) == running))
        .chain(notes)
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundTasks {
    Titles(Vec<String>),
    Count(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundWork {
    pub tasks: BackgroundTasks,
    pub agents: Option<u32>,
}

impl BackgroundWork {
    fn count(&self) -> usize {
        match &self.tasks {
            BackgroundTasks::Titles(titles) => titles.len(),
            BackgroundTasks::Count(count) => *count,
        }
    }

    fn titles(&self) -> &[String] {
        match &self.tasks {
            BackgroundTasks::Titles(titles) => titles,
            BackgroundTasks::Count(_) => &[],
        }
    }
}

pub fn background_work_of(tasks: BackgroundTasks, agents: Option<u32>) -> Option<BackgroundWork> {
    let work = BackgroundWork { tasks, agents };
    (work.count() > 0).then_some(work)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTaskGroup {
    pub count: usize,
    pub titles: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTaskGroups {
    pub total: usize,
    pub agents: BackgroundTaskGroup,
    pub commands: BackgroundTaskGroup,
}

pub fn background_task_groups(work: &BackgroundWork) -> BackgroundTaskGroups {
    let total = work.count();
    let agents = (work.agents.unwrap_or(0) as usize).min(total);
    let titles = match &work.tasks {
        BackgroundTasks::Titles(titles) => Some(titles),
        BackgroundTasks::Count(_) => None,
    };
    BackgroundTaskGroups {
        total,
        agents: BackgroundTaskGroup {
            count: agents,
            titles: titles.map(|titles| titles[..agents].to_vec()),
        },
        commands: BackgroundTaskGroup {
            count: total - agents,
            titles: titles.map(|titles| titles[agents..].to_vec()),
        },
    }
}

fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

pub fn background_wait_status(work: &BackgroundWork) -> WorkStatus {
    let groups = background_task_groups(work);
    let (agents, commands) = (groups.agents.count, groups.commands.count);
    let kinds = match (agents, commands) {
        (0, 1) => "Background command".to_owned(),
        (0, _) => plural(commands, "background command"),
        (1, 0) => "Background agent".to_owned(),
        (_, 0) => plural(agents, "background agent"),
        _ => format!(
            "{}, {}",
            plural(agents, "background agent"),
            plural(commands, "command")
        ),
    };
    let titles = work.titles();
    let suffix = if titles.is_empty() {
        String::new()
    } else {
        format!(" · {}", titles.join(", "))
    };
    WorkStatus {
        key: if agents > 0 {
            "background-agents"
        } else {
            "background"
        }
        .to_owned(),
        label: format!("{kinds}{suffix}…"),
        live: true,
        wave: true,
    }
}

pub fn work_status(
    items: &[WorkItem],
    live: bool,
    question: bool,
    background: Option<&BackgroundWork>,
) -> WorkStatus {
    if !live {
        return WorkStatus {
            key: "summary".to_owned(),
            label: subagent_failure_summary(items)
                .unwrap_or_else(|| work_summary_line(items, false)),
            live: false,
            wave: false,
        };
    }
    let waiting = items.iter().find(|item| match &item.kind {
        WorkItemKind::Call(call) => call_needs_approval(call),
        _ => false,
    });
    if let Some(waiting) = waiting {
        return WorkStatus {
            key: format!("approval:{}", waiting.id),
            label: "Waiting for approval…".to_owned(),
            live: true,
            wave: false,
        };
    }
    if question {
        return WorkStatus {
            key: "question".to_owned(),
            label: "Asking a question…".to_owned(),
            live: true,
            wave: false,
        };
    }
    let mut thought: i64 = -1;
    let mut latest: Option<&WorkItem> = None;
    for item in items {
        match item.kind {
            WorkItemKind::Thought | WorkItemKind::Prose => {
                thought += 1;
                latest = Some(item);
            }
            WorkItemKind::Call(_) => latest = Some(item),
            _ => {}
        }
    }
    let Some(WorkItem {
        id,
        kind: WorkItemKind::Call(call),
    }) = latest
    else {
        if let Some(background) = background.filter(|work| work.count() > 0) {
            return background_wait_status(background);
        }
        return WorkStatus {
            key: latest.map_or("thinking", |item| item.id).to_owned(),
            label: THINKING[thought.max(0) as usize % THINKING.len()].to_owned(),
            live: true,
            wave: true,
        };
    };
    let label = match call.kind {
        Some("wait") if call.status == Some("in_progress") => "Waiting…",
        Some("wait") => {
            if let Some(background) = background.filter(|work| work.count() > 0) {
                return background_wait_status(background);
            }
            "Working…"
        }
        _ => match work_call_kind(call) {
            WorkKind::Research
                if is_read_tool(call.kind, Some(call.title), call.preview_kind()) =>
            {
                "Reading file…"
            }
            WorkKind::Research => "Exploring project…",
            WorkKind::Run => "Running command…",
            WorkKind::Edit => "Editing file…",
            WorkKind::Agent => "Running agent…",
            WorkKind::Other => "Using tool…",
        },
    };
    WorkStatus {
        key: (*id).to_owned(),
        label: label.to_owned(),
        live: true,
        wave: true,
    }
}

pub fn wake_line(wake: &Wake) -> String {
    let summary = wake
        .summary
        .as_deref()
        .and_then(|summary| js_trim(summary).split('\n').next())
        .map(js_trim)
        .filter(|summary| !summary.is_empty());
    match (wake.reason, summary) {
        (WakeReason::Fallback, Some(summary)) => summary.to_owned(),
        (WakeReason::Fallback, None) => "Continued on a fallback model".to_owned(),
        (WakeReason::Background, Some(summary)) => {
            format!("Background task finished · {summary}")
        }
        (WakeReason::Background, None) => "Background task finished".to_owned(),
        _ => "Agent continued".to_owned(),
    }
}
