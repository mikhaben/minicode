use super::*;

fn prompt(call_id: &str, text: &str) -> HarnessEvent {
    HarnessEvent::AgentPrompt {
        call_id: call_id.into(),
        prompt: text.into(),
    }
}

fn spawned() -> Session {
    let mut s = new_session(claude::ID, "/work");
    apply(
        &mut s,
        started(
            "toolu_agent",
            "Mobile unified model picker",
            Some("agent"),
            Some("in_progress"),
        ),
    );
    s
}

#[test]
fn an_agent_call_keeps_what_its_parent_asked() {
    let mut s = spawned();
    let asked = "Unify the phone's model controls into one button.\n\nKeep effort per model.";
    let changed = apply(&mut s, prompt("toolu_agent", asked));
    let call = tool(&s, "toolu_agent");
    assert_eq!(changed.ids, std::slice::from_ref(&call.id));
    assert_eq!(call.title, "Mobile unified model picker");
    let run = call.agent_run.as_ref().expect("the call's run");
    assert_eq!(run.name, "Mobile unified model picker");
    assert_eq!(run.prompt.as_deref(), Some(asked));
    let wire = serde_json::to_value(call).expect("a tool block serializes");
    assert_eq!(wire["agentRun"]["prompt"], asked);
    assert!(apply(&mut s, prompt("toolu_agent", asked)).is_empty());
}

#[test]
fn a_prompt_outlives_the_runs_updates_and_stays_on_its_own_call() {
    let mut s = spawned();
    apply(&mut s, started("toolu_read", "Read", Some("read"), None));
    apply(&mut s, prompt("toolu_agent", "Survey the rail."));
    assert!(apply(&mut s, prompt("toolu_missing", "Lost")).is_empty());
    apply(
        &mut s,
        HarnessEvent::ToolUpdated {
            call_id: "toolu_agent".into(),
            title: None,
            kind: Some("agent".into()),
            status: None,
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: Some("claude-haiku-4-5".into()),
        },
    );
    apply(
        &mut s,
        step("toolu_agent", "m1", AgentStepKind::Message, "Looking", None),
    );
    apply(
        &mut s,
        updated("toolu_agent", None, None, Some("completed")),
    );
    let run = tool(&s, "toolu_agent").agent_run.as_ref().expect("run");
    assert_eq!(run.prompt.as_deref(), Some("Survey the rail."));
    assert_eq!(run.model.as_deref(), Some("claude-haiku-4-5"));
    assert_eq!(run.steps.len(), 1);
    assert!(tool(&s, "toolu_read").agent_run.is_none());
}

#[test]
fn a_long_prompt_is_cut_at_the_tool_detail_limit_with_a_mark() {
    let mut s = spawned();
    let long = "a".repeat(MAX_TOOL_DETAIL_CHARS + 5);
    apply(&mut s, prompt("toolu_agent", &long));
    let kept = tool(&s, "toolu_agent")
        .agent_run
        .as_ref()
        .and_then(|run| run.prompt.clone())
        .expect("prompt");
    assert_eq!(kept, format!("{}\n…", "a".repeat(MAX_TOOL_DETAIL_CHARS)));
}
