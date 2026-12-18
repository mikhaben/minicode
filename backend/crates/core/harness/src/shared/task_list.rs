use serde_json::Value;

use minicode_protocol::sessions::{TaskItem, TaskStatus};

pub fn is_task_list_tool(name: &str) -> bool {
    let squashed: String = name
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    ["todowrite", "writetodos", "updatetodos"]
        .iter()
        .any(|candidate| squashed.ends_with(candidate))
}

pub fn todo_items(todos: &[Value]) -> Vec<TaskItem> {
    todos
        .iter()
        .filter_map(|todo| {
            let text = ["content", "activeForm", "text"].iter().find_map(|key| {
                todo.get(*key)
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
            })?;
            let id = match todo.get("id") {
                Some(Value::String(id)) => Some(id.trim().to_owned()).filter(|id| !id.is_empty()),
                Some(Value::Number(id)) => Some(id.to_string()),
                _ => None,
            };
            Some(TaskItem {
                id,
                text: text.trim().to_owned(),
                status: task_status(todo.get("status")),
            })
        })
        .collect()
}

pub fn task_status(status: Option<&Value>) -> TaskStatus {
    let squashed: String = status
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    match squashed.as_str() {
        "completed" | "complete" | "done" => TaskStatus::Completed,
        "inprogress" | "active" | "running" => TaskStatus::InProgress,
        "cancelled" | "canceled" | "skipped" => TaskStatus::Cancelled,
        _ => TaskStatus::Pending,
    }
}
