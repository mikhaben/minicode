use std::sync::Arc;

use minicode_protocol::sessions::{ApprovalDecision, Block, NoticeKind, PreviewKind, ToolPreview};

use super::paths::{path_key, resolve_workspace_path};
use super::session_turns::compaction_has_message;
use super::tool_calls::edit_verb;
use super::work_status::{
    BackgroundWork, CallState, WorkCall, WorkKind, WorkStatus, call_state,
    subagent_failure_summary, work_call_kind, work_items_of_blocks, work_status, work_summary_line,
};
use minicode_display::paths::display_path;
use minicode_display::tool_title::{
    ToolTitle, compose_tool_title, is_agent_tool, is_edit_tool, is_weak_tool_title,
};
use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Debug, PartialEq)]
pub enum TurnItem {
    Block(Arc<Block>),
    Activity(Vec<Arc<Block>>),
    Subagents(Vec<Arc<Block>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseKind {
    Work(WorkKind),
    Think,
    Note,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActivityPhase {
    pub id: String,
    pub kind: PhaseKind,
    pub headline: Option<Arc<Block>>,
    pub steps: Vec<Arc<Block>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallDisplay {
    pub action: Option<String>,
    pub target: Option<String>,
    pub file_name: String,
    pub file_path: Option<String>,
    pub is_file: bool,
    pub preview_matches_file: bool,
}

const WORK_KIND_ORDER: [WorkKind; 5] = [
    WorkKind::Edit,
    WorkKind::Run,
    WorkKind::Agent,
    WorkKind::Research,
    WorkKind::Other,
];

pub fn block_text(block: &Block) -> &str {
    match block {
        Block::User(block) => &block.text,
        Block::Assistant(block) => &block.text,
        Block::Reasoning(block) => &block.text,
        Block::Tool(block) => &block.title,
        Block::Approval(block) => &block.text,
        Block::Tasks(block) => &block.text,
        Block::System(block) => &block.text,
        Block::Image(_) | Block::Visual(_) | Block::Unknown(_) => "",
    }
}

fn tool_kind(block: &Block) -> Option<&str> {
    match block {
        Block::Tool(tool) => tool.kind.as_deref(),
        _ => None,
    }
}

pub fn tool_preview(block: &Block) -> Option<&ToolPreview> {
    match block {
        Block::Tool(tool) => tool
            .preview
            .as_ref()
            .filter(|preview| preview.kind != PreviewKind::Unknown),
        _ => None,
    }
}

fn decided(decision: Option<ApprovalDecision>) -> Option<ApprovalDecision> {
    decision.map(|decision| match decision {
        ApprovalDecision::Unknown => ApprovalDecision::Cancelled,
        known => known,
    })
}

fn approval(block: &Block) -> Option<Option<ApprovalDecision>> {
    match block {
        Block::Tool(tool) => tool
            .approval
            .as_ref()
            .map(|approval| decided(approval.decided)),
        Block::Approval(approval) => Some(decided(approval.decided)),
        _ => None,
    }
}

fn streaming(block: &Block) -> bool {
    match block {
        Block::Assistant(block) => block.streaming,
        Block::Reasoning(block) => block.streaming,
        Block::Tool(block) => block.streaming,
        _ => false,
    }
}

fn has_interjection(block: &Block) -> bool {
    matches!(block, Block::System(system) if system.interjection.is_some())
}

fn is_background(block: &Block) -> bool {
    matches!(block, Block::Tool(tool) if tool.background)
}

pub fn work_call_of(block: &Block) -> WorkCall<'_> {
    let tool = match block {
        Block::Tool(tool) => Some(tool),
        _ => None,
    };
    WorkCall {
        title: block_text(block),
        kind: tool_kind(block),
        status: tool.and_then(|tool| tool.status.as_deref()),
        preview: tool_preview(block),
        background: is_background(block),
        streaming: streaming(block),
        approval: approval(block),
    }
}

pub fn needs_approval(block: &Block) -> bool {
    matches!(approval(block), Some(None))
}

pub fn tool_call_state(block: &Block) -> CallState {
    call_state(&work_call_of(block))
}

fn is_tasks_kind(block: &Block) -> bool {
    tool_kind(block).is_some_and(|kind| kind.eq_ignore_ascii_case("tasks"))
}

pub fn tool_call_label(block: &Block, cwd: Option<&str>) -> String {
    let preview = tool_preview(block);
    let path = preview.and_then(|preview| match preview.path.as_deref() {
        Some(path) if !path.is_empty() => Some(display_path(path, cwd)),
        _ => preview.file_name.as_deref(),
    });
    let label = compose_tool_title(ToolTitle {
        kind: tool_kind(block),
        title: Some(block_text(block)),
        path,
        query: preview.and_then(|preview| preview.query.as_deref()),
        command: None,
        skill: None,
        preview_kind: preview.map(|preview| preview.kind),
        cwd,
    });
    if label.is_empty() {
        "Working".to_owned()
    } else {
        label
    }
}

pub fn is_incomplete_tool(block: &Block, label: &str, state: CallState) -> bool {
    if state != CallState::Pending {
        return false;
    }
    if tool_kind(block).is_some_and(|kind| !kind.is_empty() && !kind.eq_ignore_ascii_case("other"))
    {
        return false;
    }
    if tool_preview(block).is_some_and(|preview| {
        preview.path.as_deref().is_some_and(|path| !path.is_empty())
            || preview
                .query
                .as_deref()
                .is_some_and(|query| !query.is_empty())
            || preview
                .lines
                .as_ref()
                .is_some_and(|lines| !lines.is_empty())
    }) {
        return false;
    }
    label.is_empty() || is_weak_tool_title(label)
}

fn is_edit_block(block: &Block) -> bool {
    is_edit_tool(
        tool_kind(block),
        Some(block_text(block)),
        tool_preview(block).map(|preview| preview.kind),
    )
}

pub fn is_hidden_tool(block: &Block) -> bool {
    if !is_tool_block(block) {
        return false;
    }
    if is_tasks_kind(block) {
        return true;
    }
    if is_edit_block(block) {
        return false;
    }
    is_incomplete_tool(block, &tool_call_label(block, None), tool_call_state(block))
}

pub fn is_notice_block(block: &Block) -> bool {
    matches!(
        block,
        Block::System(system)
            if matches!(system.notice, Some(NoticeKind::Error | NoticeKind::Interrupt)) || system.auth_required
    )
}

fn is_status_step(block: &Block) -> bool {
    matches!(
        block,
        Block::System(system) if system.interjection.is_none() && system.question_answer.is_none()
    )
}

pub fn is_activity_block(block: &Block) -> bool {
    if is_thinking_block(block) {
        return true;
    }
    if let Block::System(system) = block {
        return system.interjection.is_none()
            && system.question_answer.is_none()
            && !is_notice_block(block);
    }
    if !is_tool_block(block) {
        return false;
    }
    if is_edit_block(block) && needs_approval(block) {
        return false;
    }
    !is_hidden_tool(block)
}

pub fn is_thinking_block(block: &Block) -> bool {
    matches!(block, Block::Reasoning(reasoning) if !js_trim(&reasoning.text).is_empty())
}

pub fn is_tool_block(block: &Block) -> bool {
    matches!(block, Block::Tool(_) | Block::Approval(_))
}

pub fn is_prose_block(block: &Block) -> bool {
    matches!(block, Block::Assistant(assistant) if !js_trim(&assistant.text).is_empty())
}

pub fn is_subagent_block(block: &Block) -> bool {
    is_tool_block(block)
        && !needs_approval(block)
        && is_agent_tool(tool_kind(block), Some(block_text(block)))
}

fn is_ignored_turn_block(block: &Block) -> bool {
    match block {
        Block::Reasoning(reasoning) => js_trim(&reasoning.text).is_empty(),
        Block::Assistant(assistant) => js_trim(&assistant.text).is_empty(),
        _ => false,
    }
}

fn without_superseded_initial_thinking(blocks: Vec<Arc<Block>>) -> Vec<Arc<Block>> {
    let start = blocks
        .iter()
        .position(|block| !matches!(block.as_ref(), Block::User(_) | Block::System(_)))
        .unwrap_or(blocks.len());
    let end = blocks[start..]
        .iter()
        .position(|block| !is_thinking_block(block))
        .map_or(blocks.len(), |offset| start + offset);
    if end == start {
        return blocks;
    }
    let following = &blocks[end..];
    let Some(prose) = following.iter().position(|block| is_prose_block(block)) else {
        return blocks;
    };
    if following
        .iter()
        .position(|block| is_tool_block(block))
        .is_some_and(|tool| tool < prose)
    {
        return blocks;
    }
    let mut kept = blocks;
    kept.drain(start..end);
    kept
}

pub fn group_turn_items(blocks: &[Arc<Block>], settled: bool) -> Vec<TurnItem> {
    let visible = without_superseded_initial_thinking(
        blocks
            .iter()
            .filter(|block| !is_ignored_turn_block(block) && !is_hidden_tool(block))
            .cloned()
            .collect(),
    );
    let mut items = Vec::new();
    let mut activity: Vec<Arc<Block>> = Vec::new();
    let flush = |activity: &mut Vec<Arc<Block>>, items: &mut Vec<TurnItem>| {
        if !activity.is_empty() {
            items.push(TurnItem::Activity(std::mem::take(activity)));
        }
    };
    for block in visible {
        if is_subagent_block(&block) {
            flush(&mut activity, &mut items);
            match items.last_mut() {
                Some(TurnItem::Subagents(runs)) => runs.push(block),
                _ => items.push(TurnItem::Subagents(vec![block])),
            }
            continue;
        }
        if is_activity_block(&block) || (settled && has_interjection(&block)) {
            activity.push(block);
            continue;
        }
        flush(&mut activity, &mut items);
        items.push(TurnItem::Block(block));
    }
    flush(&mut activity, &mut items);
    items
}

pub fn compaction_turn_items(items: &[TurnItem]) -> Vec<TurnItem> {
    items
        .iter()
        .filter_map(|item| match item {
            TurnItem::Block(block) => match block.as_ref() {
                Block::User(user) if !compaction_has_message(user) => None,
                _ => Some(item.clone()),
            },
            TurnItem::Activity(blocks) => {
                let kept: Vec<Arc<Block>> = blocks
                    .iter()
                    .filter(|block| !is_status_step(block))
                    .cloned()
                    .collect();
                (!kept.is_empty()).then_some(TurnItem::Activity(kept))
            }
            TurnItem::Subagents(_) => Some(item.clone()),
        })
        .collect()
}

pub fn initial_thinking_index(items: &[TurnItem]) -> Option<usize> {
    for (index, item) in items.iter().enumerate() {
        match item {
            TurnItem::Block(block)
                if matches!(block.as_ref(), Block::User(_) | Block::System(_)) =>
            {
                continue;
            }
            TurnItem::Activity(blocks)
                if !blocks.is_empty() && blocks.iter().all(|block| is_thinking_block(block)) =>
            {
                return Some(index);
            }
            _ => return None,
        }
    }
    None
}

pub fn last_activity_index(items: &[TurnItem]) -> Option<usize> {
    items
        .iter()
        .rposition(|item| matches!(item, TurnItem::Activity(_)))
}

pub fn activity_still_running(blocks: &[Arc<Block>]) -> bool {
    blocks.iter().any(|block| {
        (is_tool_block(block)
            && !is_hidden_tool(block)
            && tool_call_state(block) == CallState::Pending)
            || needs_approval(block)
    })
}

pub fn tool_category(block: &Block) -> WorkKind {
    work_call_kind(&work_call_of(block))
}

#[derive(Default)]
struct KindCounts([usize; WORK_KIND_ORDER.len()]);

impl KindCounts {
    fn add(&mut self, kind: WorkKind) {
        if let Some(index) = WORK_KIND_ORDER.iter().position(|order| *order == kind) {
            self.0[index] += 1;
        }
    }

    fn dominant(&self) -> Option<WorkKind> {
        let mut best: Option<usize> = None;
        for (index, count) in self.0.iter().enumerate() {
            if *count > 0 && best.is_none_or(|best| *count > self.0[best]) {
                best = Some(index);
            }
        }
        best.map(|index| WORK_KIND_ORDER[index])
    }
}

pub fn build_activity_phases(blocks: &[Arc<Block>]) -> Vec<ActivityPhase> {
    let mut phases: Vec<ActivityPhase> = Vec::new();
    let mut counts = KindCounts::default();
    let open = |phases: &mut Vec<ActivityPhase>,
                counts: &mut KindCounts,
                kind,
                headline: Option<Arc<Block>>| {
        *counts = KindCounts::default();
        phases.push(ActivityPhase {
            id: headline
                .as_ref()
                .map(|block| block.id().to_owned())
                .unwrap_or_default(),
            kind,
            headline,
            steps: Vec::new(),
        });
    };
    for block in blocks {
        if is_thinking_block(block) {
            if phases.is_empty() {
                open(&mut phases, &mut counts, PhaseKind::Think, None);
            }
            let current = phases.last_mut().expect("a phase is open");
            current.steps.push(block.clone());
            if current.id.is_empty() {
                current.id = block.id().to_owned();
            }
            continue;
        }
        if is_prose_block(block) {
            let narrating = phases
                .last()
                .is_some_and(|current| matches!(current.kind, PhaseKind::Think | PhaseKind::Note));
            if !narrating {
                open(
                    &mut phases,
                    &mut counts,
                    PhaseKind::Note,
                    Some(block.clone()),
                );
            } else {
                let current = phases.last_mut().expect("a phase is open");
                if current.headline.is_none() {
                    current.headline = Some(block.clone());
                    current.kind = PhaseKind::Note;
                } else {
                    current.steps.push(block.clone());
                }
            }
            continue;
        }
        if matches!(block.as_ref(), Block::System(_)) {
            if phases.is_empty() {
                open(&mut phases, &mut counts, PhaseKind::Note, None);
            }
            let current = phases.last_mut().expect("a phase is open");
            current.steps.push(block.clone());
            if current.id.is_empty() {
                current.id = block.id().to_owned();
            }
            continue;
        }
        if phases.is_empty() {
            open(
                &mut phases,
                &mut counts,
                PhaseKind::Work(tool_category(block)),
                None,
            );
        }
        let current = phases.last_mut().expect("a phase is open");
        current.steps.push(block.clone());
        if is_tool_block(block) {
            counts.add(tool_category(block));
            if let Some(kind) = counts.dominant() {
                current.kind = PhaseKind::Work(kind);
            }
        }
        if current.id.is_empty() {
            current.id = block.id().to_owned();
        }
    }
    phases
}

pub fn activity_phase_title(phase: &ActivityPhase, live: bool) -> String {
    let items = work_items_of_blocks(&phase.steps);
    if let Some(failure) = subagent_failure_summary(&items) {
        return failure;
    }
    if let Some(headline) = &phase.headline {
        let summary = prose_summary(block_text(headline));
        if !summary.is_empty() {
            return summary;
        }
        return if matches!(headline.as_ref(), Block::Reasoning(_)) {
            "Thinking".to_owned()
        } else {
            "Working".to_owned()
        };
    }
    work_summary_line(&items, live)
}

pub fn turn_work_status(
    turn: &[Arc<Block>],
    live: bool,
    question: bool,
    background: Option<&BackgroundWork>,
) -> WorkStatus {
    work_status(&work_items_of_blocks(turn), live, question, background)
}

const LABEL_VERBS: [&str; 6] = ["Read", "Find", "Skill", "List", "Edit", "Write"];

fn is_js_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn label_parts(label: &str) -> Option<(&'static str, &str)> {
    let verb = LABEL_VERBS.iter().find(|verb| label.starts_with(**verb))?;
    let rest = &label[verb.len()..];
    let target = rest.trim_start_matches(js_space);
    let matched =
        target.len() < rest.len() && !target.is_empty() && !target.contains(is_js_line_break);
    matched.then_some((*verb, target))
}

fn is_file_verb(verb: &str) -> bool {
    matches!(verb, "Read" | "List" | "Edit" | "Write")
}

fn preview_place<'a>(preview: &'a ToolPreview, cwd: Option<&str>) -> Option<&'a str> {
    match preview.path.as_deref() {
        Some(path) if !path.is_empty() => Some(display_path(path, cwd)),
        _ => preview.file_name.as_deref(),
    }
}

fn last_segment(target: &str) -> Option<&str> {
    target
        .trim_end_matches(['/', '\\'])
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
}

pub fn resolve_tool_call_display(
    label: &str,
    preview: Option<&ToolPreview>,
    cwd: Option<&str>,
    home: Option<&str>,
) -> ToolCallDisplay {
    let parts = label_parts(label);
    let label_verb = parts.map(|(verb, _)| verb);
    let write_target = preview
        .filter(|preview| preview.kind == PreviewKind::Write)
        .and_then(|preview| preview_place(preview, cwd));
    let trusted_label_target = parts
        .filter(|(verb, target)| {
            !is_file_verb(verb) || resolve_workspace_path(target, cwd, home).is_some()
        })
        .map(|(_, target)| target);
    let has_place = preview.is_some_and(|preview| {
        preview.path.as_deref().is_some_and(|path| !path.is_empty())
            || preview
                .file_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
    });
    let has_query = preview.is_some_and(|preview| {
        preview
            .query
            .as_deref()
            .is_some_and(|query| !query.is_empty())
    });
    let bare = js_trim(label);
    let action: Option<&str> = label_verb
        .or_else(|| {
            write_target
                .filter(|target| !target.is_empty())
                .map(|_| edit_verb(label))
        })
        .or_else(|| {
            if bare.eq_ignore_ascii_case("read") && has_place {
                Some("Read")
            } else if bare.eq_ignore_ascii_case("find") && has_query {
                Some("Find")
            } else if bare.eq_ignore_ascii_case("list") && has_place {
                Some("List")
            } else if bare.eq_ignore_ascii_case("skill") {
                Some("Skill")
            } else {
                None
            }
        });
    let target: Option<&str> = trusted_label_target
        .or(write_target)
        .or_else(|| match action {
            Some("Read" | "List" | "Edit" | "Write") => {
                preview.and_then(|preview| preview_place(preview, cwd))
            }
            Some("Find") => preview.and_then(|preview| preview.query.as_deref()),
            _ => None,
        });
    let (Some(action), Some(target)) = (action, target.filter(|target| !target.is_empty())) else {
        return ToolCallDisplay {
            action: None,
            target: None,
            file_name: "file".to_owned(),
            file_path: None,
            is_file: false,
            preview_matches_file: true,
        };
    };
    let file_name = preview
        .and_then(|preview| preview.file_name.as_deref())
        .filter(|name| !name.is_empty())
        .or_else(|| last_segment(target))
        .unwrap_or("file")
        .to_owned();
    let file_path = resolve_workspace_path(target, cwd, home);
    let write_preview_path = preview
        .filter(|preview| preview.kind == PreviewKind::Write)
        .and_then(|preview| preview.path.as_deref())
        .filter(|path| !path.is_empty());
    let preview_matches_file = match write_preview_path {
        None => true,
        Some(path) => {
            let preview_path = resolve_workspace_path(display_path(path, cwd), cwd, home);
            match (&preview_path, &file_path) {
                (Some(preview_path), Some(file_path)) => {
                    path_key(preview_path) == path_key(file_path)
                }
                _ => false,
            }
        }
    };
    ToolCallDisplay {
        action: Some(action.to_owned()),
        target: Some(target.to_owned()),
        file_name,
        file_path,
        is_file: action != "Find" && action != "Skill",
        preview_matches_file,
    }
}

fn without_code_fences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        out.push_str(&rest[..open]);
        out.push(' ');
        let body = &rest[open + 3..];
        rest = body.find("```").map_or("", |close| &body[close + 3..]);
    }
    out.push_str(rest);
    out
}

