use super::*;

fn claude_preview(name: &str, input: Value) -> ToolPreview {
    extract_tool_preview(
        &json!({ "title": name, "name": name, "kind": "edit", "input": input, "rawInput": input }),
        &json!({ "title": name, "name": name, "kind": "edit", "rawInput": input }),
    )
    .expect("an edit preview")
}

#[test]
fn retains_edit_and_write_previews_when_a_tool_completes() {
    for (name, input) in [
        (
            "Edit",
            json!({ "file_path": "/notes.md", "old_string": "old", "new_string": "new" }),
        ),
        (
            "Write",
            json!({ "file_path": "/notes.md", "content": "  content\n" }),
        ),
        ("Write", json!({ "file_path": "/notes.md", "content": "" })),
    ] {
        let preview = claude_preview(name, input);
        let mut s = new_session(claude::ID, "/repo");
        apply(
            &mut s,
            HarnessEvent::ToolStarted {
                call_id: "edit".into(),
                title: name.into(),
                kind: Some("edit".into()),
                status: Some("pending".into()),
                background: false,
                preview: Some(preview.clone()),
                paths: Vec::new(),
                agent_model: None,
            },
        );
        apply(&mut s, updated("edit", None, None, Some("completed")));
        assert_eq!(tool(&s, "edit").preview.as_ref(), Some(&preview), "{name}");
    }
}

#[test]
fn fills_in_a_bare_read_row_when_approval_carries_the_path() {
    let mut s = new_session(claude::ID, "/repo");
    apply(
        &mut s,
        updated("call_1", Some("Read"), Some("read"), Some("pending")),
    );
    apply(
        &mut s,
        HarnessEvent::ApprovalRequested {
            request_id: RequestId("1".into()),
            title: "Read src/App.tsx".into(),
            kind: Some("read".into()),
            call_id: Some("call_1".into()),
            preview: Some(ToolPreview {
                path: Some("src/App.tsx".into()),
                file_name: Some("App.tsx".into()),
                ..ToolPreview::new(PreviewKind::Read)
            }),
        },
    );
    let read = tool(&s, "call_1");
    assert_eq!(read.title, "Read src/App.tsx");
    assert_eq!(
        read.preview.as_ref().and_then(|p| p.path.as_deref()),
        Some("src/App.tsx")
    );
}

#[test]
fn replaces_a_bare_bash_label_with_the_command() {
    let mut s = new_session(claude::ID, "/repo");
    apply(
        &mut s,
        started("call_1", "Bash", Some("execute"), Some("pending")),
    );
    apply(
        &mut s,
        updated("call_1", Some("ls"), Some("execute"), Some("pending")),
    );
    assert_eq!(tool(&s, "call_1").title, "ls");
}

#[test]
fn keeps_a_long_shell_command_over_the_placeholder() {
    let command = format!(
        "npm run check:web 2>&1 | grep -E \"{}\"",
        "test output".repeat(28)
    );
    assert!(command.chars().count() > MAX_COMPACT_LABEL_CHARS);
    let mut s = new_session(claude::ID, "/repo");
    apply(
        &mut s,
        started("call_1", "Shell", Some("execute"), Some("pending")),
    );
    apply(
        &mut s,
        updated("call_1", Some(&command), Some("execute"), Some("pending")),
    );
    apply(&mut s, updated("call_1", None, None, Some("completed")));
    let shell = tool(&s, "call_1");
    assert_eq!(shell.title, command);
    assert_eq!(shell.status.as_deref(), Some("completed"));
}

#[test]
fn parks_a_question_on_the_session() {
    let mut s = new_session(claude::ID, "/repo");
    apply(&mut s, asked(Some("Which file?")));
    assert_eq!(
        s.pending_question,
        Some(PendingQuestion {
            request_id: RequestId("3".into()),
            title: Some("Which file?".into()),
            questions: which_file(),
            auto_resolve_at: None,
        })
    );
    assert!(s.blocks.is_empty());
}

