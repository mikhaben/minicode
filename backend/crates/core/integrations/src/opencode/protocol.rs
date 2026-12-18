use std::path::Path;

use minicode_harness::shared::attachments::{self, FolderMime};
use serde_json::{Value, json};

use minicode_display::tool_title::{ToolTitle, compose_tool_title};
use minicode_harness::api::tool_preview::{
    extract_shell_command, extract_skill_name, extract_tool_preview,
};
use minicode_harness::api::{AttachmentKind, HarnessError, TurnAttachment};
use minicode_protocol::sessions::{TaskItem, ToolPreview, TurnMetrics};

pub(crate) const SUPPORTED_VERSIONS: &str = "2.x";

const READY_PREFIX: &str = "opencode server listening";

pub(crate) const HIDDEN_AGENTS: [&str; 3] = ["compaction", "summary", "title"];

pub(crate) fn check_version(version_output: &str) -> Result<(), String> {
    let Some((text, version)) = parse_version(version_output) else {
        return Err("unknown".into());
    };
    match version {
        [2, ..] => Ok(()),
        _ => Err(text),
    }
}

pub(crate) fn parse_version(output: &str) -> Option<(String, [u64; 3])> {
    let bytes = output.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let mut at = start;
        let mut parts = [0u64; 3];
        for (index, part) in parts.iter_mut().enumerate() {
            if index > 0 {
                if bytes.get(at) != Some(&b'.') {
                    return None;
                }
                at += 1;
            }
            let digits = bytes[at..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if digits == 0 {
                return None;
            }
            *part = output[at..at + digits].parse().ok()?;
            at += digits;
        }
        Some((output[start..at].to_owned(), parts))
    })
}

pub(crate) fn server_url(line: &str) -> Option<String> {
    let line = line.trim();
    let lower = line.to_lowercase();
    if !lower.contains("listening") {
        return None;
    }
    let trim = |url: &str| url.trim_end_matches(['.', ',', ';']).to_owned();
    let words: Vec<&str> = line.split_whitespace().collect();
    let after_on = words.windows(2).find_map(|pair| {
        (pair[0].eq_ignore_ascii_case("on") && is_url(pair[1])).then(|| trim(pair[1]))
    });
    if after_on.is_some() {
        return after_on;
    }
    if line.starts_with(READY_PREFIX) {
        return words.iter().find(|word| is_url(word)).map(|url| trim(url));
    }
    None
}