fn first_paragraph(body: &str) -> String {
    let mut paragraph: Vec<&str> = Vec::new();
    for line in body.split('\n') {
        if js_trim(line).is_empty() {
            if paragraph.iter().any(|line| !js_trim(line).is_empty()) {
                break;
            }
            paragraph.clear();
            continue;
        }
        paragraph.push(line);
    }
    js_trim(&paragraph.join("\n")).to_owned()
}

fn line_marker_end(chars: &[char], at: usize) -> Option<usize> {
    let mut index = at;
    while index < chars.len() && index - at < 4 && js_space(chars[index]) {
        index += 1;
    }
    if index - at > 3 {
        return None;
    }
    let marker_end = match chars.get(index)? {
        '#' => {
            let hashes = chars[index..].iter().take_while(|c| **c == '#').count();
            (hashes <= 6).then_some(index + hashes)?
        }
        '>' | '-' | '*' | '+' => index + 1,
        c if c.is_ascii_digit() => {
            let digits = chars[index..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            (chars.get(index + digits) == Some(&'.')).then_some(index + digits + 1)?
        }
        _ => return None,
    };
    let spaces = chars[marker_end..]
        .iter()
        .take_while(|c| js_space(**c))
        .count();
    (spaces > 0).then_some(marker_end + spaces)
}

fn without_line_markers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let line_start = index == 0 || is_js_line_break(chars[index - 1]);
        if line_start && let Some(end) = line_marker_end(&chars, index) {
            index = end;
            continue;
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn without_code_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let body = &rest[open + 1..];
        let Some(close) = body.find('`') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&body[..close]);
        rest = &body[close + 1..];
    }
    out.push_str(rest);
    out
}

