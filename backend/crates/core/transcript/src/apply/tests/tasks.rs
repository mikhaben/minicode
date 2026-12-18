use super::*;

#[test]
fn updates_one_structured_checklist() {
    let mut s = new_session(codex::ID, "/tmp");
    send(&mut s, "fix it", 0);
    apply(
        &mut s,
        HarnessEvent::TasksUpdated {
            key: Some("turn_1".into()),
            explanation: Some("Starting with the regression.".into()),
            merge: false,
            authoritative: false,
            provider_session_id: None,
            items: vec![
                item(None, "Inspect", TaskStatus::InProgress),
                item(None, "Verify", TaskStatus::Pending),
            ],
        },
    );
    let id = task_lists(&s)[0].id.clone();
    apply(&mut s, started("call_1", "Read src/App.tsx", None, None));
    apply(
        &mut s,
        tasks(
            Some("turn_1"),
            vec![
                item(None, "Inspect", TaskStatus::Completed),
                item(None, "Verify", TaskStatus::InProgress),
            ],
        ),
    );
    let lists = task_lists(&s);
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].id, id);
    assert_eq!(lists[0].text, "[x] Inspect\n[~] Verify");
    assert_eq!(lists[0].key.as_deref(), Some("turn_1"));
    assert_eq!(
        lists[0].items,
        [
            item(None, "Inspect", TaskStatus::Completed),
            item(None, "Verify", TaskStatus::InProgress),
        ]
    );
    assert_eq!(lists[0].explanation, None);
}

#[test]
fn merges_partial_status_updates() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "fix it", 0);
    apply(
        &mut s,
        tasks(
            None,
            vec![
                item(Some("1"), "Inspect", TaskStatus::Completed),
                item(Some("2"), "Implement", TaskStatus::InProgress),
                item(Some("3"), "Verify", TaskStatus::Pending),
            ],
        ),
    );
    apply(
        &mut s,
        HarnessEvent::TasksUpdated {
            key: None,
            explanation: None,
            merge: true,
            authoritative: false,
            provider_session_id: None,
            items: vec![item(
                Some("2"),
                "Implementing the fix",
                TaskStatus::Completed,
            )],
        },
    );
    assert_eq!(
        task_lists(&s)[0].items,
        [
            item(Some("1"), "Inspect", TaskStatus::Completed),
            item(Some("2"), "Implement", TaskStatus::Completed),
            item(Some("3"), "Verify", TaskStatus::Pending),
        ]
    );
}

#[test]
fn keeps_known_labels_stable_across_a_snapshot() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "fix it", 0);
    apply(
        &mut s,
        tasks(
            None,
            vec![
                item(Some("1"), "Inspect", TaskStatus::Completed),
                item(Some("2"), "Implement", TaskStatus::InProgress),
            ],
        ),
    );
    apply(
        &mut s,
        tasks(
            None,
            vec![
                item(Some("2"), "Implementing the fix", TaskStatus::Completed),
                item(Some("3"), "Verify", TaskStatus::InProgress),
            ],
        ),
    );
    assert_eq!(
        task_lists(&s)[0].items,
        [
            item(Some("2"), "Implement", TaskStatus::Completed),
            item(Some("3"), "Verify", TaskStatus::InProgress),
        ]
    );
}

#[test]
fn a_resumed_conversation_updates_this_turn_without_rewriting_past_progress() {
    let update = |items| HarnessEvent::TasksUpdated {
        key: Some("claude-tasks".into()),
        explanation: None,
        merge: false,
        authoritative: true,
        provider_session_id: Some("conversation".into()),
        items,
    };
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "start", 0);
    let pending = item(Some("1"), "Verify", TaskStatus::Pending);
    apply(&mut s, update(vec![pending.clone()]));
    let first_id = task_lists(&s)[0].id.clone();
    send(&mut s, "continue", 1);
    assert_eq!(roles(&s), ["user", "tasks", "user"]);
    let done = item(Some("1"), "Verify", TaskStatus::Completed);
    apply(&mut s, update(vec![done.clone()]));
    assert_eq!(roles(&s), ["user", "tasks", "user", "tasks"]);
    let current_id = task_lists(&s)[1].id.clone();
    assert_ne!(current_id, first_id);
    steer(&mut s, "also check lint");
    let extra = item(Some("2"), "Lint", TaskStatus::Pending);
    apply(&mut s, update(vec![done.clone(), extra.clone()]));
    let lists = task_lists(&s);
    assert_eq!(lists.len(), 2);
    assert_eq!(lists[0].id, first_id);
    assert_eq!(lists[0].items, [pending]);
    assert_eq!(lists[1].id, current_id);
    assert_eq!(lists[1].items, [done, extra]);
    apply(&mut s, update(Vec::new()));
    assert_eq!(roles(&s), ["user", "tasks", "user", "user"]);
    assert!(task_lists(&s).iter().all(|list| list.key.is_none()));
}

#[test]
fn keeps_a_keyed_task_list_from_another_conversation() {
    let keyed = |conversation: &str, text: &str, status: TaskStatus| HarnessEvent::TasksUpdated {
        key: Some("claude-tasks".into()),
        explanation: None,
        merge: false,
        authoritative: true,
        provider_session_id: Some(conversation.into()),
        items: vec![item(Some("1"), text, status)],
    };
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "first", 0);
    apply(&mut s, keyed("sess_1", "Old task", TaskStatus::Completed));
    send(&mut s, "second", 0);
    apply(&mut s, keyed("sess_2", "New task", TaskStatus::Pending));
    apply(&mut s, keyed("sess_2", "New task", TaskStatus::Completed));
    let lists: Vec<_> = task_lists(&s)
        .into_iter()
        .map(|list| {
            (
                list.key.as_deref(),
                list.provider_session_id.as_deref(),
                list.items.clone(),
            )
        })
        .collect();
    assert_eq!(
        lists,
        [
            (
                Some("claude-tasks"),
                Some("sess_1"),
                vec![item(Some("1"), "Old task", TaskStatus::Completed)]
            ),
            (
                Some("claude-tasks"),
                Some("sess_2"),
                vec![item(Some("1"), "New task", TaskStatus::Completed)]
            ),
        ]
    );
}

#[test]
fn resets_an_in_progress_task_when_the_turn_stops() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "fix it", 0);
    apply(
        &mut s,
        tasks(
            None,
            vec![
                item(None, "Inspect", TaskStatus::Completed),
                item(None, "Implement", TaskStatus::InProgress),
            ],
        ),
    );
    stop_streaming(&mut s, 0);
    let list = task_lists(&s)[0];
    assert_eq!(list.text, "[x] Inspect\n[ ] Implement");
    assert_eq!(
        list.items,
        [
            item(None, "Inspect", TaskStatus::Completed),
            item(None, "Implement", TaskStatus::Pending),
        ]
    );
}

#[test]
fn an_empty_list_removes_the_block() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "fix it", 0);
    apply(
        &mut s,
        tasks(None, vec![item(None, "Inspect", TaskStatus::Pending)]),
    );
    let changed = apply(&mut s, tasks(None, Vec::new()));
    assert_eq!(roles(&s), ["user"]);
    assert!(changed.fields && changed.ids.is_empty());
}
