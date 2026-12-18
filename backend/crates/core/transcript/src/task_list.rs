use minicode_protocol::sessions::{TaskItem, TaskStatus};

pub(crate) fn task_list_text(items: &[TaskItem]) -> String {
    items
        .iter()
        .map(|item| format!("{} {}", mark(item.status), item.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn mark(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Completed => "[x]",
        TaskStatus::InProgress => "[~]",
        TaskStatus::Cancelled => "[-]",
        TaskStatus::Pending | TaskStatus::Unknown => "[ ]",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, status: TaskStatus) -> TaskItem {
        TaskItem {
            id: None,
            text: text.into(),
            status,
        }
    }

    #[test]
    fn keeps_a_searchable_text_representation() {
        let items = [
            item("Inspect", TaskStatus::Completed),
            item("Implement", TaskStatus::InProgress),
            item("Verify", TaskStatus::Pending),
            item("Skip", TaskStatus::Cancelled),
        ];
        assert_eq!(
            task_list_text(&items),
            "[x] Inspect\n[~] Implement\n[ ] Verify\n[-] Skip"
        );
        assert_eq!(task_list_text(&[]), "");
    }
}
