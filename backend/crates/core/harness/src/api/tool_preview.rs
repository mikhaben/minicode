use std::borrow::Cow;

use serde_json::{Map, Value, json};

use minicode_display::shell_intent::{ShellVerb, infer_shell_intent};
use minicode_display::tool_title::{
    ToolTitle, compose_tool_title, is_agent_tool, is_edit_tool, is_read_tool, is_weak_tool_title,
};
use minicode_protocol::sessions::{PreviewKind, PreviewLine, PreviewLineKind, ToolPreview};

pub const MAX_PREVIEW_LINES: usize = 6;
const MAX_LINE_CHARS: usize = 120;

type Record = Map<String, Value>;

pub fn approval_preview(
    preview: Option<ToolPreview>,
    command: Option<String>,
) -> Option<ToolPreview> {
    match command {
        Some(command) => Some(ToolPreview {
            kind: PreviewKind::Shell,
            command: Some(command),
            ..preview.unwrap_or_else(|| ToolPreview::new(PreviewKind::Shell))
        }),
        None => preview,
    }
}

pub fn preview_from_tool_input(
    name: &str,
    kind: &str,
    input: &Value,
    output: Option<&str>,
) -> Option<ToolPreview> {
    let mut update =
        json!({ "title": name, "name": name, "kind": kind, "input": input, "rawInput": input });
    if let Some(output) = output {
        update["content"] = Value::String(output.into());
    }
    let tool = json!({ "title": name, "name": name, "kind": kind, "rawInput": input });
    extract_tool_preview(&update, &tool)
}

const NESTED_INPUT_KEYS: [&str; 6] = [
    "arguments",
    "args",
    "params",
    "input",
    "rawInput",
    "raw_input",
];
const INPUT_KEYS: [&str; 3] = ["rawInput", "raw_input", "input"];
const ARGUMENT_KEYS: [&str; 3] = ["arguments", "args", "params"];
const PATH_KEYS: [&str; 16] = [
    "path",
    "Path",
    "filePath",
    "FilePath",
    "file_path",
    "targetFile",
    "TargetFile",
    "target_file",
    "relative_workspace_path",
    "relativeWorkspacePath",
    "uri",
    "file",
    "absolutePath",
    "AbsolutePath",
    "DirectoryPath",
    "SearchDirectory",
];
const SEARCH_KEYS: [&str; 13] = [
    "pattern",
    "Pattern",
    "query",
    "Query",
    "glob",
    "Glob",
    "glob_pattern",
    "globPattern",
    "search_term",
    "searchTerm",
    "SearchTerm",
    "regex",
    "Regex",
];
const REPLACEMENT_KEYS: [(&str, &str); 6] = [
    ("old_string", "new_string"),
    ("oldText", "newText"),
    ("old_text", "new_text"),
    ("oldString", "newString"),
    ("Target", "Replacement"),
    ("TargetContent", "ReplacementContent"),
];
const NOT_PATH_KEYS: [&str; 35] = [
    "toolCallId",
    "tool_call_id",
    "sessionUpdate",
    "status",
    "kind",
    "title",
    "content",
    "text",
    "code",
    "rawOutput",
    "raw_output",
    "output",
    "result",
    "cwd",
    "Cwd",
    "workingDirectory",
    "working_directory",
    "TaskId",
    "taskId",
    "task_id",
    "Action",
    "Recipient",
    "ServerName",
    "ToolName",
    "TypeName",
    "Role",
    "Prompt",
    "CronExpression",
    "TimerCondition",
    "DurationSeconds",
    "IsDaemon",
    "WaitMsBeforeAsync",
    "toolSummary",
    "NotificationTimeoutSeconds",
    "CommandLine",
];