fn link_at(text: &str, at: usize) -> Option<(usize, &str)> {
    let start = if text[at..].starts_with("![") {
        at + 1
    } else {
        at
    };
    let inner = text[start..].strip_prefix('[')?;
    let close = inner.find(']')?;
    let after = inner[close + 1..].strip_prefix('(')?;
    let end = after.find(')')?;
    let consumed = start + 1 + close + 1 + 1 + end + 1;
    Some((consumed, &inner[..close]))
}

fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if let Some((end, inner)) = link_at(text, index) {
            out.push_str(inner);
            index = end;
            continue;
        }
        let c = text[index..].chars().next().expect("index sits on a char");
        out.push(c);
        index += c.len_utf8();
    }
    out
}

fn without_emphasis(text: &str, delimiters: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let span = delimiters.iter().find_map(|delimiter| {
            let body = rest.strip_prefix(delimiter)?;
            let first = body.chars().next().filter(|c| !is_js_line_break(*c))?;
            let mut at = first.len_utf8();
            loop {
                let tail = &body[at..];
                if tail.starts_with(delimiter) {
                    return Some((delimiter.len() + at + delimiter.len(), &body[..at]));
                }
                let next = tail.chars().next().filter(|c| !is_js_line_break(*c))?;
                at += next.len_utf8();
            }
        });
        if let Some((length, inner)) = span {
            out.push_str(inner);
            index += length;
            continue;
        }
        let c = rest.chars().next().expect("index sits on a char");
        out.push(c);
        index += c.len_utf8();
    }
    out
}

pub fn prose_summary(text: &str) -> String {
    let paragraph = first_paragraph(&without_code_fences(text));
    let plain = without_emphasis(
        &without_emphasis(
            &without_links(&without_code_spans(&without_line_markers(&paragraph))),
            &["**", "__"],
        ),
        &["*", "_"],
    );
    plain
        .split(js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
