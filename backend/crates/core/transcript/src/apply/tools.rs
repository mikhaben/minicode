use super::*;

impl<'a> Edit<'a> {
    pub(super) fn upsert_tool(&mut self, patch: ToolPatch<'_>) {
        let Some(index) = find_tool(self.blocks(), patch.call_id, patch.title) else {
            let detail = cap_tool_detail(patch.detail);
            let preview = fill_preview(patch.preview.cloned(), patch.kind, patch.title);
            let label = final_tool_label(
                &self.session.cwd,
                patch.kind,
                &display_label(patch.title, patch.kind, None),
                preview.as_ref(),
            );
            let agent_run = non_empty(patch.agent_model).map(|model| AgentRun {
                name: label.clone(),
                model: Some(model),
                ..AgentRun::default()
            });
            self.append(Block::Tool(ToolBlock {
                id: new_block_id(),
                call_id: non_empty(Some(patch.call_id)),
                title: label,
                kind: patch.kind.map(str::to_owned),
                status: patch.status.map(str::to_owned),
                detail,
                preview,
                background: patch.background,
                streaming: patch.streaming,
                approval: None,
                agent_run,
            }));
            return;
        };
        let Block::Tool(prev) = &*self.blocks()[index] else {
            return;
        };
        let detail = cap_tool_detail(patch.detail).or_else(|| prev.detail.clone());
        let kind = patch.kind.map(str::to_owned).or_else(|| prev.kind.clone());
        let preview = fill_preview(
            merge_tool_preview(patch.preview, prev.preview.as_ref()),
            kind.as_deref(),
            patch.title,
        );
        let label = final_tool_label(
            &self.session.cwd,
            kind.as_deref(),
            &display_label(patch.title, patch.kind, Some(prev)),
            preview.as_ref(),
        );
        let ended = tool_cancelled(prev.status.as_deref());
        let status = if ended {
            prev.status.clone()
        } else {
            patch
                .status
                .map(str::to_owned)
                .or_else(|| prev.status.clone())
        };
        let streaming = patch.streaming && !ended;
        let call_id = non_empty(Some(patch.call_id)).or_else(|| prev.call_id.clone());
        let agent_model = non_empty(patch.agent_model);
        let run = match &prev.agent_run {
            Some(run) => Some((
                if run.steps.is_empty() {
                    label.clone()
                } else {
                    run.name.clone()
                },
                agent_model.or_else(|| run.model.clone()),
            )),
            None => agent_model.map(|model| (label.clone(), Some(model))),
        };
        let background = prev.background || patch.background;
        let unchanged = prev.title == label
            && prev.streaming == streaming
            && prev.background == background
            && prev.kind == kind
            && prev.status == status
            && prev.detail == detail
            && prev.preview == preview
            && prev.call_id == call_id
            && prev
                .agent_run
                .as_ref()
                .map(|run| (run.name.as_str(), run.model.as_deref()))
                == run
                    .as_ref()
                    .map(|(name, model)| (name.as_str(), model.as_deref()));
        if unchanged {
            return;
        }
        let Block::Tool(tool) = self.edit(index) else {
            return;
        };
        tool.title = label;
        tool.streaming = streaming;
        tool.background = background;
        tool.kind = kind;
        tool.status = status;
        tool.detail = detail;
        tool.preview = preview;
        tool.call_id = call_id;
        if let Some((name, model)) = run {
            let run = tool.agent_run.get_or_insert_with(AgentRun::default);
            run.name = name;
            run.model = model;
        }
    }