pub fn extract_tool_preview(update: &Value, tool: &Value) -> Option<ToolPreview> {
    let empty = Record::new();
    let update = update.as_object().unwrap_or(&empty);
    let tool = tool.as_object().unwrap_or(&empty);
    let title = coerce_string(update.get("title"))
        .or_else(|| coerce_string(tool.get("title")))
        .or_else(|| coerce_string(update.get("name")))
        .or_else(|| coerce_string(tool.get("name")));
    let raw_kind = coerce_string(update.get("kind"))
        .or_else(|| coerce_string(tool.get("kind")))
        .unwrap_or_default()
        .to_lowercase();
    let mut records = Records::default();
    records.add_value(first_present(update, &INPUT_KEYS));
    records.add_value(first_present(tool, &INPUT_KEYS));
    records.add_value(first_present(update, &ARGUMENT_KEYS));
    records.add_value(first_present(tool, &ARGUMENT_KEYS));
    records.add_record(update);
    records.add_record(tool);
    let inputs = records.found;

    let content = first_present(update, &["content"]).or_else(|| first_present(tool, &["content"]));
    let diff = extract_diff(content);
    let path = extract_path(
        update,
        tool,
        &inputs,
        diff.as_ref().and_then(|d| d.path.clone()),
    );
    let start_line = location_line(first_present(update, &["locations", "location"]))
        .or_else(|| location_line(first_present(tool, &["locations", "location"])))
        .or_else(|| first_number(&inputs, "line"))
        .or_else(|| first_number(&inputs, "offset"))
        .or_else(|| first_number(&inputs, "StartLine"));
    let kind = preview_kind(&raw_kind, title.as_deref(), diff.is_some(), path.is_some());
    let query = search_query(&inputs);

    if kind == PreviewKind::Search
        || (query.is_some()
            && kind != PreviewKind::Write
            && raw_kind != "read"
            && !starts_with_word(title.as_deref().unwrap_or(""), &["read"]))
    {
        return Some(ToolPreview {
            title,
            query,
            ..ToolPreview::new(PreviewKind::Search)
        });
    }
    if kind == PreviewKind::Shell {
        return shell_preview(title, update, tool);
    }

    let file_name = path.as_deref().map(basename);
    let base = |kind| ToolPreview {
        title: title.clone(),
        path: path.clone(),
        file_name: file_name.clone(),
        ..ToolPreview::new(kind)
    };

    if kind == PreviewKind::Write {
        if let Some(diff) = &diff {
            if let Some(lines) = diff.lines.as_ref().filter(|lines| !lines.is_empty()) {
                return Some(ToolPreview {
                    start_line,
                    additions: diff.additions,
                    deletions: diff.deletions,
                    lines: Some(lines.clone()),
                    ..base(PreviewKind::Write)
                });
            }
            if diff.old_text.is_some() || diff.new_text.as_deref().is_some_and(|t| !t.is_empty()) {
                let built = compact_diff(
                    diff.old_text.as_deref(),
                    diff.new_text.as_deref().unwrap_or(""),
                );
                return Some(ToolPreview {
                    start_line,
                    ..built.into_preview(base(PreviewKind::Write))
                });
            }
        }
        for input in &inputs {
            for (old_key, new_key) in REPLACEMENT_KEYS {
                let (Some(Value::String(before)), Some(Value::String(after))) =
                    (input.get(old_key), input.get(new_key))
                else {
                    continue;
                };
                let mut preview = compact_diff(Some(before), after).into_preview(base(kind));
                for line in preview.lines.iter_mut().flatten() {
                    line.number = None;
                }
                return Some(preview);
            }
            if let Some(edits) = input.get("Edits").and_then(Value::as_array) {
                let mut additions: u32 = 0;
                let mut deletions: u32 = 0;
                let mut lines: Vec<PreviewLine> = Vec::new();
                let mut matched = false;
                for edit in edits {
                    let Some(edit) = edit.as_object() else {
                        continue;
                    };
                    for (old_key, new_key) in REPLACEMENT_KEYS {
                        let (Some(Value::String(before)), Some(Value::String(after))) =
                            (edit.get(old_key), edit.get(new_key))
                        else {
                            continue;
                        };
                        let built = compact_diff(Some(before), after);
                        matched = true;
                        additions = additions.saturating_add(built.additions);
                        deletions = deletions.saturating_add(built.deletions);
                        for mut line in built.lines {
                            if lines.len() >= MAX_PREVIEW_LINES {
                                break;
                            }
                            line.number = None;
                            lines.push(line);
                        }
                        break;
                    }
                }
                if matched {
                    return Some(ToolPreview {
                        lines: Some(lines),
                        additions: Some(additions),
                        deletions: Some(deletions),
                        ..base(kind)
                    });
                }
            }
            if let Some(Value::String(content)) =
                input.get("content").or_else(|| input.get("Content"))
                && (raw_kind == "write"
                    || starts_with_word(title.as_deref().unwrap_or(""), &["write"]))
                && !is_record(input, update)
                && !is_record(input, tool)
            {
                let lines = text_lines(content)
                    .into_iter()
                    .take(MAX_PREVIEW_LINES)
                    .zip(1..)
                    .map(|(text, number)| PreviewLine {
                        number: Some(number),
                        kind: PreviewLineKind::Context,
                        text: cap_line(text),
                    })
                    .collect();
                return Some(ToolPreview {
                    content_only: true,
                    lines: Some(lines),
                    ..base(kind)
                });
            }
        }
    }

    if path.is_none() && kind != PreviewKind::Read && kind != PreviewKind::Write {
        return None;
    }
    Some(ToolPreview {
        start_line,
        ..base(kind)
    })
}