#[test]
fn clears_the_question_when_answered() {
    let mut s = new_session(claude::ID, "/repo");
    apply(&mut s, asked(None));
    apply(
        &mut s,
        HarnessEvent::QuestionResolved {
            request_id: RequestId("3".into()),
            decision: QuestionDecision::Answered,
        },
    );
    assert_eq!(s.pending_question, None);
}

#[test]
fn drops_a_parked_question_when_the_turn_stops() {
    let mut s = new_session(claude::ID, "/repo");
    apply(&mut s, asked(None));
    stop_streaming(&mut s, 0);
    assert_eq!(s.pending_question, None);
}

#[test]
fn keeps_subagent_model_metadata_through_later_updates() {
    let mut s = new_session(codex::ID, "/tmp");
    apply(
        &mut s,
        HarnessEvent::ToolStarted {
            call_id: "spawn".into(),
            title: "Review".into(),
            kind: Some("agent".into()),
            status: None,
            background: false,
            preview: None,
            paths: Vec::new(),
            agent_model: Some("gpt-5.6-sol".into()),
        },
    );
    assert_eq!(
        tool(&s, "spawn").agent_run,
        Some(AgentRun {
            name: "Review".into(),
            model: Some("gpt-5.6-sol".into()),
            ..AgentRun::default()
        })
    );
    apply(&mut s, updated("spawn", Some("Review auth"), None, None));
    apply(
        &mut s,
        step("spawn", "s1", AgentStepKind::Message, "Checking auth", None),
    );
    apply(
        &mut s,
        HarnessEvent::ToolUpdated {
            call_id: "spawn".into(),
            title: None,
            kind: None,
            status: None,
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: Some("gpt-5.6-terra".into()),
        },
    );
    apply(&mut s, updated("spawn", None, None, Some("completed")));
    let spawn = tool(&s, "spawn");
    let run = spawn.agent_run.as_ref().expect("a run");
    assert_eq!(run.name, "Review auth");
    assert_eq!(run.model.as_deref(), Some("gpt-5.6-terra"));
    assert_eq!(
        run.steps
            .iter()
            .map(|step| step.text.as_str())
            .collect::<Vec<_>>(),
        ["Checking auth"]
    );
    assert_eq!(spawn.status.as_deref(), Some("completed"));
}

#[test]
fn an_async_subagent_is_promoted_and_terminal_statuses_stop_streaming() {
    for status in ["paused", "stopped"] {
        let mut s = new_session(pi::ID, "/tmp");
        apply(
            &mut s,
            HarnessEvent::ToolStarted {
                call_id: "spawn".into(),
                title: "Review".into(),
                kind: Some("agent".into()),
                status: Some("running".into()),
                background: false,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            },
        );
        apply(
            &mut s,
            HarnessEvent::ToolStarted {
                call_id: "spawn".into(),
                title: "Review".into(),
                kind: Some("agent".into()),
                status: Some("in_progress".into()),
                background: true,
                preview: None,
                paths: Vec::new(),
                agent_model: Some("openai-codex/gpt-6-astra".into()),
            },
        );
        assert!(tool(&s, "spawn").background);
        apply(&mut s, updated("spawn", None, None, Some(status)));
        assert!(!tool(&s, "spawn").streaming, "{status}");
        assert_eq!(crate::turns::running_subagents(&s, true), 0, "{status}");
    }
}

fn spawn() -> Session {
    let mut s = new_session(claude::ID, "/tmp");
    apply(
        &mut s,
        started(
            "agent-1",
            "Correctness review",
            Some("agent"),
            Some("in_progress"),
        ),
    );
    s
}

fn steps(session: &Session) -> &[AgentStep] {
    tool(session, "agent-1")
        .agent_run
        .as_ref()
        .map_or(&[], |run| run.steps.as_slice())
}