    pub(super) fn record_agent_step(&mut self, patch: StepPatch<'_>) {
        let Some(index) = self
            .blocks()
            .iter()
            .position(|block| tool_call_id(block) == Some(patch.call_id))
        else {
            return;
        };
        let Block::Tool(prev) = &*self.blocks()[index] else {
            return;
        };
        let text = cap_agent_step_text(patch.text);
        if text.is_empty() && patch.kind != AgentStepKind::Tool {
            return;
        }
        let run = prev.agent_run.as_ref();
        let at = run.and_then(|run| run.steps.iter().position(|step| step.id == patch.step_id));
        let mut step = AgentStep {
            id: patch.step_id.to_owned(),
            kind: patch.kind,
            text,
            tool_kind: non_empty(patch.tool_kind),
            status: non_empty(patch.status),
            detail: cap_tool_detail(patch.detail),
            preview: patch.preview.cloned(),
        };
        if let (Some(run), Some(at)) = (run, at) {
            let existing = &run.steps[at];
            if step.text.is_empty() {
                step.text.clone_from(&existing.text);
            }
            step.tool_kind = step.tool_kind.or_else(|| existing.tool_kind.clone());
            step.status = step.status.or_else(|| existing.status.clone());
            step.detail = step.detail.or_else(|| existing.detail.clone());
            step.preview = merge_tool_preview(patch.preview, existing.preview.as_ref());
        }
        let name = [
            patch.agent_name,
            run.map(|run| run.name.as_str()),
            Some(prev.title.as_str()),
        ]
        .into_iter()
        .flatten()
        .find(|name| !name.is_empty())
        .unwrap_or("Subagent")
        .to_owned();
        let agent_type = non_empty(
            patch
                .agent_type
                .or_else(|| run.and_then(|run| run.agent_type.as_deref())),
        );
        let model = non_empty(run.and_then(|run| run.model.as_deref()));
        let unchanged = run.is_some_and(|run| {
            run.name == name
                && run.agent_type == agent_type
                && run.model == model
                && at.is_some_and(|at| run.steps[at] == step)
        });
        if unchanged {
            return;
        }
        let Block::Tool(tool) = self.edit(index) else {
            return;
        };
        let run = tool.agent_run.get_or_insert_with(AgentRun::default);
        run.name = name;
        run.agent_type = agent_type;
        run.model = model;
        match at {
            Some(at) => run.steps[at] = step,
            None => {
                run.steps.push(step);
                let excess = run.steps.len().saturating_sub(MAX_AGENT_STEPS);
                run.steps.drain(..excess);
            }
        }
    }

    pub(super) fn attach_approval(
        &mut self,
        request_id: &RequestId,
        title: &str,
        kind: Option<&str>,
        call_id: Option<&str>,
        preview: Option<&ToolPreview>,
    ) {
        let approval = Some(ToolApproval {
            request_id: request_id.clone(),
            decided: None,
        });
        let Some(index) = find_tool_for_approval(self.blocks(), call_id, title) else {
            let label = final_tool_label(
                &self.session.cwd,
                kind,
                &prefer_label(&[Some(title)]),
                preview,
            );
            let label = if label.is_empty() {
                kind_title(kind)
            } else {
                label
            };
            self.append(Block::Tool(ToolBlock {
                id: new_block_id(),
                call_id: non_empty(call_id),
                title: label,
                kind: kind.map(str::to_owned),
                status: None,
                detail: None,
                preview: preview.cloned(),
                background: false,
                streaming: false,
                approval,
                agent_run: None,
            }));
            return;
        };
        let Block::Tool(prev) = &*self.blocks()[index] else {
            return;
        };
        let preview = merge_tool_preview(preview, prev.preview.as_ref());
        let kind = kind.map(str::to_owned).or_else(|| prev.kind.clone());
        let label = final_tool_label(
            &self.session.cwd,
            kind.as_deref(),
            &prefer_label(&[Some(title), Some(&prev.title)]),
            preview.as_ref(),
        );
        let label = if label.is_empty() {
            prev.title.clone()
        } else {
            label
        };
        if prev.title == label
            && prev.kind == kind
            && prev.preview == preview
            && prev.approval == approval
        {
            return;
        }
        if let Block::Tool(tool) = self.edit(index) {
            tool.title = label;
            tool.kind = kind;
            tool.preview = preview;
            tool.approval = approval;
        }
    }

    pub(super) fn resolve_approval(&mut self, request_id: &RequestId, decision: ApprovalDecision) {
        for index in 0..self.blocks().len() {
            let pending = match &*self.blocks()[index] {
                Block::Tool(ToolBlock {
                    approval: Some(approval),
                    ..
                }) => approval.request_id == *request_id && approval.decided != Some(decision),
                Block::Approval(approval) => {
                    approval.request_id == *request_id && approval.decided != Some(decision)
                }
                _ => false,
            };
            if !pending {
                continue;
            }
            match self.edit(index) {
                Block::Tool(ToolBlock {
                    approval: Some(approval),
                    ..
                }) => approval.decided = Some(decision),
                Block::Approval(approval) => approval.decided = Some(decision),
                _ => {}
            }
        }
    }