fn shell_preview(title: Option<String>, update: &Record, tool: &Record) -> Option<ToolPreview> {
    let mut records = Records::default();
    records.add_record(update);
    records.add_record(tool);
    let command = shell_command(&records.found)?;
    let inferred = infer_shell_intent(&command)?;
    let path = inferred.path.as_deref().map(normalize_path);
    let file_name = path.as_deref().map(basename);
    if inferred.verb == ShellVerb::Find
        && let Some(query) = inferred.query.filter(|query| !query.is_empty())
    {
        return Some(ToolPreview {
            title,
            path,
            file_name,
            query: Some(query),
            ..ToolPreview::new(PreviewKind::Shell)
        });
    }
    path.as_ref()?;
    Some(ToolPreview {
        title,
        path,
        file_name,
        start_line: inferred.start_line,
        ..ToolPreview::new(PreviewKind::Shell)
    })
}

pub fn is_file_tool(
    kind: Option<&str>,
    title: Option<&str>,
    preview: Option<&ToolPreview>,
) -> bool {
    let preview = preview.map(|preview| preview.kind);
    is_read_tool(kind, title, preview) || is_edit_tool(kind, title, preview)
}

pub fn extract_shell_command(values: &[&Value]) -> Option<String> {
    let mut records = Records::default();
    for value in values {
        records.add_value(Some(value));
    }
    shell_command(&records.found)
}

fn shell_command(records: &[Cow<'_, Record>]) -> Option<String> {
    records.iter().find_map(|record| {
        ["command", "cmd", "script", "CommandLine"]
            .iter()
            .find_map(|key| command_field(record.get(*key)))
    })
}

pub fn extract_skill_name(values: &[&Value]) -> Option<String> {
    let mut records = Records::default();
    for value in values {
        records.add_value(Some(value));
    }
    records.found.iter().find_map(|record| {
        ["skill", "skill_name", "skillName", "skill_id", "skillId"]
            .iter()
            .find_map(|key| skill_name_field(record.get(*key)))
            .or_else(|| {
                skill_name_field(record.get("name")).filter(|name| looks_like_skill_name(name))
            })
    })
}

pub fn is_agent_tool_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "agent" | "task" | "subagent"
    )
}

