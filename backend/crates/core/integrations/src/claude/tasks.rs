use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use super::wire::{self, str_field};
use minicode_harness::api::{HarnessEvent, RestoreState};
use minicode_protocol::sessions::{TaskItem, TaskStatus};

pub(crate) const TASKS_KEY: &str = "claude-tasks";

#[derive(Clone, Default)]
pub(crate) struct Tasks(Arc<Mutex<TaskMap>>);

#[derive(Default)]
struct TaskMap {
    conversation: String,
    items: Vec<TaskItem>,
}

impl Tasks {
    fn lock(&self) -> MutexGuard<'_, TaskMap> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn opened(conversation: &str, restore: Option<&RestoreState>) -> Tasks {
        let items = restore
            .into_iter()
            .flat_map(|restore| &restore.task_lists)
            .rfind(|list| {
                list.key.as_deref() == Some(TASKS_KEY)
                    && list.provider_session_id.as_deref() == Some(conversation)
            })
            .map(|list| {
                list.items
                    .iter()
                    .filter(|item| item.id.is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        Tasks(Arc::new(Mutex::new(TaskMap {
            conversation: conversation.to_owned(),
            items,
        })))
    }

    pub(crate) fn bind(&self, conversation: &str) {
        let mut map = self.lock();
        if map.conversation != conversation {
            *map = TaskMap {
                conversation: conversation.to_owned(),
                items: Vec::new(),
            };
        }
    }

    pub(crate) fn clear(&self) {
        self.lock().items.clear();
    }

    pub(crate) fn apply(&self, tool: &str, input: &Value, result: &str) -> Option<HarnessEvent> {
        let mut map = self.lock();
        if !fold(&mut map.items, tool.trim(), input, result) {
            return None;
        }
        Some(HarnessEvent::TasksUpdated {
            key: Some(TASKS_KEY.into()),
            explanation: None,
            merge: false,
            authoritative: true,
            provider_session_id: Some(map.conversation.clone()),
            items: map.items.clone(),
        })
    }
}

fn fold(items: &mut Vec<TaskItem>, tool: &str, input: &Value, result: &str) -> bool {
    match tool {
        "TaskCreate" => {
            let text = ["subject", "activeForm", "description"]
                .iter()
                .find_map(|key| str_field(input, key));
            let (Some(text), Some(id)) = (text, created_id(result)) else {
                return false;
            };
            let item = TaskItem {
                id: Some(id.clone()),
                text: text.trim().to_owned(),
                status: TaskStatus::Pending,
            };
            match items.iter_mut().find(|item| item.id.as_ref() == Some(&id)) {
                Some(known) => *known = item,
                None => items.push(item),
            }
            true
        }
        "TaskUpdate" => {
            let id = match input.get("taskId") {
                Some(Value::Number(id)) => id.to_string(),
                Some(Value::String(id)) => id.trim().trim_start_matches('#').to_owned(),
                _ => return false,
            };
            let Some(at) = items
                .iter()
                .position(|item| !id.is_empty() && item.id.as_deref() == Some(id.as_str()))
            else {
                return false;
            };
            let status = str_field(input, "status").map(|status| status.trim().to_lowercase());
            if status.as_deref() == Some("deleted") {
                items.remove(at);
                return true;
            }
            let item = &mut items[at];
            if let Some(subject) = str_field(input, "subject") {
                subject.trim().clone_into(&mut item.text);
            }
            if let Some(status) = status {
                item.status = wire::task_status(Some(&Value::String(status)));
            }
            true
        }
        _ => false,
    }
}

fn created_id(result: &str) -> Option<String> {
    const MARK: &str = "Task #";
    result.match_indices(MARK).find_map(|(at, _)| {
        let id: String = result[at + MARK.len()..]
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != ':')
            .collect();
        (!id.is_empty()).then_some(id)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use minicode_protocol::sessions::TasksBlock;

    fn item(id: &str, text: &str, status: TaskStatus) -> TaskItem {
        TaskItem {
            id: Some(id.into()),
            text: text.into(),
            status,
        }
    }

    fn items(event: Option<HarnessEvent>) -> Vec<TaskItem> {
        match event {
            Some(HarnessEvent::TasksUpdated { items, .. }) => items,
            other => panic!("not a task list: {other:?}"),
        }
    }

    #[test]
    fn creates_and_updates_fold_into_one_list() {
        let tasks = Tasks::opened("sess_1", None);
        let created = tasks.apply(
            "TaskCreate",
            &json!({"subject": "Write tests", "description": "Cover the parser"}),
            "Task #1 created successfully: Write tests",
        );
        assert_eq!(
            created,
            Some(HarnessEvent::TasksUpdated {
                key: Some(TASKS_KEY.into()),
                explanation: None,
                merge: false,
                authoritative: true,
                provider_session_id: Some("sess_1".into()),
                items: vec![item("1", "Write tests", TaskStatus::Pending)],
            })
        );
        tasks.apply(
            "TaskCreate",
            &json!({"activeForm": "  Shipping  "}),
            "Task #2: Ship",
        );
        let renamed = tasks.apply(
            "TaskUpdate",
            &json!({"taskId": 1, "subject": "Write parser tests", "status": "in_progress"}),
            "Updated task #1 subject, status",
        );
        assert_eq!(
            items(renamed),
            [
                item("1", "Write parser tests", TaskStatus::InProgress),
                item("2", "Shipping", TaskStatus::Pending),
            ]
        );
        let done = tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "#2", "status": "completed"}),
            "",
        );
        assert_eq!(items(done)[1].status, TaskStatus::Completed);
        let deleted = tasks.apply(
            "TaskUpdate",
            &json!({"taskId": " 1 ", "status": "Deleted"}),
            "",
        );
        assert_eq!(
            items(deleted),
            [item("2", "Shipping", TaskStatus::Completed)]
        );
        for (tool, input, result) in [
            (
                "TaskUpdate",
                json!({"taskId": "9", "status": "completed"}),
                "",
            ),
            ("TaskUpdate", json!({"status": "completed"}), ""),
            ("TaskCreate", json!({"subject": "No id"}), "created"),
            ("TaskCreate", json!({"subject": "  "}), "Task #3 created"),
            ("TaskList", json!({}), "Task #2"),
        ] {
            assert_eq!(tasks.apply(tool, &input, result), None, "{tool} {input}");
        }
    }