#[test]
fn mirrors_a_subagents_work_onto_its_call() {
    let mut s = spawn();
    apply(
        &mut s,
        HarnessEvent::AgentStep {
            call_id: "agent-1".into(),
            step_id: "t1".into(),
            kind: AgentStepKind::Tool,
            text: "Read src/App.tsx".into(),
            tool_kind: Some("read".into()),
            status: Some("in_progress".into()),
            detail: None,
            preview: None,
            agent_name: None,
            agent_type: None,
        },
    );
    apply(
        &mut s,
        step(
            "agent-1",
            "m1",
            AgentStepKind::Message,
            "Two regressions stand out.",
            None,
        ),
    );
    let run = tool(&s, "agent-1").agent_run.as_ref().expect("a run");
    assert_eq!(run.name, "Correctness review");
    assert_eq!(run.steps.len(), 2);
    assert_eq!(run.steps[0].kind, AgentStepKind::Tool);
    assert_eq!(run.steps[0].text, "Read src/App.tsx");
    assert_eq!(run.steps[0].status.as_deref(), Some("in_progress"));
    assert_eq!(run.steps[1].kind, AgentStepKind::Message);
}

#[test]
fn settles_a_step_in_place() {
    let mut s = spawn();
    apply(
        &mut s,
        step(
            "agent-1",
            "t1",
            AgentStepKind::Tool,
            "Read src/App.tsx",
            Some("in_progress"),
        ),
    );
    apply(
        &mut s,
        step("agent-1", "t1", AgentStepKind::Tool, "", Some("completed")),
    );
    let all = steps(&s);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].text, "Read src/App.tsx");
    assert_eq!(all[0].status.as_deref(), Some("completed"));
}

#[test]
fn drops_a_step_with_no_parent_call() {
    let mut s = spawn();
    let before = s.clone();
    let changed = apply(
        &mut s,
        step(
            "agent-missing",
            "t1",
            AgentStepKind::Tool,
            "Read src/App.tsx",
            None,
        ),
    );
    assert!(changed.is_empty());
    assert_shared(&before.blocks, &s.blocks);
    assert_eq!(s, before);
}

fn failed_step(detail: &str) -> HarnessEvent {
    HarnessEvent::AgentStep {
        call_id: "agent-1".into(),
        step_id: "t1".into(),
        kind: AgentStepKind::Tool,
        text: "npm test".into(),
        tool_kind: None,
        status: Some("failed".into()),
        detail: Some(detail.into()),
        preview: None,
        agent_name: None,
        agent_type: None,
    }
}

#[test]
fn caps_a_failed_steps_error_output() {
    let mut s = spawn();
    apply(&mut s, failed_step(&"boom ".repeat(4_000)));
    let detail = steps(&s)[0].detail.clone().unwrap_or_default();
    assert!(detail.chars().count() <= MAX_TOOL_DETAIL_CHARS + 2);
    assert!(detail.ends_with('…'));
}

#[test]
fn drops_a_blank_error_output() {
    let mut s = spawn();
    apply(&mut s, failed_step("   "));
    assert_eq!(steps(&s)[0].detail, None);
}

#[test]
fn keeps_the_parent_tool_blocks_own_identity() {
    let mut s = spawn();
    apply(
        &mut s,
        step(
            "agent-1",
            "t1",
            AgentStepKind::Tool,
            "Read src/App.tsx",
            None,
        ),
    );
    apply(
        &mut s,
        HarnessEvent::ToolUpdated {
            call_id: "agent-1".into(),
            title: Some("Correctness review".into()),
            kind: Some("agent".into()),
            status: Some("completed".into()),
            detail: Some("No regressions found.".into()),
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        },
    );
    assert_eq!(tool(&s, "agent-1").status.as_deref(), Some("completed"));
    assert_eq!(steps(&s).len(), 1);
}

#[test]
fn keeps_the_latest_steps_of_a_long_run() {
    let mut s = spawn();
    for index in 0..MAX_AGENT_STEPS + 5 {
        apply(
            &mut s,
            step(
                "agent-1",
                &format!("t{index}"),
                AgentStepKind::Tool,
                "ls",
                None,
            ),
        );
    }
    let all = steps(&s);
    assert_eq!(all.len(), MAX_AGENT_STEPS);
    assert_eq!(all[0].id, "t5");
    assert_eq!(
        all[MAX_AGENT_STEPS - 1].id,
        format!("t{}", MAX_AGENT_STEPS + 4)
    );
}