fn agent_tool_title(input: &Value, fallback: &str) -> String {
    let field = |key: &str| coerce_string(input.get(key)).filter(|value| !value.is_empty());
    if let Some(description) = field("description") {
        return description;
    }
    if let Some(task) = field("task") {
        return task;
    }
    let agent_type = [
        "subagent_type",
        "subagentType",
        "agent_type",
        "agentType",
        "agent",
    ]
    .iter()
    .find_map(|key| coerce_string(input.get(*key)));
    if let Some(agent_type) = agent_type {
        let label = format_agent_type(&agent_type);
        return if label.to_lowercase().contains("subagent") {
            label
        } else {
            format!("{label} subagent")
        };
    }
    if !fallback.is_empty() && !is_agent_tool_name(fallback) && !is_weak_tool_title(fallback) {
        return fallback.to_owned();
    }
    "Subagent".to_owned()
}

pub fn format_agent_type(value: &str) -> String {
    let mut spaced = String::new();
    let mut in_separator = false;
    for c in value.trim().chars() {
        if c == '_' || c == '-' {
            if !in_separator {
                spaced.push(' ');
            }
            in_separator = true;
        } else {
            spaced.push(c);
            in_separator = false;
        }
    }
    if spaced.is_empty() {
        return "Subagent".to_owned();
    }
    let mut label = String::with_capacity(spaced.len());
    let mut previous: Option<char> = None;
    for c in spaced.chars() {
        let at_word_start = previous.is_none_or(|p| !is_word_char(p));
        label.push(if at_word_start {
            c.to_ascii_uppercase()
        } else {
            c
        });
        previous = Some(c);
    }
    label
}

