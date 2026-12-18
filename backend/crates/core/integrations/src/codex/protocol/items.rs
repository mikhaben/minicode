use super::*;

pub(super) fn map_item_lifecycle(method: &str, params: &Value) -> Mapped {
    let Some(item) = params.get("item").filter(|item| item.is_object()) else {
        return Mapped::default();
    };
    let Some(id) = str_field(item, "id") else {
        return Mapped::default();
    };
    let item_type = str_field(item, "type").unwrap_or_default();
    let completed = method == "item/completed";
    if SILENT_ITEM_TYPES.contains(&item_type) {
        return Mapped::default();
    }
    match item_type {
        "exitedReviewMode" => match str_field(item, "review").filter(|_| completed) {
            Some(review) => Mapped::events(vec![
                HarnessEvent::MessageSnapshot {
                    text: review.to_owned(),
                },
                HarnessEvent::MessageCompleted,
            ]),
            None => Mapped::default(),
        },
        "agentMessage" => {
            let text = stream_text_delta(item.get("text"));
            if !completed || text.is_empty() {
                return Mapped::default();
            }
            Mapped::events(vec![
                HarnessEvent::MessageSnapshot {
                    text: text.to_owned(),
                },
                HarnessEvent::MessageCompleted,
            ])
        }
        "imageGeneration" => {
            let result = str_field(item, "result").map(str::trim);
            match result.filter(|_| completed) {
                Some(data) => Mapped::events(vec![HarnessEvent::ImageGenerated {
                    item_id: id.to_owned(),
                    name: GENERATED_IMAGE_NAME.into(),
                    alt: str_field(item, "revisedPrompt").map(|p| p.trim().to_owned()),
                    image: GeneratedImage::Inline {
                        data: data.to_owned(),
                    },
                }]),
                None => Mapped::default(),
            }
        }
        "reasoning" => {
            if !completed {
                return Mapped::default();
            }
            let text = summary_text(item);
            if text.is_empty() {
                return Mapped::events(vec![HarnessEvent::ReasoningCompleted]);
            }
            Mapped::events(vec![
                HarnessEvent::ReasoningSnapshot { text },
                HarnessEvent::ReasoningCompleted,
            ])
        }
        _ => Mapped::events(
            map_tool_item(item, id, item_type, completed)
                .into_iter()
                .collect(),
        ),
    }
}