    pub(super) fn upsert_task_list(&mut self, patch: TasksPatch<'_>) {
        let key = patch.key.map(str::trim).filter(|key| !key.is_empty());
        let provider_session_id = patch.provider_session_id.filter(|id| !id.is_empty());
        let turn = last_turn_block(self.blocks());
        let existing = self
            .blocks()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, block)| {
                let Block::Tasks(list) = &**block else {
                    return None;
                };
                let reaches = match key {
                    Some(key) => {
                        list.key.as_deref() == Some(key)
                            && provider_session_id
                                .is_none_or(|id| list.provider_session_id.as_deref() == Some(id))
                    }
                    None => turn.is_none_or(|turn| index > turn),
                };
                reaches.then_some((index, list))
            });
        let items = match existing {
            Some((_, list)) if patch.merge => merge_task_items(&list.items, patch.items),
            Some((_, list)) if !patch.authoritative => {
                preserve_task_labels(&list.items, patch.items)
            }
            _ => patch.items.to_vec(),
        };
        let existing = match existing {
            Some((index, _))
                if provider_session_id.is_some() && turn.is_some_and(|at| index < at) =>
            {
                if let Block::Tasks(history) = self.edit(index) {
                    history.key = None;
                }
                None
            }
            other => other,
        };
        if items.is_empty() {
            if let Some((index, _)) = existing {
                self.remove(index);
            }
            return;
        }
        let next = TasksBlock {
            id: existing.map_or_else(new_block_id, |(_, list)| list.id.clone()),
            text: task_list_text(&items),
            key: key.map(str::to_owned),
            provider_session_id: provider_session_id.map(str::to_owned),
            explanation: non_empty(patch.explanation.map(str::trim)),
            items,
        };
        match existing {
            Some((_, list)) if *list == next => {}
            Some((index, _)) => self.replace(index, Block::Tasks(next)),
            None => self.append(Block::Tasks(next)),
        }
    }
}

pub(super) struct ToolPatch<'a> {
    pub(super) call_id: &'a str,
    pub(super) title: Option<&'a str>,
    pub(super) kind: Option<&'a str>,
    pub(super) status: Option<&'a str>,
    pub(super) detail: Option<&'a str>,
    pub(super) preview: Option<&'a ToolPreview>,
    pub(super) streaming: bool,
    pub(super) agent_model: Option<&'a str>,
    pub(super) background: bool,
}

pub(super) struct StepPatch<'a> {
    pub(super) call_id: &'a str,
    pub(super) step_id: &'a str,
    pub(super) kind: AgentStepKind,
    pub(super) text: &'a str,
    pub(super) tool_kind: Option<&'a str>,
    pub(super) status: Option<&'a str>,
    pub(super) detail: Option<&'a str>,
    pub(super) preview: Option<&'a ToolPreview>,
    pub(super) agent_name: Option<&'a str>,
    pub(super) agent_type: Option<&'a str>,
}

pub(super) struct TasksPatch<'a> {
    pub(super) key: Option<&'a str>,
    pub(super) explanation: Option<&'a str>,
    pub(super) merge: bool,
    pub(super) authoritative: bool,
    pub(super) provider_session_id: Option<&'a str>,
    pub(super) items: &'a [TaskItem],
}

fn tool_cancelled(status: Option<&str>) -> bool {
    matches!(
        lowercase(status).as_str(),
        "cancelled" | "canceled" | "paused" | "stopped"
    )
}

pub(super) fn tool_open(tool: &ToolBlock) -> bool {
    match tool.status.as_deref() {
        Some(status) => matches!(
            status.to_lowercase().as_str(),
            "in_progress" | "pending" | "running"
        ),
        None => tool.streaming || tool.approval.is_some(),
    }
}

pub(super) fn tool_finished(status: Option<&str>) -> bool {
    matches!(
        lowercase(status).as_str(),
        "completed"
            | "success"
            | "failed"
            | "error"
            | "cancelled"
            | "canceled"
            | "paused"
            | "stopped"
    )
}