fn search_query(records: &[Cow<'_, Record>]) -> Option<String> {
    records.iter().find_map(|record| {
        SEARCH_KEYS
            .iter()
            .find_map(|key| coerce_string(record.get(*key)))
    })
}

pub fn title_from_tool_input(name: &str, kind: &str, input: &Value) -> String {
    if is_agent_tool_name(name) || is_agent_tool(Some(kind), None) {
        return agent_tool_title(input, name);
    }
    let update = json!({ "title": name, "name": name, "kind": kind, "rawInput": input });
    let preview = extract_tool_preview(&update, &Value::Null);
    let command = extract_shell_command(&[input]);
    let skill = extract_skill_name(&[input]);
    let title = compose_tool_title(ToolTitle {
        kind: Some(kind),
        title: Some(name),
        path: preview.as_ref().and_then(|p| p.path.as_deref()),
        query: preview.as_ref().and_then(|p| p.query.as_deref()),
        command: command.as_deref(),
        skill: skill.as_deref(),
        preview_kind: preview.as_ref().map(|p| p.kind),
        cwd: None,
    });
    if title.is_empty() {
        name.to_owned()
    } else {
        title
    }
}

pub fn stub_file_preview(kind: Option<&str>, title: Option<&str>) -> ToolPreview {
    let kind = match preview_kind(kind.unwrap_or(""), title, false, false) {
        PreviewKind::Write => PreviewKind::Write,
        _ => PreviewKind::Read,
    };
    ToolPreview {
        title: title.map(str::to_owned),
        ..ToolPreview::new(kind)
    }
}

pub fn merge_tool_preview(
    next: Option<&ToolPreview>,
    prev: Option<&ToolPreview>,
) -> Option<ToolPreview> {
    let (next, prev) = match (next, prev) {
        (None, prev) => return prev.cloned(),
        (Some(next), None) => return Some(next.clone()),
        (Some(next), Some(prev)) => (next, prev),
    };
    let lineless = |kind: PreviewKind| matches!(kind, PreviewKind::Read | PreviewKind::Search);
    Some(ToolPreview {
        kind: next.kind,
        command: either(&next.command, &prev.command),
        title: pick_strong(next.title.as_deref(), prev.title.as_deref()).map(str::to_owned),
        path: either(&next.path, &prev.path),
        file_name: either(&next.file_name, &prev.file_name),
        start_line: next.start_line.or(prev.start_line),
        additions: next.additions.or(prev.additions),
        deletions: next.deletions.or(prev.deletions),
        content_only: if next.lines.is_some() {
            next.content_only
        } else {
            prev.content_only
        },
        query: either(&next.query, &prev.query),
        lines: if lineless(next.kind) {
            None
        } else if next.lines.is_some() {
            next.lines.clone()
        } else if lineless(prev.kind) {
            None
        } else {
            prev.lines.clone()
        },
        output: either(&next.output, &prev.output),
    })
}

fn either(next: &Option<String>, prev: &Option<String>) -> Option<String> {
    next.as_ref()
        .filter(|value| !value.is_empty())
        .or(prev.as_ref())
        .cloned()
}

fn pick_strong<'a>(next: Option<&'a str>, prev: Option<&'a str>) -> Option<&'a str> {
    let strong = |value: Option<&'a str>| value.filter(|v| !v.is_empty() && !is_weak_tool_title(v));
    strong(next)
        .or(strong(prev))
        .or(next.filter(|v| !v.is_empty()))
        .or(prev.filter(|v| !v.is_empty()))
}

fn preview_kind(raw: &str, title: Option<&str>, has_diff: bool, has_path: bool) -> PreviewKind {
    let title = title.unwrap_or("");
    match raw {
        "read" => PreviewKind::Read,
        "search" => PreviewKind::Search,
        "edit" | "write" | "delete" | "move" => PreviewKind::Write,
        "execute" | "shell" => PreviewKind::Shell,
        _ if has_diff || starts_with_word(title, &["edit", "write", "delete", "update"]) => {
            PreviewKind::Write
        }
        _ if starts_with_word(title, &["find", "search", "grep", "glob"]) => PreviewKind::Search,
        _ if has_path || starts_with_word(title, &["read"]) => PreviewKind::Read,
        _ => PreviewKind::Shell,
    }
}

fn extract_path(
    update: &Record,
    tool: &Record,
    inputs: &[Cow<'_, Record>],
    diff_path: Option<String>,
) -> Option<String> {
    location_path(first_present(update, &["locations", "location"]))
        .or_else(|| location_path(first_present(tool, &["locations", "location"])))
        .or_else(|| inputs.iter().find_map(|input| input_path(input)))
        .or(diff_path)
        .or_else(|| {
            content_path(
                first_present(update, &["content"]).or_else(|| first_present(tool, &["content"])),
            )
        })
        .or_else(|| find_path_in_record(update, 0))
        .or_else(|| find_path_in_record(tool, 0))
        .or_else(|| {
            path_from_title(
                coerce_string(update.get("title"))
                    .or_else(|| coerce_string(tool.get("title")))
                    .as_deref(),
            )
        })
}

fn first_number(inputs: &[Cow<'_, Record>], key: &str) -> Option<u32> {
    inputs
        .iter()
        .find_map(|input| number_field(input, key).filter(|n| *n > 0))
}

fn input_path(input: &Record) -> Option<String> {
    PATH_KEYS.iter().find_map(|key| {
        coerce_string(input.get(*key))
            .filter(|value| looks_like_tool_path(value))
            .map(|value| normalize_path(&value))
    })
}

fn path_from_title(title: Option<&str>) -> Option<String> {
    let title = title?;
    let after = ["read", "edit", "write", "delete", "update"]
        .iter()
        .find_map(|verb| strip_ci(title, verb))?;
    if !after.starts_with(char::is_whitespace) {
        return None;
    }
    let mut rest = after.trim_start();
    if let Some(after_file) = strip_ci(rest, "file")
        && after_file.starts_with(char::is_whitespace)
        && !after_file.trim_start().is_empty()
    {
        rest = after_file.trim_start();
    }
    if rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let rest = rest.trim();
    (!rest.is_empty() && looks_like_tool_path(rest)).then(|| rest.to_owned())
}

fn location_items(locations: Option<&Value>) -> &[Value] {
    match locations {
        Some(Value::Array(items)) => items,
        Some(location) => std::slice::from_ref(location),
        None => &[],
    }
}

fn location_path(locations: Option<&Value>) -> Option<String> {
    location_items(locations).iter().find_map(|item| {
        if let Value::String(text) = item {
            return looks_like_tool_path(text).then(|| normalize_path(text));
        }
        let record = item.as_object()?;
        ["path", "filePath", "uri", "file"]
            .iter()
            .find_map(|key| coerce_string(record.get(*key)))
            .filter(|path| looks_like_tool_path(path))
            .map(|path| normalize_path(&path))
    })
}

fn location_line(locations: Option<&Value>) -> Option<u32> {
    location_items(locations)
        .iter()
        .find_map(|item| number_field(item.as_object()?, "line").filter(|line| *line > 0))
}

fn content_path(content: Option<&Value>) -> Option<String> {
    content_blocks(content).into_iter().find_map(|block| {
        coerce_string(block.get("path"))
            .filter(|path| looks_like_tool_path(path))
            .or_else(|| {
                coerce_string(first_change(block)?.get("path"))
                    .filter(|path| looks_like_tool_path(path))
            })
            .map(|path| normalize_path(&path))
    })
}

fn find_path_in_value(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::String(text) => {
            let text = text.trim();
            if text.starts_with('{') || text.starts_with('[') {
                let parsed: Value = serde_json::from_str(text).ok()?;
                return find_path_in_value(&parsed, depth + 1);
            }
            (!text.is_empty() && looks_like_tool_path(text)).then(|| normalize_path(text))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_path_in_value(item, depth + 1)),
        Value::Object(record) => find_path_in_record(record, depth),
        _ => None,
    }
}

fn find_path_in_record(record: &Record, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    record
        .iter()
        .filter(|(key, _)| !NOT_PATH_KEYS.contains(&key.as_str()))
        .find_map(|(_, value)| find_path_in_value(value, depth + 1))
}

fn looks_like_tool_path(value: &str) -> bool {
    let text = value.trim();
    if text.is_empty() || text.chars().count() > 400 || text.contains(['\n', '\r']) {
        return false;
    }
    if looks_like_code(text) {
        return false;
    }
    if is_weak_tool_title(text)
        || text.starts_with("//")
        || text.starts_with("/*")
        || text.starts_with('*')
    {
        return false;
    }
    if strip_ci(text, "http:").is_some()
        || strip_ci(text, "https:").is_some()
        || looks_like_task_id(text)
    {
        return false;
    }
    looks_like_path(text)
}

fn looks_like_task_id(text: &str) -> bool {
    let Some((head, tail)) = text.split_once('/') else {
        return false;
    };
    let Some(number) = tail.strip_prefix("task-") else {
        return false;
    };
    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) && looks_like_uuid(head)
}

fn looks_like_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
}

