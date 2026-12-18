use minicode_protocol::sessions::{Block, TaskItem, TaskStatus, TasksBlock};

use super::session_turns::Turn;

pub const COMPLETE: &str = "Complete";

pub fn shown_task_items(items: &[TaskItem]) -> Vec<&TaskItem> {
    items
        .iter()
        .filter(|item| item.status != TaskStatus::Unknown)
        .collect()
}

pub fn task_list_progress_label(items: &[TaskItem]) -> String {
    let shown = shown_task_items(items);
    let completed = shown
        .iter()
        .filter(|item| item.status == TaskStatus::Completed)
        .count();
    let actionable = shown
        .iter()
        .filter(|item| item.status != TaskStatus::Cancelled)
        .count();
    if actionable > 0 && completed == actionable {
        return COMPLETE.to_owned();
    }
    let of = if actionable > 0 {
        actionable
    } else {
        shown.len()
    };
    format!("{completed} of {of}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskCounts {
    pub in_progress: usize,
    pub done: usize,
    pub cancelled: usize,
}

pub fn task_counts(items: &[TaskItem]) -> TaskCounts {
    items
        .iter()
        .fold(TaskCounts::default(), |counts, item| match item.status {
            TaskStatus::InProgress => TaskCounts {
                in_progress: counts.in_progress + 1,
                ..counts
            },
            TaskStatus::Completed => TaskCounts {
                done: counts.done + 1,
                ..counts
            },
            TaskStatus::Cancelled => TaskCounts {
                cancelled: counts.cancelled + 1,
                ..counts
            },
            TaskStatus::Pending | TaskStatus::Unknown => counts,
        })
}

pub fn latest_task_list(turns: &[Turn]) -> Option<&TasksBlock> {
    let agent = turns.iter().rev().find_map(|turn| match turn {
        Turn::Agent(agent) => Some(agent),
        Turn::User(_) => None,
    })?;
    agent
        .work_blocks()
        .iter()
        .rev()
        .find_map(|block| match block.as_ref() {
            Block::Tasks(tasks) if !shown_task_items(&tasks.items).is_empty() => Some(tasks),
            _ => None,
        })
}

pub fn current_task_index(items: &[TaskItem]) -> Option<usize> {
    let shown = shown_task_items(items);
    shown
        .iter()
        .position(|item| item.status == TaskStatus::InProgress)
        .or_else(|| {
            shown
                .iter()
                .position(|item| item.status == TaskStatus::Pending)
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use minicode_protocol::sessions::Session;
    use serde_json::json;

    use super::*;
    use crate::rules::session_turns::group_turns;

    fn block(value: serde_json::Value) -> Arc<Block> {
        Arc::new(serde_json::from_value(value).expect("synthetic block"))
    }

    fn session(busy: bool) -> Session {
        serde_json::from_value(json!({
            "id": "s", "cwd": "/w", "harness": "claude", "model": "m",
            "modelSettings": {}, "title": "Test", "runtimeMode": "supervised", "busy": busy
        }))
        .expect("synthetic session")
    }

    fn tasks(id: &str, statuses: &[&str]) -> Arc<Block> {
        let items: Vec<_> = statuses
            .iter()
            .enumerate()
            .map(|(index, status)| json!({ "text": format!("Step {index}"), "status": status }))
            .collect();
        block(json!({ "role": "tasks", "id": id, "text": "Tasks", "items": items }))
    }

    fn prompt(id: &str) -> Arc<Block> {
        block(json!({ "id": id, "role": "user", "text": "Go" }))
    }

    fn reply(id: &str) -> Arc<Block> {
        block(json!({ "id": id, "role": "assistant", "text": "Done" }))
    }

    fn latest(blocks: &[Arc<Block>], busy: bool) -> Option<String> {
        let turns = group_turns(blocks, &session(busy), None);
        latest_task_list(turns.list()).map(|tasks| tasks.id.clone())
    }

    #[test]
    fn the_newest_list_of_the_last_reply_wins() {
        let blocks = [
            prompt("u1"),
            tasks("k1", &["in_progress", "pending"]),
            tasks("k2", &["completed", "in_progress"]),
            reply("a1"),
        ];
        assert_eq!(latest(&blocks, false).as_deref(), Some("k2"));
    }

    #[test]
    fn a_later_turn_without_a_list_leaves_nothing_to_show() {
        let blocks = [
            prompt("u1"),
            tasks("k1", &["completed"]),
            reply("a1"),
            prompt("u2"),
            reply("a2"),
        ];
        assert_eq!(
            latest(&blocks, false),
            None,
            "an older turn's list is stale once a new turn ends without one"
        );
    }

    #[test]
    fn a_running_turn_keeps_its_list_across_a_steer() {
        let blocks = [
            block(json!({ "id": "u1", "role": "user", "text": "Go",
                "turn": { "runId": "r1", "state": "running" } })),
            tasks("k1", &["in_progress", "pending"]),
            block(json!({ "id": "u-steer", "role": "user", "text": "Also this" })),
            reply("a1"),
        ];
        assert_eq!(latest(&blocks, true).as_deref(), Some("k1"));
    }

    #[test]
    fn a_list_of_only_unknown_items_is_not_shown() {
        let blocks = [prompt("u1"), tasks("k1", &["later"]), reply("a1")];
        assert_eq!(latest(&blocks, false), None);
    }

    fn items(statuses: &[&str]) -> Vec<TaskItem> {
        match tasks("k", statuses).as_ref() {
            Block::Tasks(list) => list.items.clone(),
            _ => unreachable!("a tasks block"),
        }
    }

    #[test]
    fn counts_split_running_finished_and_dropped_steps() {
        let list = items(&[
            "in_progress",
            "completed",
            "completed",
            "cancelled",
            "pending",
        ]);
        assert_eq!(
            task_counts(&list),
            TaskCounts {
                in_progress: 1,
                done: 2,
                cancelled: 1,
            }
        );
    }

    #[test]
    fn the_current_step_is_the_running_one_else_the_first_pending() {
        assert_eq!(
            current_task_index(&items(&["completed", "in_progress", "pending"])),
            Some(1)
        );
        assert_eq!(
            current_task_index(&items(&["completed", "pending", "pending"])),
            Some(1)
        );
        assert_eq!(current_task_index(&items(&["completed"])), None);
    }
}