fn is_url(word: &str) -> bool {
    let lower = word.to_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelSlug {
    pub provider: String,
    pub model: String,
}

impl ModelSlug {
    pub(crate) fn parse(slug: &str) -> Option<ModelSlug> {
        let (provider, model) = slug.trim().split_once('/')?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(ModelSlug {
            provider: provider.into(),
            model: model.into(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptPart {
    Text(String),
    File { filename: String, url: String },
}

pub(crate) fn prompt_parts(
    text: &str,
    attachments: &[TurnAttachment],
) -> Result<Vec<PromptPart>, HarnessError> {
    let text = attachments::prompt_text(text, attachments);
    let mut texts: Vec<String> = Vec::new();
    if !text.is_empty() {
        texts.push(text.to_owned());
    }
    let mut files = Vec::new();
    for attachment in attachments {
        attachments::local_path(attachment, false)?;
        let mime = attachment.mime_type.trim().to_lowercase();
        let file = attachment.kind != AttachmentKind::Folder
            && (mime.starts_with("text/") || attachments::vision_mime(&mime).is_some());
        if file {
            files.push(PromptPart::File {
                filename: attachment.name.clone(),
                url: file_uri(&attachment.path),
            });
        } else {
            texts.push(attachments::path_text(attachment, FolderMime::Ignore));
        }
    }
    let mut parts = Vec::with_capacity(files.len() + 1);
    if !texts.is_empty() {
        parts.push(PromptPart::Text(texts.join("\n\n")));
    }
    parts.extend(files);
    Ok(parts)
}

fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let absolute = if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    };
    let encoded: Vec<String> = absolute.split('/').map(encode).collect();
    format!("file://{}", encoded.join("/"))
}

pub(crate) use minicode_harness::shared::encode_uri_component as encode;

pub(crate) fn event_session(frame: &Value) -> Option<String> {
    let props = frame.get("properties").filter(|p| p.is_object())?;
    string(props, "sessionID")
        .or_else(|| props.get("info").and_then(|i| string(i, "sessionID")))
        .or_else(|| props.get("part").and_then(|p| string(p, "sessionID")))
        .or_else(|| {
            frame
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.starts_with("session."))
                .then(|| props.get("info").and_then(|i| string(i, "id")))
                .flatten()
        })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub id: String,
    pub kind: String,
    pub message: Option<String>,
    pub call: Option<String>,
    pub tool: Option<String>,
    pub text: Option<String>,
    pub ended: bool,
    pub state: Value,
}

impl Part {
    pub(crate) fn parse(value: &Value) -> Option<Part> {
        Some(Part {
            id: string(value, "id")?,
            kind: string(value, "type")?,
            message: string(value, "messageID"),
            call: string(value, "callID"),
            tool: string(value, "tool"),
            text: value.get("text").and_then(Value::as_str).map(str::to_owned),
            ended: value.pointer("/time/end").is_some_and(|end| !end.is_null()),
            state: value
                .get("state")
                .filter(|s| s.is_object())
                .cloned()
                .unwrap_or_else(|| json!({})),
        })
    }

    fn tool_name(&self) -> &str {
        self.tool.as_deref().unwrap_or("tool")
    }

    pub(crate) fn status(&self) -> &str {
        self.state
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
    }
}

pub(crate) fn tool_kind(name: &str) -> String {
    let lower = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let kind = if is_task_list_tool(name) {
        "tasks"
    } else if has(&["bash", "command", "shell"]) {
        "shell"
    } else if has(&["edit", "write", "patch", "multiedit"]) {
        "edit"
    } else if lower.contains("read") {
        "read"
    } else if has(&["grep", "glob", "search", "find"]) {
        "search"
    } else if lower == "skill" || lower == "skills" {
        "skill"
    } else if matches!(lower.as_str(), "agent" | "task" | "subagent") {
        "agent"
    } else {
        return name.to_owned();
    };
    kind.to_owned()
}

pub(crate) use minicode_harness::shared::task_list::is_task_list_tool;

pub(crate) fn todo_items(name: &str, input: &Value) -> Option<Vec<TaskItem>> {
    if !is_task_list_tool(name) {
        return None;
    }
    Some(minicode_harness::shared::task_list::todo_items(
        input.get("todos")?.as_array()?,
    ))
}

pub(crate) fn tool_preview(part: &Part) -> Option<ToolPreview> {
    let tool = part.tool_name();
    let state = &part.state;
    let kind = tool_kind(tool);
    let input = state.get("input").cloned().unwrap_or(Value::Null);
    let content = state
        .get("output")
        .or_else(|| state.get("metadata"))
        .cloned()
        .unwrap_or(Value::Null);
    let title = state
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(tool)
        .to_owned();
    let update = json!({
        "title": title, "name": tool, "kind": kind,
        "input": input, "rawInput": input, "content": content,
    });
    let base = json!({"title": tool, "name": tool, "kind": kind, "rawInput": input});
    extract_tool_preview(&update, &base)
}

pub(crate) fn tool_title(part: &Part, preview: Option<&ToolPreview>) -> String {
    let tool = part.tool_name();
    let kind = tool_kind(tool);
    let own = part
        .state
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty());
    let input = part.state.get("input").unwrap_or(&Value::Null);
    let command = extract_shell_command(&[input]);
    let skill = extract_skill_name(&[input]);
    let composed = compose_tool_title(ToolTitle {
        kind: Some(&kind),
        title: Some(own.unwrap_or(tool)),
        path: preview.and_then(|p| p.path.as_deref()),
        query: preview.and_then(|p| p.query.as_deref()),
        command: command.as_deref(),
        skill: skill.as_deref(),
        preview_kind: preview.map(|p| p.kind),
        cwd: None,
    });
    if !composed.is_empty() {
        return composed;
    }
    own.unwrap_or(tool).to_owned()
}

pub(crate) fn tool_detail(part: &Part) -> Option<String> {
    let state = &part.state;
    match part.status() {
        "completed" => state
            .get("output")
            .and_then(Value::as_str)
            .map(str::to_owned),
        "error" => {
            if let Some(error) = state.get("error").and_then(Value::as_str) {
                return Some(error.to_owned());
            }
            let error = state.get("error")?;
            [
                error.pointer("/data/message"),
                error.get("message"),
                error.pointer("/error/message"),
            ]
            .into_iter()
            .flatten()
            .find_map(|m| m.as_str().filter(|m| !m.trim().is_empty()))
            .map(str::to_owned)
        }
        "running" => state
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

pub(crate) fn child_session(part: &Part) -> Option<String> {
    let state = &part.state;
    let sources = [state.get("metadata"), Some(state), state.get("input")];
    sources.into_iter().flatten().find_map(|source| {
        [
            "sessionID",
            "sessionId",
            "session_id",
            "childSessionID",
            "subSessionID",
        ]
        .iter()
        .find_map(|key| string(source, key))
    })
}

pub(crate) fn permission_title(permission: &str, patterns: &[String]) -> String {
    let detail = if patterns.is_empty() {
        permission.to_owned()
    } else {
        patterns.join("\n")
    };
    match permission {
        "bash" if detail.is_empty() => "Run command".into(),
        "bash" => format!("Run {detail}"),
        "edit" if detail.is_empty() => "Edit file".into(),
        "edit" => format!("Edit {detail}"),
        "read" if detail.is_empty() => "Read file".into(),
        "read" => format!("Read {detail}"),
        _ if detail.is_empty() => permission.to_owned(),
        _ => detail,
    }
}

pub(crate) fn session_error(error: Option<&Value>) -> String {
    const FAILED: &str = "OpenCode session failed.";
    let Some(error) = error.filter(|e| e.is_object()) else {
        return FAILED.into();
    };
    [
        error.pointer("/data/message"),
        error.get("message"),
        error.pointer("/error/message"),
    ]
    .into_iter()
    .flatten()
    .find_map(|m| m.as_str().filter(|m| !m.trim().is_empty()))
    .map_or_else(|| FAILED.into(), str::to_owned)
}

fn token(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n > 0.0)
        .map_or(0, |n| n as u64)
}

pub(crate) fn context_used(info: &Value) -> Option<u64> {
    let tokens = info.get("tokens").filter(|t| t.is_object())?;
    let used = token(tokens.get("input"))
        + token(tokens.get("output"))
        + token(tokens.get("reasoning"))
        + token(tokens.pointer("/cache/read"))
        + token(tokens.pointer("/cache/write"));
    (used > 0).then_some(used)
}

pub(crate) fn turn_metrics(info: &Value) -> Option<TurnMetrics> {
    let tokens = info.get("tokens").filter(|t| t.is_object())?;
    let input = token(tokens.get("input"));
    let output = token(tokens.get("output")) + token(tokens.get("reasoning"));
    let cache_read = token(tokens.pointer("/cache/read"));
    let cache_write = token(tokens.pointer("/cache/write"));
    let reported = tokens.get("cache").is_some_and(Value::is_object);
    minicode_harness::api::turn_metrics(input, output, cache_read, cache_write, reported)
}

pub(crate) fn aggregate_metrics<'a>(
    metrics: impl Iterator<Item = &'a TurnMetrics>,
) -> Option<TurnMetrics> {
    let mut sum = [0u64; 4];
    for each in metrics {
        for (total, value) in sum.iter_mut().zip([
            each.input_tokens,
            each.output_tokens,
            each.cache_read_tokens,
            each.cache_write_tokens,
        ]) {
            *total += value.unwrap_or(0);
        }
    }
    let [input, output, cache_read, cache_write] = sum;
    if sum.iter().all(|n| *n == 0) {
        return None;
    }
    let cacheable = input + cache_read + cache_write;
    Some(TurnMetrics {
        input_tokens: Some(input),
        output_tokens: Some(output),
        cache_read_tokens: Some(cache_read),
        cache_write_tokens: Some(cache_write),
        cache_hit_percent: (cacheable > 0).then(|| cache_read as f64 / cacheable as f64 * 100.0),
    })
}

pub(crate) fn merge_text(previous: Option<&str>, next: &str) -> (String, String) {
    let previous = previous.unwrap_or_default();
    let latest = if previous.len() > next.len() && previous.starts_with(next) {
        previous
    } else {
        next
    };
    let common = previous
        .char_indices()
        .zip(latest.chars())
        .find(|((_, a), b)| a != b)
        .map_or_else(|| previous.len().min(latest.len()), |((at, _), _)| at);
    let common = if latest.is_char_boundary(common) {
        common
    } else {
        0
    };
    (latest.to_owned(), latest[common..].to_owned())
}

pub(crate) fn string(value: &Value, key: &str) -> Option<String> {
    minicode_harness::shared::json::str_field(value, key).map(str::to_owned)
}

pub(crate) fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn every_tool_name_gets_its_opencode_kind() {
        let kinds: Vec<String> = crate::test_helpers::TOOL_NAMES
            .iter()
            .map(|name| tool_kind(name))
            .collect();
        assert_eq!(
            kinds,
            [
                "tasks",
                "TaskCreate",
                "shell",
                "run_terminal",
                "shell",
                "edit",
                "edit",
                "str_replace",
                "edit",
                "read",
                "search",
                "WebFetch",
                "search",
                "search",
                "search",
                "ls",
                "skill",
                "agent",
                "agent",
                "agent",
                "mcp__x__tool",
            ]
        );
    }

    const VERSION_TEXTS: [&str; 6] = [
        "claude 2.1.3 (Claude Code)",
        "v1..2.3",
        "99999999999999999999.1.2 then 4.5.6",
        "only 1.2 here",
        "1.2.3.4",
        "build-7.8.9-beta",
    ];

    #[test]
    fn a_version_scans_from_every_byte_and_keeps_its_spelling() {
        let read: Vec<_> = VERSION_TEXTS
            .iter()
            .map(|text| parse_version(text))
            .collect();
        assert_eq!(
            read,
            [
                Some(("2.1.3".to_owned(), [2, 1, 3])),
                None,
                Some((
                    "9999999999999999999.1.2".to_owned(),
                    [9_999_999_999_999_999_999, 1, 2]
                )),
                None,
                Some(("1.2.3".to_owned(), [1, 2, 3])),
                Some(("7.8.9".to_owned(), [7, 8, 9]))
            ]
        );
    }
    use minicode_protocol::sessions::PreviewKind;
    use minicode_protocol::sessions::TaskStatus;

    #[test]
    fn a_frame_names_its_owning_session() {
        for frame in [
            json!({"type": "permission.asked", "properties": {"id": "permission_1", "sessionID": "session_1"}}),
            json!({"type": "session.created", "properties": {"info": {"id": "session_1", "parentID": "session_parent"}}}),
            json!({"type": "message.updated", "properties": {"info": {"id": "message_1", "sessionID": "session_1"}}}),
            json!({"type": "message.part.updated", "properties": {"part": {"id": "part_1", "sessionID": "session_1"}}}),
            json!({"type": "message.part.delta", "properties": {"sessionID": "session_1", "partID": "part_1"}}),
        ] {
            assert_eq!(
                event_session(&frame).as_deref(),
                Some("session_1"),
                "{frame}"
            );
        }
        let message =
            json!({"type": "message.updated", "properties": {"info": {"id": "message_1"}}});
        assert_eq!(event_session(&message), None);
    }

    #[test]
    fn a_slug_splits_at_the_first_slash() {
        assert_eq!(
            ModelSlug::parse("anthropic/claude-sonnet-4-6"),
            Some(ModelSlug {
                provider: "anthropic".into(),
                model: "claude-sonnet-4-6".into()
            })
        );
        assert_eq!(
            ModelSlug::parse("openrouter/anthropic/claude-sonnet-4.6").map(|s| s.model),
            Some("anthropic/claude-sonnet-4.6".into())
        );
        for bare in ["glm-5", "/model", "provider/"] {
            assert_eq!(ModelSlug::parse(bare), None, "{bare}");
        }
    }

    #[test]
    fn todo_writes_are_task_activity() {
        assert_eq!(tool_kind("todowrite"), "tasks");
        assert_eq!(tool_kind("bash"), "shell");
        assert_eq!(tool_kind("multiedit"), "edit");
        assert_eq!(tool_kind("Glob"), "search");
        assert_eq!(tool_kind("task"), "agent");
        assert_eq!(tool_kind("webfetch"), "webfetch");
    }

    #[test]
    fn a_failed_tool_shows_its_nested_error() {
        let part = Part::parse(&json!({
            "id": "agent-1", "type": "tool", "tool": "task",
            "state": {"status": "error", "error": {"data": {"message": "worker disconnected"}}},
        }))
        .expect("part");
        assert_eq!(tool_detail(&part).as_deref(), Some("worker disconnected"));
        let running = Part::parse(&json!({
            "id": "r", "type": "tool", "tool": "bash",
            "state": {"status": "running", "title": "Running tests"},
        }))
        .expect("part");
        assert_eq!(tool_detail(&running).as_deref(), Some("Running tests"));
    }

    #[test]
    fn the_listening_line_names_the_address() {
        assert_eq!(
            server_url("opencode server listening on http://127.0.0.1:4096"),
            Some("http://127.0.0.1:4096".into())
        );
        assert_eq!(
            server_url("server listening on http://127.0.0.1:4096."),
            Some("http://127.0.0.1:4096".into())
        );
        assert_eq!(
            server_url("opencode server listening http://localhost:51234"),
            Some("http://localhost:51234".into())
        );
        assert_eq!(server_url("fetching http://example.com"), None);
        assert_eq!(server_url("listening soon"), None);
    }

    #[test]
    fn the_version_gate_accepts_only_2x() {
        assert_eq!(check_version("opencode v2.0.22"), Ok(()));
        assert_eq!(check_version("2.0.0-beta.3"), Ok(()));
        assert_eq!(check_version("opencode 1.14.39"), Err("1.14.39".into()));
        assert_eq!(check_version("3.0.0"), Err("3.0.0".into()));
        assert_eq!(check_version("not a version"), Err("unknown".into()));
    }

    #[test]
    fn merging_keeps_the_longer_snapshot() {
        assert_eq!(
            merge_text(Some("Hel"), "Hello"),
            ("Hello".into(), "lo".into())
        );
        assert_eq!(
            merge_text(Some("Hello world"), "Hello"),
            ("Hello world".into(), String::new())
        );
        assert_eq!(merge_text(None, "Hi"), ("Hi".into(), "Hi".into()));
        assert_eq!(
            merge_text(Some("Привіт"), "Привіт, світ"),
            ("Привіт, світ".into(), ", світ".into())
        );
    }

    #[test]
    fn token_accounting_follows_today() {
        let info = json!({"role": "assistant", "tokens": {
            "input": 1_200, "output": 800, "reasoning": 200,
            "cache": {"read": 40_000, "write": 5_000},
        }});
        assert_eq!(context_used(&info), Some(47_200));
        assert_eq!(context_used(&json!({"role": "assistant"})), None);
        assert_eq!(context_used(&Value::Null), None);
        let zero = json!({"tokens": {"input": 0, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}}});
        assert_eq!(context_used(&zero), None);
        assert_eq!(
            turn_metrics(&info),
            Some(TurnMetrics {
                input_tokens: Some(1_200),
                output_tokens: Some(1_000),
                cache_read_tokens: Some(40_000),
                cache_write_tokens: Some(5_000),
                cache_hit_percent: Some(40_000.0 / 46_200.0 * 100.0),
            })
        );
    }

    #[test]
    fn a_turns_metrics_add_up() {
        let first = turn_metrics(
            &json!({"tokens": {"input": 10, "output": 4, "cache": {"read": 6, "write": 3}}}),
        );
        let second = turn_metrics(&json!({"tokens": {"input": 1, "output": 1}}));
        let sum = aggregate_metrics([first, second].iter().flatten()).expect("metrics");
        assert_eq!(sum.input_tokens, Some(11));
        assert_eq!(sum.output_tokens, Some(5));
        assert_eq!(sum.cache_hit_percent, Some(6.0 / 20.0 * 100.0));
        assert_eq!(aggregate_metrics(std::iter::empty()), None);
    }

    #[test]
    fn permission_titles_name_the_action() {
        assert_eq!(
            permission_title("bash", &["git status".into()]),
            "Run git status"
        );
        assert_eq!(permission_title("edit", &[]), "Edit edit");
        assert_eq!(
            permission_title("external_directory", &["/a/*".into(), "/b/*".into()]),
            "/a/*\n/b/*"
        );
        assert_eq!(permission_title("webfetch", &[]), "webfetch");
    }

    #[test]
    fn session_errors_show_their_message() {
        assert_eq!(
            session_error(Some(&json!({"data": {"message": "Rate limited"}}))),
            "Rate limited"
        );
        assert_eq!(
            session_error(Some(&json!({"name": "X"}))),
            "OpenCode session failed."
        );
        assert_eq!(session_error(None), "OpenCode session failed.");
    }

    #[test]
    fn only_text_and_images_go_as_files() {
        let attachment = |name: &str, mime: &str, kind| TurnAttachment {
            name: name.into(),
            mime_type: mime.into(),
            kind,
            path: PathBuf::from(format!("/work/{name}")),
        };
        let attachments = [
            attachment("a b.png", "image/png", AttachmentKind::Image),
            attachment("b.bin", "application/octet-stream", AttachmentKind::File),
            attachment("dir", "inode/directory", AttachmentKind::Folder),
        ];
        assert_eq!(
            prompt_parts("  look  ", &attachments).unwrap(),
            vec![
                PromptPart::Text(
                    "look\n\nAttached file (read from disk): \"/work/b.bin\"\n\nAttached folder (list or read the files inside from this path): \"/work/dir\"".into()
                ),
                PromptPart::File {
                    filename: "a b.png".into(),
                    url: "file:///work/a%20b.png".into(),
                },
            ]
        );
        assert_eq!(
            prompt_parts("", &attachments[..1]).unwrap()[0],
            PromptPart::Text(attachments::ATTACHMENT_ONLY_PROMPT.into())
        );
        assert!(prompt_parts("  ", &[]).unwrap().is_empty());
    }

    #[test]
    fn tool_rows_take_their_title_and_preview_from_the_input() {
        let shell = Part::parse(
            &json!({"id": "p", "type": "tool", "tool": "bash", "callID": "c",
            "state": {"status": "running", "input": {"command": "cargo test"}}}),
        )
        .expect("part");
        assert_eq!(
            tool_title(&shell, tool_preview(&shell).as_ref()),
            "cargo test"
        );
        let read = Part::parse(&json!({"id": "r", "type": "tool", "tool": "read",
            "state": {"status": "completed", "input": {"filePath": "src/a.ts"}, "output": "x"}}))
        .expect("part");
        let preview = tool_preview(&read).expect("a read preview");
        assert_eq!(preview.kind, PreviewKind::Read);
        assert!(tool_title(&read, Some(&preview)).contains("src/a.ts"));
        let items = todo_items(
            "todowrite",
            &json!({"todos": [{"id": 1, "content": "Write", "status": "in_progress"}, {"text": "  "}]}),
        )
        .expect("a task list");
        assert_eq!(
            items,
            vec![TaskItem {
                id: Some("1".into()),
                text: "Write".into(),
                status: TaskStatus::InProgress
            }]
        );
        assert_eq!(todo_items("bash", &json!({"todos": []})), None);
    }

    #[test]
    fn encoding_matches_encode_uri_component() {
        assert_eq!(encode("/repo"), "%2Frepo");
        assert_eq!(
            encode("/a b/проєкт"),
            "%2Fa%20b%2F%D0%BF%D1%80%D0%BE%D1%94%D0%BA%D1%82"
        );
        assert_eq!(encode("a-b_c.d!~*'()"), "a-b_c.d!~*'()");
    }
}