fn looks_like_code(text: &str) -> bool {
    text.contains([';', '{', '}', '"', '`']) || text.contains("=>")
}

fn looks_like_path(value: &str) -> bool {
    let text = value.trim();
    looks_like_absolute_path(text)
        || (text.contains('/') && !text.starts_with("//") && !text.starts_with("/*"))
        || has_extension(text)
}

fn looks_like_absolute_path(text: &str) -> bool {
    if text.starts_with("file://") {
        return true;
    }
    if text.starts_with("//") || text.starts_with("/*") {
        return false;
    }
    if text.starts_with('/') {
        let names_a_child = text
            .split('/')
            .skip(1)
            .any(|segment| segment.chars().next().is_some_and(|c| !c.is_whitespace()));
        return names_a_child && text.chars().count() < 512;
    }
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(drive), Some(':'), Some('/' | '\\')) if drive.is_ascii_alphabetic()
    )
}

fn has_extension(text: &str) -> bool {
    text.rsplit_once('.').is_some_and(|(_, extension)| {
        (1..=8).contains(&extension.len()) && extension.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

fn cap_line(text: &str) -> String {
    if text.chars().count() <= MAX_LINE_CHARS {
        return text.to_owned();
    }
    let mut capped: String = text.chars().take(MAX_LINE_CHARS - 1).collect();
    capped.push('…');
    capped
}

fn normalize_path(path: &str) -> String {
    match path.strip_prefix("file://") {
        Some(rest) => percent_decode(rest).unwrap_or_else(|| rest.to_owned()),
        None => path.to_owned(),
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text
                .get(i + 1..i + 3)
                .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let trimmed = if trimmed.is_empty() { path } else { trimmed };
    trimmed
        .split(['/', '\\'])
        .rfind(|segment| !segment.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

#[derive(Default)]
struct Records<'a> {
    found: Vec<Cow<'a, Record>>,
}

impl<'a> Records<'a> {
    fn add_value(&mut self, value: Option<&'a Value>) {
        match value {
            Some(Value::Array(items)) => {
                for item in items {
                    self.add_value(Some(item));
                }
            }
            Some(Value::Object(record)) => self.add_record(record),
            Some(Value::String(text)) => self.add_json(text),
            _ => {}
        }
    }

    fn add_record(&mut self, record: &'a Record) {
        if record.is_empty() || self.found.iter().any(|seen| is_record(seen, record)) {
            return;
        }
        self.found.push(Cow::Borrowed(record));
        for key in NESTED_INPUT_KEYS {
            self.add_value(record.get(key));
        }
    }

    fn add_json(&mut self, text: &str) {
        let text = text.trim();
        if !(text.starts_with('{') || text.starts_with('[')) {
            return;
        }
        if let Ok(Value::Object(record)) = serde_json::from_str(text) {
            self.add_owned(record);
        }
    }

    fn add_owned(&mut self, record: Record) {
        if record.is_empty() {
            return;
        }
        let nested: Vec<Value> = NESTED_INPUT_KEYS
            .iter()
            .filter_map(|key| record.get(*key).cloned())
            .collect();
        self.found.push(Cow::Owned(record));
        for value in nested {
            self.add_owned_value(value);
        }
    }

    fn add_owned_value(&mut self, value: Value) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.add_owned_value(item);
                }
            }
            Value::Object(record) => self.add_owned(record),
            Value::String(text) => self.add_json(&text),
            _ => {}
        }
    }
}

fn is_record(found: &Record, record: &Record) -> bool {
    std::ptr::eq(found, record)
}

fn first_present<'a>(record: &'a Record, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| record.get(*key).filter(|value| !value.is_null()))
}

