use super::*;

pub(super) fn spawn(prompt: &str) -> Value {
    json!({"threadId": THREAD, "item": {"id": "collab_1", "type": "collabAgentToolCall",
            "tool": "spawnAgent", "status": "inProgress", "prompt": prompt,
            "agentsStates": {"thr_child": {"status": "running"}}}})
}

pub(super) fn agent_rows(events: &[HarnessEvent]) -> Vec<(&str, Option<&str>)> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ToolStarted {
                call_id,
                kind,
                status,
                ..
            }
            | HarnessEvent::ToolUpdated {
                call_id,
                kind,
                status,
                ..
            } if kind.as_deref() == Some("agent") => Some((call_id.as_str(), status.as_deref())),
            _ => None,
        })
        .collect()
}

#[test]
pub(super) fn one_row_per_agent_but_a_failed_duplicate_shows() {
    let mut core = running();
    let mut seen = notify(&mut core, "item/started", spawn("Correctness review"));
    seen.extend(notify(
            &mut core,
            "item/completed",
            json!({"threadId": THREAD, "item": {"id": "sa_1", "type": "subAgentActivity",
                "kind": "started", "agentPath": "/root/explore-auth", "agentThreadId": "thr_child"}}),
        ));
    assert_eq!(agent_rows(&seen), [("collab_1", Some("in_progress"))]);
    let failed = notify(
        &mut core,
        "item/completed",
        json!({"threadId": THREAD, "item": {"id": "sa_2", "type": "subAgentActivity",
                "kind": "interrupted", "agentThreadId": "thr_child"}}),
    );
    assert_eq!(agent_rows(&failed), [("sa_2", Some("failed"))]);
}

#[test]
pub(super) fn a_childs_opening_moves_wait_for_its_row() {
    let mut core = running();
    let mut seen = notify(
        &mut core,
        "thread/started",
        json!({"thread": {"id": "thr_child", "model": "gpt-5.6-sol"}}),
    );
    seen.extend(notify(
        &mut core,
        "item/started",
        json!({"threadId": "thr_child", "item": {"id": "child_cmd",
                "type": "commandExecution", "command": "git diff", "status": "inProgress"}}),
    ));
    assert!(seen.is_empty(), "{seen:?}");
    let seen = notify(
        &mut core,
        "item/completed",
        json!({"threadId": THREAD, "item": {"id": "sa_1", "type": "subAgentActivity",
                "kind": "started", "agentPath": "/root/explore-auth", "agentThreadId": "thr_child"}}),
    );
    assert!(
        matches!(&seen[0], HarnessEvent::ToolStarted { call_id, title, .. }
                if call_id == "sa_1" && title == "Explore Auth subagent"),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(
            |event| matches!(event, HarnessEvent::ToolUpdated { call_id, agent_model, .. }
                if call_id == "sa_1" && agent_model.as_deref() == Some("gpt-5.6-sol"))
        ),
        "{seen:?}"
    );
    let steps: Vec<(&str, &str)> = seen
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::AgentStep { call_id, text, .. } => {
                Some((call_id.as_str(), text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(steps, [("sa_1", "git diff")]);
}

#[test]
pub(super) fn the_turn_end_settles_agent_rows_still_running() {
    let mut core = running();
    notify(&mut core, "item/started", spawn("Correctness review"));
    let ended = notify(&mut core, "turn/completed", turn_completed("turn_1"));
    assert!(
        ended.contains(&HarnessEvent::ToolUpdated {
            call_id: "collab_1".into(),
            title: Some("Correctness review".into()),
            kind: Some("agent".into()),
            status: Some("completed".into()),
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        }),
        "{ended:?}"
    );
}

#[test]
pub(super) fn a_child_that_starts_after_the_stop_is_interrupted() {
    let mut core = running();
    let interrupt = core.cancel(Instant::now()).expect("a running turn");
    assert_eq!(
        interrupt.root,
        Some((1, THREAD.to_owned(), "turn_1".to_owned()))
    );
    let mut fx = Effects::default();
    core.notification(
        "thread/started",
        json!({"thread": {"id": "late-child", "parentThreadId": THREAD}}),
        &mut fx,
    );
    core.notification(
        "turn/started",
        json!({"threadId": "late-child", "turn": {"id": "late-turn"}}),
        &mut fx,
    );
    assert_eq!(
        fx.interrupts,
        [("late-child".to_owned(), "late-turn".to_owned())]
    );
    let (native, other): (Vec<_>, Vec<_>) = signals(fx)
        .into_iter()
        .partition(|signal| matches!(signal, HarnessSignal::NativeAgent(_)));
    assert_eq!(
        other,
        [HarnessSignal::ExecutionState {
            running: vec!["late-child".into()],
            agents: vec!["late-child".into()],
            known: true
        }]
    );
    assert!(native.iter().any(|signal| matches!(signal,
            HarnessSignal::NativeAgent(obs) if obs.key == "late-child")));
}