pub(super) fn summary_text(item: &Value) -> String {
    let Some(summary) = item.get("summary").and_then(Value::as_array) else {
        return String::new();
    };
    summary
        .iter()
        .map(|part| match part {
            Value::String(text) => text.as_str(),
            other => str_field(other, "text").unwrap_or_default(),
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn map_tool_item(
    item: &Value,
    id: &str,
    item_type: &str,
    completed: bool,
) -> Option<HarnessEvent> {
    match item_type {
        "commandExecution" => {
            let command = command_text(item).unwrap_or_else(|| "Shell".into());
            let status = item_status(str_field(item, "status"), completed);
            let output = str_field(item, "aggregatedOutput").or_else(|| str_field(item, "output"));
            let (title, preview) = command_presentation(item, &command);
            Some(tool_event(
                completed,
                Tool {
                    id,
                    title: Some(title),
                    kind: "execute",
                    status: Some(status),
                    detail: output.map(str::to_owned),
                    preview: Some(preview),
                    paths: Vec::new(),
                    agent_model: None,
                },
            ))
        }
        "fileChange" => Some(file_change_item(item, id, completed)),
        "webSearch" => {
            let query = str_field(item, "query").unwrap_or("Search");
            let status = item_status(str_field(item, "status"), completed);
            let title = compose_tool_title(ToolTitle {
                kind: Some("search"),
                title: Some(query),
                query: Some(query),
                preview_kind: Some(PreviewKind::Search),
                ..ToolTitle::default()
            });
            Some(tool_event(
                completed,
                Tool {
                    id,
                    title: Some(title),
                    kind: "web",
                    status: Some(status),
                    detail: None,
                    preview: Some(ToolPreview {
                        query: Some(query.to_owned()),
                        ..ToolPreview::new(PreviewKind::Search)
                    }),
                    paths: Vec::new(),
                    agent_model: None,
                },
            ))
        }
        "mcpToolCall" => {
            let server = str_field(item, "server").unwrap_or("mcp");
            let tool = str_field(item, "tool").unwrap_or("tool");
            let title = format!("{server}:{tool}");
            let status = item_status(str_field(item, "status"), completed);
            let shape = json!({
                "kind": "other",
                "title": title,
                "rawInput": item.get("arguments").cloned().unwrap_or(Value::Null),
            });
            Some(tool_event(
                completed,
                Tool {
                    id,
                    title: Some(title),
                    kind: "other",
                    status: Some(status),
                    detail: None,
                    preview: extract_tool_preview(&shape, &shape),
                    paths: Vec::new(),
                    agent_model: None,
                },
            ))
        }
        "sleep" => Some(tool_event(
            completed,
            Tool {
                id,
                title: Some("Wait".into()),
                kind: "wait",
                status: Some(item_status(None, completed)),
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            },
        )),
        "subAgentActivity" => Some(sub_agent_activity(item, id, completed)),
        "collabAgentToolCall" => Some(collab_agent_tool_call(item, id, completed)),
        _ => None,
    }
}

pub(super) struct Tool<'a> {
    pub(super) id: &'a str,
    pub(super) title: Option<String>,
    pub(super) kind: &'a str,
    pub(super) status: Option<String>,
    pub(super) detail: Option<String>,
    pub(super) preview: Option<ToolPreview>,
    pub(super) paths: Vec<String>,
    pub(super) agent_model: Option<String>,
}

pub(super) fn tool_event(updated: bool, tool: Tool<'_>) -> HarnessEvent {
    if updated {
        return HarnessEvent::ToolUpdated {
            call_id: tool.id.to_owned(),
            title: tool.title,
            kind: Some(tool.kind.to_owned()),
            status: tool.status,
            detail: tool.detail,
            preview: tool.preview,
            paths: tool.paths,
            agent_model: tool.agent_model,
        };
    }
    HarnessEvent::ToolStarted {
        call_id: tool.id.to_owned(),
        title: tool.title.unwrap_or_default(),
        kind: Some(tool.kind.to_owned()),
        status: tool.status,
        background: false,
        preview: tool.preview,
        paths: tool.paths,
        agent_model: tool.agent_model,
    }
}

pub(super) fn item_status(status: Option<&str>, completed: bool) -> String {
    match status {
        Some("completed") => "completed",
        Some("failed" | "declined") => "failed",
        Some("inProgress") => "in_progress",
        _ if completed => "completed",
        _ => "in_progress",
    }
    .into()
}

pub(crate) fn command_text(item: &Value) -> Option<String> {
    match item.get("command") {
        Some(Value::String(command)) if !command.trim().is_empty() => {
            return Some(command.trim().to_owned());
        }
        Some(Value::Array(argv)) => {
            let parts: Vec<&str> = argv
                .iter()
                .filter_map(Value::as_str)
                .filter(|part| !part.trim().is_empty())
                .collect();
            if let Some(script) = launcher_script(&parts) {
                return Some(script.trim().to_owned());
            }
            if !parts.is_empty() {
                return Some(parts.join(" ").trim().to_owned());
            }
        }
        _ => {}
    }
    PARSED_COMMAND_KEYS
        .iter()
        .filter_map(|key| item.get(*key).and_then(Value::as_array))
        .flatten()
        .find_map(|action| {
            PARSED_COMMAND_FIELDS
                .iter()
                .find_map(|field| str_field(action, field))
                .map(str::to_owned)
        })
}

pub(super) fn launcher_script<'a>(parts: &[&'a str]) -> Option<&'a str> {
    let first = parts.first()?;
    let unquoted = ['"', '\'']
        .iter()
        .find_map(|quote| {
            first
                .strip_prefix(*quote)
                .and_then(|rest| rest.strip_suffix(*quote))
        })
        .unwrap_or(first);
    let launcher = unquoted
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let posix = ["sh", "bash", "zsh", "dash", "ksh"].contains(&launcher.as_str());
    let power = ["pwsh", "pwsh.exe", "powershell", "powershell.exe"].contains(&launcher.as_str());
    let cmd = launcher == "cmd" || launcher == "cmd.exe";
    let last = parts.len().checked_sub(1)?;
    for (index, part) in parts.iter().enumerate().take(last).skip(1) {
        let lower = part.to_lowercase();
        if power && (lower == "-file" || lower == "-f") {
            return None;
        }
        let posix_flag = lower == "--command"
            || part.strip_prefix('-').is_some_and(|flags| {
                !flags.is_empty()
                    && flags.chars().all(|c| c.is_ascii_alphabetic())
                    && flags.contains('c')
            });
        let flag = (posix && posix_flag)
            || (power && (lower == "-command" || lower == "-c"))
            || (cmd && lower == "/c");
        if flag {
            return parts.get(index + 1).copied();
        }
    }
    None
}

