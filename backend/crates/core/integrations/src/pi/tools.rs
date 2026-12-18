use serde_json::{Map, Value};

use minicode_harness::api::tool_preview::{preview_from_tool_input, title_from_tool_input};
use minicode_harness::shared::task_list::{self, is_task_list_tool};
use minicode_protocol::sessions::{TaskItem, ToolPreview};

pub(crate) fn kind(name: &str) -> String {
    let lower = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let kind = if is_task_list_tool(name) {
        "tasks"
    } else if has(&["bash", "command", "shell"]) {
        "execute"
    } else if has(&["edit", "write", "patch", "replace"]) {
        "edit"
    } else if lower.contains("read") {
        "read"
    } else if has(&["grep", "glob", "search", "find"]) || lower == "ls" {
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

fn management_action<'a>(name: &str, input: &'a Map<String, Value>) -> Option<&'a str> {
    name.eq_ignore_ascii_case("subagent")
        .then(|| input.get("action").and_then(Value::as_str))
        .flatten()
        .filter(|action| !action.trim().is_empty())
}

pub(crate) fn call_kind(name: &str, input: &Map<String, Value>) -> String {
    if management_action(name, input).is_some() {
        "other".into()
    } else {
        kind(name)
    }
}

pub(crate) fn is_agent(name: &str, input: &Map<String, Value>) -> bool {
    call_kind(name, input) == "agent"
}

pub(crate) fn title(name: &str, input: &Map<String, Value>) -> String {
    if let Some(action) = management_action(name, input) {
        return format!("Manage agents · {action}");
    }
    title_from_tool_input(name, &call_kind(name, input), &Value::Object(input.clone()))
}

pub(crate) fn preview(
    name: &str,
    input: &Map<String, Value>,
    output: Option<&str>,
) -> Option<ToolPreview> {
    preview_from_tool_input(
        name,
        &call_kind(name, input),
        &Value::Object(input.clone()),
        output,
    )
}

pub(crate) fn summary(name: &str, input: &Map<String, Value>) -> String {
    const LIMIT: usize = 400;
    let field = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    };
    if let Some(command) = field("command").or_else(|| field("cmd")) {
        let command: String = command.chars().take(LIMIT).collect();
        return format!("{name}: {command}");
    }
    if let Some(path) = field("path")
        .or_else(|| field("file_path"))
        .or_else(|| field("filePath"))
    {
        return format!("{name}: {path}");
    }
    let serialized = Value::Object(input.clone()).to_string();
    if serialized.chars().count() <= LIMIT {
        return format!("{name}: {serialized}");
    }
    let cut: String = serialized.chars().take(LIMIT - 3).collect();
    format!("{name}: {cut}...")
}

pub(crate) fn task_list(name: &str, input: &Map<String, Value>) -> Option<Vec<TaskItem>> {
    if !is_task_list_tool(name) {
        return None;
    }
    let todos = input.get("todos")?.as_array()?;
    Some(task_list::todo_items(todos))
}

#[cfg(test)]
mod tests {
    use minicode_protocol::sessions::{PreviewKind, TaskStatus};
    use serde_json::json;

    use super::*;

    #[test]
    fn every_tool_name_gets_its_pi_kind() {
        let kinds: Vec<String> = crate::test_helpers::TOOL_NAMES
            .iter()
            .map(|name| kind(name))
            .collect();
        assert_eq!(
            kinds,
            [
                "tasks",
                "TaskCreate",
                "execute",
                "run_terminal",
                "execute",
                "edit",
                "edit",
                "edit",
                "edit",
                "read",
                "search",
                "WebFetch",
                "search",
                "search",
                "search",
                "search",
                "skill",
                "agent",
                "agent",
                "agent",
                "mcp__x__tool",
            ]
        );
    }

    fn input(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    #[test]
    fn kinds_and_titles_of_built_in_tools() {
        for (name, want) in [
            ("bash", "execute"),
            ("edit", "edit"),
            ("write", "edit"),
            ("todo_write", "tasks"),
            ("read", "read"),
            ("grep", "search"),
            ("find", "search"),
            ("ls", "search"),
            ("skill", "skill"),
            ("task", "agent"),
            ("subagent", "agent"),
            ("web_fetch", "web_fetch"),
        ] {
            assert_eq!(kind(name), want, "{name}");
        }
        assert_eq!(
            title("bash", &input(json!({"command": "git status -s"}))),
            "git status -s"
        );
        assert!(title("read", &input(json!({"path": "src/a.ts"}))).contains("src/a.ts"));
        assert_eq!(
            preview("write", &input(json!({"path": "src/a.ts"})), None).map(|p| p.kind),
            Some(PreviewKind::Write)
        );
    }

    #[test]
    fn subagent_management_calls_are_not_agent_runs() {
        let management = input(json!({"action": "status", "id": "run-1"}));
        assert_eq!(call_kind("subagent", &management), "other");
        assert!(!is_agent("subagent", &management));
        assert_eq!(title("subagent", &management), "Manage agents · status");

        let launch = input(json!({"agent": "reviewer", "task": "Review the fix"}));
        assert_eq!(call_kind("subagent", &launch), "agent");
        assert!(is_agent("subagent", &launch));
    }

    #[test]
    fn a_summary_is_one_bounded_line() {
        assert_eq!(
            summary("bash", &input(json!({"command": "ls"}))),
            "bash: ls"
        );
        assert_eq!(
            summary("edit", &input(json!({"path": "a.rs", "oldText": "x"}))),
            "edit: a.rs"
        );
        let long = summary("write", &input(json!({"content": "x".repeat(500)})));
        assert!(long.ends_with("..."), "{long}");
        assert_eq!(long.chars().count(), "write: ".len() + 400);
        let command = summary(
            "bash",
            &input(json!({"command": " ", "cmd": "é".repeat(500)})),
        );
        assert_eq!(command, format!("bash: {}", "é".repeat(400)));
        assert_eq!(
            summary(
                "read",
                &input(json!({"path": "", "filePath": "b.rs", "description": "d"}))
            ),
            "read: b.rs"
        );
    }

    #[test]
    fn a_todo_tool_carries_its_task_list() {
        let todos = input(json!({"todos": [
            {"content": "Write tests", "status": "in_progress"},
            {"activeForm": "  Ship  ", "status": "done", "id": 2},
            {"content": "  "}
        ]}));
        assert_eq!(
            task_list("todo_write", &todos),
            Some(vec![
                TaskItem {
                    id: None,
                    text: "Write tests".into(),
                    status: TaskStatus::InProgress
                },
                TaskItem {
                    id: Some("2".into()),
                    text: "Ship".into(),
                    status: TaskStatus::Completed
                },
            ])
        );
        assert_eq!(task_list("bash", &todos), None);
    }
}