fn find_tool(blocks: &[Arc<Block>], call_id: &str, title: Option<&str>) -> Option<usize> {
    if !call_id.is_empty()
        && let Some(index) = blocks
            .iter()
            .position(|block| tool_call_id(block) == Some(call_id))
    {
        return Some(index);
    }
    let needle = normalize_label(title.unwrap_or(""));
    if needle.is_empty() {
        return None;
    }
    blocks.iter().position(|block| {
        matches!(&**block, Block::Tool(tool)
            if tool.approval.is_some() && tool.call_id.is_none() && normalize_label(&tool.title) == needle)
    })
}

fn find_tool_for_approval(
    blocks: &[Arc<Block>],
    call_id: Option<&str>,
    title: &str,
) -> Option<usize> {
    if let Some(call_id) = call_id.filter(|id| !id.is_empty())
        && let Some(index) = blocks
            .iter()
            .position(|block| tool_call_id(block) == Some(call_id))
    {
        return Some(index);
    }
    let needle = normalize_label(title);
    let mut unmatched = 0;
    let mut only = None;
    for (index, block) in blocks.iter().enumerate().rev() {
        if matches!(&**block, Block::User(user) if user.turn.is_some()) {
            break;
        }
        let Block::Tool(tool) = &**block else {
            continue;
        };
        if tool.approval.is_some() {
            continue;
        }
        unmatched += 1;
        only = Some(index);
        if !needle.is_empty() && normalize_label(&tool.title) == needle {
            return Some(index);
        }
    }
    if unmatched == 1 { only } else { None }
}

fn normalize_label(value: &str) -> String {
    let text: String = value.chars().filter(|c| !matches!(c, '→' | '`')).collect();
    let text = strip_trailing_parenthetical(&text);
    let text = strip_middle_dot_tail(text);
    text.trim().to_lowercase()
}

fn strip_trailing_parenthetical(text: &str) -> &str {
    let trimmed = text.trim_end();
    let Some(inner) = trimmed.strip_suffix(')') else {
        return text;
    };
    let from = inner.rfind(')').map_or(0, |close| close + 1);
    match inner[from..].find('(') {
        Some(open) => &text[..from + open],
        None => text,
    }
}

fn strip_middle_dot_tail(text: &str) -> &str {
    let tail = text
        .char_indices()
        .rfind(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
        .map_or(0, |(at, c)| at + c.len_utf8());
    match text[tail..].find('·') {
        Some(dot) => &text[..tail + dot],
        None => text,
    }
}

fn prefer_label(parts: &[Option<&str>]) -> String {
    let filled: Vec<&str> = parts
        .iter()
        .flatten()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty() && !is_call_id(part))
        .collect();
    let strong: Vec<&str> = filled
        .iter()
        .copied()
        .filter(|part| !is_weak_tool_title(part))
        .collect();
    longest_compact(&strong)
        .or_else(|| strong.first().copied())
        .or_else(|| longest_compact(&filled))
        .or_else(|| filled.first().copied())
        .unwrap_or("")
        .to_owned()
}

fn longest_compact<'a>(labels: &[&'a str]) -> Option<&'a str> {
    labels
        .iter()
        .copied()
        .filter(|label| !label.contains('\n') && label.chars().count() <= MAX_COMPACT_LABEL_CHARS)
        .fold(None, |best: Option<&str>, label| match best {
            Some(best) if best.chars().count() >= label.chars().count() => Some(best),
            _ => Some(label),
        })
}

fn is_call_id(value: &str) -> bool {
    let text = value.trim().to_ascii_lowercase();
    let word = |rest: &str| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    };
    if text.strip_prefix("call").is_some_and(word)
        || text
            .strip_prefix("tool-")
            .or_else(|| text.strip_prefix("tool_"))
            .is_some_and(word)
    {
        return true;
    }
    text.len() == 36
        && text.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn kind_title(kind: Option<&str>) -> String {
    let key = kind
        .map(|kind| kind.trim().to_lowercase())
        .unwrap_or_default();
    match key.as_str() {
        "read" => "Read".to_owned(),
        "edit" => "Edit".to_owned(),
        "delete" => "Delete".to_owned(),
        "move" => "Move".to_owned(),
        "search" => "Find".to_owned(),
        "execute" | "shell" | "bash" => "Shell".to_owned(),
        "skill" => "Skill".to_owned(),
        "agent" | "task" | "subagent" => "Subagent".to_owned(),
        "think" => "Think".to_owned(),
        "fetch" => "Fetch".to_owned(),
        "other" | "" => "Working".to_owned(),
        _ => {
            let mut words = String::with_capacity(key.len());
            let mut in_gap = false;
            for c in key.strip_prefix('_').unwrap_or(&key).chars() {
                if matches!(c, '_' | '-') {
                    if !in_gap {
                        words.push(' ');
                    }
                    in_gap = true;
                } else {
                    words.push(c);
                    in_gap = false;
                }
            }
            words
        }
    }
}