    fn persisted(conversation: &str, items: Vec<TaskItem>) -> TasksBlock {
        TasksBlock {
            id: format!("tasks-{conversation}"),
            text: String::new(),
            key: Some(TASKS_KEY.into()),
            provider_session_id: Some(conversation.into()),
            explanation: None,
            items,
        }
    }

    #[test]
    fn a_reopened_conversation_reseeds_its_own_latest_list() {
        let todo = TasksBlock {
            key: None,
            ..persisted("sess_1", vec![item("t", "Todo", TaskStatus::Pending)])
        };
        let mut unnamed = item("x", "No id", TaskStatus::Pending);
        unnamed.id = None;
        let restore = RestoreState {
            task_lists: vec![
                persisted("sess_1", vec![item("1", "Old", TaskStatus::Pending)]),
                persisted(
                    "sess_1",
                    vec![
                        item("1", "Write tests", TaskStatus::Pending),
                        item("2", "Ship it", TaskStatus::Pending),
                        unnamed,
                    ],
                ),
                persisted("sess_2", vec![item("1", "Other", TaskStatus::Pending)]),
                todo,
            ],
        };
        let tasks = Tasks::opened("sess_1", Some(&restore));
        let updated = tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "2", "status": "completed"}),
            "",
        );
        assert_eq!(
            items(updated),
            [
                item("1", "Write tests", TaskStatus::Pending),
                item("2", "Ship it", TaskStatus::Completed),
            ]
        );
        let other = Tasks::opened("sess_3", Some(&restore));
        assert_eq!(other.apply("TaskUpdate", &json!({"taskId": "1"}), ""), None);
    }

    #[test]
    fn another_conversation_or_a_lost_one_starts_empty() {
        let tasks = Tasks::opened("sess_1", None);
        tasks.apply("TaskCreate", &json!({"subject": "Write tests"}), "Task #1");
        tasks.bind("sess_1");
        assert!(
            tasks
                .apply("TaskUpdate", &json!({"taskId": "1"}), "")
                .is_some()
        );
        tasks.bind("sess_2");
        let fresh = tasks.apply("TaskCreate", &json!({"subject": "Fresh task"}), "Task #1");
        let Some(HarnessEvent::TasksUpdated {
            provider_session_id,
            items,
            ..
        }) = fresh
        else {
            panic!("no list");
        };
        assert_eq!(provider_session_id.as_deref(), Some("sess_2"));
        assert_eq!(items, [item("1", "Fresh task", TaskStatus::Pending)]);
        tasks.clear();
        assert_eq!(tasks.apply("TaskUpdate", &json!({"taskId": "1"}), ""), None);
    }
}