fn coerce_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.trim())
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        Value::Number(number) => Some(match number.as_f64() {
            Some(float) if number.is_f64() && float.fract() == 0.0 && float.abs() < 1e15 => {
                format!("{float:.0}")
            }
            _ => number.to_string(),
        }),
        Value::Object(record) => ["path", "text", "uri", "value"]
            .iter()
            .find_map(|key| coerce_string(record.get(*key))),
        _ => None,
    }
}

fn number_field(record: &Record, key: &str) -> Option<u32> {
    match record.get(key)? {
        Value::Number(number) => u32::try_from(number.as_u64()?).ok(),
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty() && text.chars().all(|c| c.is_ascii_digit()))
                .then(|| text.parse().ok())
                .flatten()
        }
        _ => None,
    }
}

fn command_field(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.trim())
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        Value::Array(items) if !items.is_empty() => {
            let words: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
            let joined = words?.join(" ");
            Some(joined.trim())
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        }
        _ => None,
    }
}

fn skill_name_field(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim().trim_start_matches('/');
    if text.is_empty()
        || is_weak_tool_title(text)
        || text.chars().count() > 80
        || text.contains(['\n', '\r'])
    {
        return None;
    }
    Some(text.to_owned())
}

fn looks_like_skill_name(value: &str) -> bool {
    let text = value.trim().trim_start_matches('/');
    let mut chars = text.chars();
    !text.contains(['/', '\\'])
        && !has_extension(text)
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| is_word_char(c) || c == '.' || c == '-')
}

fn starts_with_word(text: &str, words: &[&str]) -> bool {
    strip_word(text, words).is_some()
}

fn strip_word<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    words
        .iter()
        .find_map(|word| strip_ci(text, word).filter(|rest| at_word_end(rest)))
}

fn strip_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn at_word_end(rest: &str) -> bool {
    !rest.starts_with(is_word_char)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

mod diff;
use diff::*;

#[cfg(test)]
mod tests;
