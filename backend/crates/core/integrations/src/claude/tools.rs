use serde_json::Value;

use minicode_harness::api::tool_preview::{
    is_agent_tool_name, preview_from_tool_input, title_from_tool_input,
};
pub(crate) use minicode_harness::shared::task_list::is_task_list_tool;
use minicode_protocol::sessions::ToolPreview;

pub(crate) fn kind(name: &str) -> String {
    let lower = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let kind = if is_task_list_tool(name) || is_claude_task_tool(name) {
        "tasks"
    } else if has(&["bash", "command", "shell", "terminal"]) {
        "execute"
    } else if has(&["edit", "write", "patch", "replace", "multiedit"]) {
        "edit"
    } else if lower.contains("read") {
        "read"
    } else if matches!(lower.as_str(), "websearch" | "webfetch") {
        "web"
    } else if has(&["grep", "glob", "search"]) {
        "search"
    } else if lower == "skill" || lower == "skills" {
        "skill"
    } else if is_agent_tool_name(name) {
        "agent"
    } else {
        return name.to_owned();
    };
    kind.to_owned()
}

pub(crate) fn is_agent(name: &str) -> bool {
    is_agent_tool_name(name)
}

fn is_claude_task_tool(name: &str) -> bool {
    matches!(
        name.trim(),
        "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet"
    )
}

pub(crate) fn title(name: &str, input: &Value) -> String {
    let kind = kind(name);
    title_from_tool_input(
        name,
        if name.eq_ignore_ascii_case("WebSearch") {
            "search"
        } else {
            &kind
        },
        input,
    )
}

pub(crate) fn preview(name: &str, input: &Value, output: Option<&str>) -> Option<ToolPreview> {
    let kind = kind(name);
    preview_from_tool_input(
        name,
        if name.eq_ignore_ascii_case("WebSearch") {
            "search"
        } else {
            &kind
        },
        input,
        output,
    )
}

pub(crate) fn summary(name: &str, input: &Value) -> String {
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
    if let Some(description) = field("description") {
        return description.to_owned();
    }
    let serialized = input.to_string();
    if serialized.chars().count() <= LIMIT {
        return format!("{name}: {serialized}");
    }
    let cut: String = serialized.chars().take(LIMIT - 3).collect();
    format!("{name}: {cut}...")
}

#[cfg(test)]
mod tests {
    use minicode_protocol::sessions::{PreviewKind, PreviewLineKind};
    use serde_json::json;

    use super::*;

    #[test]
    fn every_tool_name_gets_its_claude_kind() {
        let kinds: Vec<String> = crate::test_helpers::TOOL_NAMES
            .iter()
            .map(|name| kind(name))
            .collect();
        assert_eq!(
            kinds,
            [
                "tasks",
                "tasks",
                "execute",
                "execute",
                "execute",
                "edit",
                "edit",
                "edit",
                "edit",
                "read",
                "web",
                "web",
                "search",
                "search",
                "find",
                "ls",
                "skill",
                "agent",
                "agent",
                "agent",
                "mcp__x__tool",
            ]
        );
    }

    #[test]
    fn kinds_follow_todays_order() {
        for (name, want) in [
            ("Bash", "execute"),
            ("Edit", "edit"),
            ("MultiEdit", "edit"),
            ("Write", "edit"),
            ("NotebookEdit", "edit"),
            ("Read", "read"),
            ("NotebookRead", "read"),
            ("Grep", "search"),
            ("Glob", "search"),
            ("WebSearch", "web"),
            ("TodoWrite", "tasks"),
            ("TaskCreate", "tasks"),
            ("Task", "agent"),
            ("Agent", "agent"),
            ("Skill", "skill"),
            ("WebFetch", "web"),
            ("ExitPlanMode", "ExitPlanMode"),
        ] {
            assert_eq!(kind(name), want, "{name}");
        }
    }

    #[test]
    fn web_tools_keep_their_identity_without_changing_their_titles() {
        assert_eq!(kind("WebSearch"), "web");
        assert_eq!(kind("WebFetch"), "web");
        assert_eq!(title("WebSearch", &json!({"query": "Rust"})), "Find Rust");
        assert_eq!(
            title("WebFetch", &json!({"url": "https://example.com"})),
            "WebFetch"
        );
        assert_eq!(kind("Grep"), "search");
    }

    #[test]
    fn titles_name_what_the_tool_acts_on() {
        assert_eq!(
            title("Bash", &json!({"command": "git status"})),
            "git status"
        );
        assert_eq!(
            title("Read", &json!({"file_path": "/repo/src/App.tsx"})),
            "Read /repo/src/App.tsx"
        );
        assert_eq!(title("Grep", &json!({"pattern": "TODO"})), "Find TODO");
        assert_eq!(
            title(
                "Agent",
                &json!({"description": "Explore", "subagent_type": "explore"})
            ),
            "Explore"
        );
        assert_eq!(title("Skill", &json!({"skill": "commit"})), "Skill /commit");
    }

    #[test]
    fn edit_and_shell_previews() {
        let edit = preview(
            "Edit",
            &json!({"file_path": "/repo/a.rs", "old_string": "a\nb\n", "new_string": "a\nc\n"}),
            None,
        )
        .expect("an edit preview");
        assert_eq!(edit.kind, PreviewKind::Write);
        assert_eq!(edit.path.as_deref(), Some("/repo/a.rs"));
        assert_eq!((edit.additions, edit.deletions), (Some(1), Some(1)));
        assert!(
            edit.lines
                .iter()
                .flatten()
                .any(|line| line.kind == PreviewLineKind::Add && line.text == "c")
        );
        let read =
            preview("Bash", &json!({"command": "cat src/main.rs"}), None).expect("a shell preview");
        assert_eq!(read.kind, PreviewKind::Shell);
        assert_eq!(read.path.as_deref(), Some("src/main.rs"));
        assert_eq!(
            preview("Bash", &json!({"command": "ls"}), Some("a\nb\n")),
            None
        );
    }

    #[test]
    fn a_summary_is_one_bounded_line() {
        assert_eq!(summary("Bash", &json!({"command": "ls"})), "Bash: ls");
        assert_eq!(
            summary("Agent", &json!({"description": "Review"})),
            "Review"
        );
        let long = summary("Write", &json!({"content": "x".repeat(500)}));
        assert!(long.ends_with("..."), "{long}");
        assert_eq!(long.chars().count(), "Write: ".len() + 400);
        let command = summary("Bash", &json!({"command": " ", "cmd": "é".repeat(500)}));
        assert_eq!(command, format!("Bash: {}", "é".repeat(400)));
        assert_eq!(
            summary(
                "Agent",
                &json!({"command": "", "description": "d".repeat(500)})
            ),
            "d".repeat(500)
        );
    }
}
