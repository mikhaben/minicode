use std::sync::Arc;

use minicode_protocol::sessions::{Block, PreviewKind, ToolBlock};

use super::tool_calls::is_failed_status;
use super::work_status::{CallState, WorkCall, call_state};
use minicode_display::shell_intent::{format_shell_intent, infer_shell_intent};
use minicode_display::tool_title::{
    ToolTitle, compose_tool_title, is_agent_tool, is_edit_tool, is_execute_tool, is_read_tool,
    is_search_tool, is_weak_tool_title,
};
use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityKind {
    Read,
    Search,
    Edit,
    Run,
    Web,
    Agent,
    Thinking,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityStep {
    pub id: String,
    pub kind: ActivityKind,
    pub title: String,
    pub status: String,
    pub failed: bool,
    pub active: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityGroup {
    pub id: String,
    pub steps: Vec<ActivityStep>,
    pub summary: String,
    pub failed: bool,
}

pub fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

fn plain_text(value: Option<&str>) -> Option<&str> {
    let value = value?;
    if js_trim(value).is_empty() || serde_json::from_str::<serde_json::Value>(value).is_ok() {
        return None;
    }
    Some(value)
}

fn strip_verb(title: &str) -> &str {
    ["reading", "read", "edited", "edit", "write", "update"]
        .iter()
        .find_map(|word| {
            let head = title.get(..word.len())?;
            let rest = &title[word.len()..];
            let trimmed = rest.trim_start_matches(js_space);
            (head.eq_ignore_ascii_case(word) && trimmed.len() < rest.len()).then_some(trimmed)
        })
        .unwrap_or(title)
}

fn tool_kind(tool: &ToolBlock) -> ActivityKind {
    let kind = tool.kind.as_deref();
    let title = Some(tool.title.as_str());
    let preview = tool.preview.as_ref().map(|preview| preview.kind);
    if is_agent_tool(kind, title) || tool.agent_run.is_some() {
        ActivityKind::Agent
    } else if kind.is_some_and(|kind| {
        [
            "web",
            "web_search",
            "websearch",
            "webfetch",
            "fetch",
            "browse",
        ]
        .iter()
        .any(|web| kind.eq_ignore_ascii_case(web))
    }) || tool
        .title
        .to_ascii_lowercase()
        .starts_with("search the web")
        || tool.title.to_ascii_lowercase().starts_with("websearch")
    {
        ActivityKind::Web
    } else if is_execute_tool(kind, title) || preview == Some(PreviewKind::Shell) {
        ActivityKind::Run
    } else if is_edit_tool(kind, title, preview) {
        ActivityKind::Edit
    } else if is_read_tool(kind, title, preview) {
        ActivityKind::Read
    } else if is_search_tool(kind, title, preview) {
        ActivityKind::Search
    } else {
        ActivityKind::Other
    }
}

fn tool_title(tool: &ToolBlock, category: ActivityKind, path: Option<&str>) -> String {
    let preview = tool.preview.as_ref();
    let mut title = compose_tool_title(ToolTitle {
        kind: tool.kind.as_deref(),
        title: Some(&tool.title),
        path: path.map(basename),
        query: preview.and_then(|preview| preview.query.as_deref()),
        command: None,
        skill: None,
        preview_kind: preview.map(|preview| preview.kind),
        cwd: None,
    });
    if category == ActivityKind::Run {
        if let Some(intent) = infer_shell_intent(&tool.title) {
            if let Some(formatted) =
                format_shell_intent(&intent, intent.path.as_deref().map(basename), None)
            {
                title = formatted;
            }
        } else if is_weak_tool_title(&title) {
            title = "Run a command".to_owned();
        }
    }
    if matches!(category, ActivityKind::Read | ActivityKind::Edit) && path.is_none() {
        let verb = if category == ActivityKind::Read {
            "Read"
        } else {
            "Edit"
        };
        title = format!("{verb} {}", basename(strip_verb(&tool.title)));
    }
    if category == ActivityKind::Edit
        && let Some(path) = path
    {
        title = format!("Edit {}", basename(path));
    }
    if category == ActivityKind::Agent {
        let name = plain_text(tool.agent_run.as_ref().map(|run| run.name.as_str()));
        let helper = match name {
            Some(name) => name.to_owned(),
            None if is_weak_tool_title(&title) || title == "Subagent" => {
                "Help with this task".to_owned()
            }
            None => title.clone(),
        };
        title = format!("Started a helper: {helper}");
    }
    if category == ActivityKind::Web {
        title = match preview.and_then(|preview| preview.query.as_deref()) {
            Some(query) if !query.is_empty() => format!("Search the web for {query}"),
            _ => "Search the web".to_owned(),
        };
    }
    let mut title = plain_text(Some(&title)).unwrap_or("Working").to_owned();
    if is_weak_tool_title(&title) && category == ActivityKind::Other {
        title = "Used a tool".to_owned();
    }
    title
}

fn tool_step(tool: &ToolBlock, running: bool) -> ActivityStep {
    let category = tool_kind(tool);
    let preview = tool.preview.as_ref();
    let path = preview.and_then(|preview| preview.path.as_deref().or(preview.file_name.as_deref()));
    let title = tool_title(tool, category, path);
    let status = tool.status.as_deref();
    let failed = is_failed_status(status);
    let active = running
        && !failed
        && (tool.streaming || matches!(status, Some("pending" | "in_progress" | "running")));
    let word = if failed {
        "Failed"
    } else if active {
        if status == Some("pending") {
            "Waiting"
        } else {
            "In progress"
        }
    } else if matches!(status, Some("completed" | "done" | "success")) {
        "Done"
    } else if running {
        "Waiting"
    } else {
        "Finished"
    };
    let run_title =
        (category == ActivityKind::Run && title != tool.title && !is_weak_tool_title(&tool.title))
            .then(|| plain_text(Some(&tool.title)))
            .flatten();
    let mut details: Vec<&str> = Vec::new();
    for value in [
        path,
        run_title,
        plain_text(preview.and_then(|preview| preview.output.as_deref())),
        plain_text(tool.detail.as_deref()),
    ]
    .into_iter()
    .flatten()
    {
        if !value.is_empty() && !details.contains(&value) {
            details.push(value);
        }
    }
    let detail = (!details.is_empty()).then(|| details.join("\n\n"));
    let mut step = ActivityStep {
        id: tool.id.clone(),
        kind: category,
        title,
        status: word.to_owned(),
        failed,
        active,
        detail,
    };
    if tool.background {
        let marked = call_state(&WorkCall::of_tool(tool));
        step.failed = marked == CallState::Rejected;
        step.active = marked == CallState::Pending;
        step.status = match marked {
            CallState::Rejected => "Failed",
            CallState::Accepted => "Done",
            CallState::Pending
                if matches!(
                    status.map(str::to_lowercase).as_deref(),
                    Some("in_progress" | "running")
                ) =>
            {
                "In progress"
            }
            CallState::Pending => "Waiting",
        }
        .to_owned();
    }
    step
}

pub fn activity_step(block: &Block, running: bool) -> Option<ActivityStep> {
    match block {
        Block::Unknown(unknown) => Some(ActivityStep {
            id: unknown.id.clone(),
            kind: ActivityKind::Other,
            title: "Something the app can't show yet".to_owned(),
            status: "Unavailable".to_owned(),
            failed: false,
            active: false,
            detail: Some(format!("Kind: {}", unknown.role)),
        }),
        Block::Reasoning(reasoning) => {
            let active = running && reasoning.streaming;
            Some(ActivityStep {
                id: reasoning.id.clone(),
                kind: ActivityKind::Thinking,
                title: if active {
                    "Thinking…"
                } else {
                    "Thought for a moment"
                }
                .to_owned(),
                status: if active { "In progress" } else { "Done" }.to_owned(),
                failed: false,
                active,
                detail: plain_text(Some(&reasoning.text)).map(str::to_owned),
            })
        }
        Block::Tool(tool) => Some(tool_step(tool, running)),
        _ => None,
    }
}

fn active_word(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Read => "Reading files…",
        ActivityKind::Search => "Searching…",
        ActivityKind::Edit => "Editing files…",
        ActivityKind::Run => "Running a command…",
        ActivityKind::Web => "Searching the web…",
        ActivityKind::Agent => "A helper is working…",
        ActivityKind::Thinking => "Thinking…",
        ActivityKind::Other => "Working…",
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn summarize(steps: &[ActivityStep]) -> String {
    if let Some(failed) = steps.iter().find(|step| step.failed) {
        return match failed.kind {
            ActivityKind::Run => "A command failed",
            ActivityKind::Agent => "A helper failed",
            _ => "A step failed",
        }
        .to_owned();
    }
    if let Some(active) = steps.iter().rev().find(|step| step.active) {
        return active_word(active.kind).to_owned();
    }
    let of = |kind: ActivityKind| steps.iter().filter(move |step| step.kind == kind);
    let count = |kind: ActivityKind| of(kind).count();
    let mut parts: Vec<String> = Vec::new();
    let reads = count(ActivityKind::Read);
    if reads > 0 {
        parts.push(format!("Read {}", counted(reads, "file", "files")));
    }
    if count(ActivityKind::Search) > 0 {
        parts.push("searched files".to_owned());
    }
    let runs = count(ActivityKind::Run);
    if runs > 0 {
        parts.push(format!("ran {}", counted(runs, "command", "commands")));
    }
    let edits: Vec<_> = of(ActivityKind::Edit).collect();
    match edits.as_slice() {
        [] => {}
        [only] => parts.push(format!(
            "edited {}",
            only.title.strip_prefix("Edit ").unwrap_or(&only.title)
        )),
        many => parts.push(format!("edited {} files", many.len())),
    }
    if count(ActivityKind::Web) > 0 {
        parts.push("searched the web".to_owned());
    }
    match count(ActivityKind::Agent) {
        0 => {}
        1 => parts.extend(
            of(ActivityKind::Agent)
                .map(|step| step.title.clone())
                .take(1),
        ),
        agents => parts.push(format!("started {agents} helpers")),
    }
    parts.extend(
        of(ActivityKind::Other)
            .map(|step| step.title.clone())
            .take(1),
    );
    let summary = if parts.is_empty() {
        "Thought for a moment".to_owned()
    } else {
        parts.join(" · ")
    };
    let mut chars = summary.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

pub fn activity_groups(blocks: &[Arc<Block>], running: bool) -> Vec<ActivityGroup> {
    let mut groups = Vec::new();
    let mut steps: Vec<ActivityStep> = Vec::new();
    let flush = |steps: &mut Vec<ActivityStep>, groups: &mut Vec<ActivityGroup>| {
        if let Some(first) = steps.first() {
            groups.push(ActivityGroup {
                id: first.id.clone(),
                summary: summarize(steps),
                failed: steps.iter().any(|step| step.failed),
                steps: std::mem::take(steps),
            });
        }
    };
    for block in blocks {
        match activity_step(block, running) {
            Some(step) => steps.push(step),
            None => flush(&mut steps, &mut groups),
        }
    }
    flush(&mut steps, &mut groups);
    groups
}