fn display_label(title: Option<&str>, kind: Option<&str>, prev: Option<&ToolBlock>) -> String {
    let label = prefer_label(&[title, prev.map(|prev| prev.title.as_str())]);
    if !label.is_empty() {
        return label;
    }
    kind_title(kind.or_else(|| prev.and_then(|prev| prev.kind.as_deref())))
}

fn final_tool_label(
    cwd: &str,
    kind: Option<&str>,
    title: &str,
    preview: Option<&ToolPreview>,
) -> String {
    let path = preview.and_then(|preview| match preview.path.as_deref() {
        Some(path) if !path.is_empty() => Some(display_path(path, Some(cwd)).to_owned()),
        _ => preview.file_name.clone(),
    });
    let composed = compose_tool_title(ToolTitle {
        kind,
        title: Some(title),
        path: path.as_deref(),
        query: preview.and_then(|preview| preview.query.as_deref()),
        command: None,
        skill: None,
        preview_kind: preview.map(|preview| preview.kind),
        cwd: Some(cwd),
    });
    if !composed.is_empty() {
        return composed;
    }
    let title = title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    kind_title(kind)
}

fn fill_preview(
    preview: Option<ToolPreview>,
    kind: Option<&str>,
    title: Option<&str>,
) -> Option<ToolPreview> {
    match preview {
        Some(preview)
            if preview.content_only
                || preview.lines.as_ref().is_some_and(|lines| {
                    lines.iter().any(|line| {
                        matches!(line.kind, PreviewLineKind::Add | PreviewLineKind::Del)
                    })
                }) =>
        {
            Some(preview)
        }
        Some(preview) => Some(ToolPreview {
            lines: None,
            ..preview
        }),
        None if is_file_tool(kind, title, None) => Some(stub_file_preview(kind, title)),
        None => None,
    }
}

pub(super) fn cap_tool_detail(value: Option<&str>) -> Option<String> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    Some(match text.char_indices().nth(MAX_TOOL_DETAIL_CHARS) {
        Some((cut, _)) => format!("{}\n…", &text[..cut]),
        None => text.to_owned(),
    })
}

fn cap_agent_step_text(value: &str) -> String {
    let text = value.trim();
    match text.char_indices().nth(MAX_AGENT_STEP_CHARS) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

fn merge_task_items(existing: &[TaskItem], updates: &[TaskItem]) -> Vec<TaskItem> {
    let mut items = existing.to_vec();
    let mut by_id: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| Some((non_empty(item.id.as_deref())?, index)))
        .collect();
    for update in updates {
        let by_text = |items: &[TaskItem]| items.iter().position(|item| item.text == update.text);
        let index = match non_empty(update.id.as_deref()) {
            Some(id) => by_id.get(&id).copied().or_else(|| by_text(&items)),
            None => by_text(&items),
        };
        match index {
            Some(index) => {
                let current = &items[index];
                items[index] = TaskItem {
                    id: current.id.clone().or_else(|| update.id.clone()),
                    text: current.text.clone(),
                    status: update.status,
                };
            }
            None => {
                items.push(update.clone());
                if let Some(id) = non_empty(update.id.as_deref()) {
                    by_id.insert(id, items.len() - 1);
                }
            }
        }
    }
    items
}

fn preserve_task_labels(existing: &[TaskItem], snapshot: &[TaskItem]) -> Vec<TaskItem> {
    let by_id: HashMap<&str, &TaskItem> = existing
        .iter()
        .filter_map(|item| Some((item.id.as_deref().filter(|id| !id.is_empty())?, item)))
        .collect();
    snapshot
        .iter()
        .map(|item| {
            let known = item
                .id
                .as_deref()
                .filter(|id| !id.is_empty())
                .and_then(|id| by_id.get(id));
            match known {
                Some(known) if known.text != item.text => TaskItem {
                    text: known.text.clone(),
                    ..item.clone()
                },
                _ => item.clone(),
            }
        })
        .collect()
}