pub(crate) fn command_presentation(item: &Value, command: &str) -> (String, ToolPreview) {
    let cwd = str_field(item, "cwd");
    let actions = item
        .get("commandActions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for action in actions.iter().rev().filter(|action| action.is_object()) {
        let path = str_field(action, "path");
        let shown = path.map(|path| display_path(path, cwd));
        match str_field(action, "type") {
            Some("search") => {
                let Some(query) = str_field(action, "query") else {
                    continue;
                };
                return (
                    format!("Find {query}"),
                    shell_preview(command, path, Some(query), None),
                );
            }
            Some("read") if path.is_some() => {
                return (
                    format!("Read {}", shown.unwrap_or_default()),
                    shell_preview(command, path, None, None),
                );
            }
            Some("listFiles") if path.is_some() => {
                return (
                    format!("List {}", shown.unwrap_or_default()),
                    shell_preview(command, path, None, None),
                );
            }
            _ => {}
        }
    }
    if let Some(inferred) = infer_shell_intent(command) {
        let path = inferred.path.as_deref();
        let shown = path.map(|path| display_path(path, cwd));
        if let Some(title) = format_shell_intent(&inferred, shown, inferred.query.as_deref()) {
            return (
                title,
                shell_preview(
                    command,
                    path,
                    inferred.query.as_deref(),
                    inferred.start_line,
                ),
            );
        }
    }
    (command.to_owned(), shell_preview(command, None, None, None))
}

pub(super) fn shell_preview(
    command: &str,
    path: Option<&str>,
    query: Option<&str>,
    start_line: Option<u32>,
) -> ToolPreview {
    let file_name = path.and_then(|path| {
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .map(str::to_owned)
    });
    ToolPreview {
        title: Some(command.to_owned()),
        path: path.map(str::to_owned),
        file_name,
        query: query.filter(|q| !q.is_empty()).map(str::to_owned),
        start_line: start_line.filter(|line| *line > 0),
        ..ToolPreview::new(PreviewKind::Shell)
    }
}

pub(super) fn file_change_item(item: &Value, id: &str, completed: bool) -> HarnessEvent {
    let changes = item
        .get("changes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let first = changes.first();
    let path = first.and_then(|change| str_field(change, "path"));
    let diff = first.and_then(|change| str_field(change, "diff"));
    tool_event(
        completed,
        Tool {
            id,
            title: Some(edit_title(path)),
            kind: "edit",
            status: Some(item_status(str_field(item, "status"), completed)),
            detail: None,
            preview: diff_preview(path, diff),
            paths: change_paths(changes),
            agent_model: None,
        },
    )
}

pub(super) fn file_change_patch(params: &Value) -> Mapped {
    let Some(id) = str_field(params, "itemId") else {
        return Mapped::default();
    };
    let changes = params
        .get("changes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let first = changes.first();
    let path = first.and_then(|change| str_field(change, "path"));
    let diff = first
        .and_then(|change| str_field(change, "diff"))
        .or_else(|| str_field(params, "diff"));
    Mapped::events(vec![HarnessEvent::ToolUpdated {
        call_id: id.to_owned(),
        title: Some(edit_title(path)),
        kind: Some("edit".into()),
        status: Some("in_progress".into()),
        detail: None,
        preview: diff_preview(path, diff),
        paths: change_paths(changes),
        agent_model: None,
    }])
}

pub(crate) fn change_paths(changes: &[Value]) -> Vec<String> {
    changes
        .iter()
        .filter_map(|change| str_field(change, "path"))
        .map(str::to_owned)
        .collect()
}

pub(super) fn edit_title(path: Option<&str>) -> String {
    let title = path.map_or_else(|| "Edit".to_owned(), |path| format!("Edit {path}"));
    let composed = compose_tool_title(ToolTitle {
        kind: Some("edit"),
        title: Some(&title),
        path,
        preview_kind: Some(PreviewKind::Write),
        ..ToolTitle::default()
    });
    if composed.is_empty() {
        "Edit".into()
    } else {
        composed
    }
}

pub(super) fn diff_preview(path: Option<&str>, diff: Option<&str>) -> Option<ToolPreview> {
    if path.is_none() && diff.is_none() {
        return None;
    }
    let title = path.map_or_else(|| "Edit".to_owned(), |path| format!("Edit {path}"));
    let mut entry = Map::new();
    entry.insert("type".into(), "diff".into());
    if let Some(path) = path {
        entry.insert("path".into(), path.into());
    }
    if let Some(diff) = diff {
        entry.insert("patch".into(), diff.into());
    }
    let mut shape = Map::new();
    shape.insert("kind".into(), "edit".into());
    shape.insert("title".into(), title.into());
    shape.insert("content".into(), Value::Array(vec![Value::Object(entry)]));
    if let Some(path) = path {
        shape.insert("locations".into(), json!([{"path": path}]));
    }
    let shape = Value::Object(shape);
    extract_tool_preview(&shape, &shape).or_else(|| {
        path.map(|path| ToolPreview {
            path: Some(path.to_owned()),
            file_name: path.rsplit(['/', '\\']).next().map(str::to_owned),
            ..ToolPreview::new(PreviewKind::Write)
        })
    })
}
