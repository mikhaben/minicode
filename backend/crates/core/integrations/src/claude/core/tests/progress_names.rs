use super::*;

fn agent_rows(fx: &Effects, call: &str) -> Vec<(String, Option<String>)> {
    fx.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, title, .. })
                if call_id == call =>
            {
                Some((title.clone(), None))
            }
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                title: Some(title),
                detail,
                ..
            }) if call_id == call => Some((title.clone(), detail.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_subagents_progress_keeps_its_name_and_shows_what_it_does_as_detail() {
    let mut core = running("sess_1");
    let fx = feed(
        &mut core,
        &[
            json!({"type":"system","subtype":"task_started","task_id":"lane-b",
                "task_type":"local_agent","tool_use_id":"toolu_lane","is_backgrounded":true,
                "description":"Lane B mobile rail projects"}),
            json!({"type":"system","subtype":"task_progress","task_id":"lane-b",
                "tool_use_id":"toolu_lane","last_tool_name":"Edit",
                "description":"Editing ~/.minicode/worktrees/lane-b/rail.rs"}),
        ],
    );
    let rows = agent_rows(&fx, "toolu_lane");
    assert!(
        !rows.is_empty(),
        "the subagent's row is drawn: {:?}",
        fx.signals
    );
    assert!(
        rows.iter()
            .all(|(title, _)| title == "Lane B mobile rail projects"),
        "the row keeps the subagent's name: {rows:?}"
    );
    assert_eq!(
        rows.last()
            .and_then(|(_, detail)| detail.clone())
            .as_deref(),
        Some("Editing ~/.minicode/worktrees/lane-b/rail.rs"),
        "what it does now is the row's detail"
    );
}
