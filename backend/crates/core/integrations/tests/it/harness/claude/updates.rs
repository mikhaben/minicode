use super::*;
use minicode_protocol::accounts::LimitWindowKind;

#[tokio::test]
async fn a_spent_usage_limit_is_reported() {
    let recorded = run_turn("17-usage-limit", Start::Fresh, Action::Watch)
        .await
        .recorded;
    let signals = &recorded.signals;
    let limited = event(HarnessEvent::UsageLimited {
        resets_at: Some(1_800_000_000_000),
        window: Some(LimitWindowKind::Session),
    });
    assert_eq!(count(signals, |s| *s == limited), 1, "{signals:#?}");
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn a_tool_input_streams_into_updates() {
    let recorded = run_turn("18-tool-input-stream", Start::Fresh, Action::Watch)
        .await
        .recorded;
    type Row<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);
    let tool_signals: Vec<Row<'_>> = recorded
        .signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolStarted {
                call_id,
                title,
                status,
                ..
            }) if call_id == "toolu_shell" => {
                Some(("started", Some(title.as_str()), status.as_deref(), None))
            }
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                title,
                status,
                detail,
                ..
            }) if call_id == "toolu_shell" => Some((
                "updated",
                title.as_deref(),
                status.as_deref(),
                detail.as_deref(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        tool_signals,
        [
            ("started", Some("Shell"), Some("pending"), None),
            (
                "updated",
                Some("git status --short"),
                Some("pending"),
                Some("Bash: git status --short")
            ),
            ("updated", Some("git status --short"), Some("pending"), None),
            (
                "updated",
                Some("git status --short"),
                Some("in_progress"),
                None
            ),
            (
                "updated",
                Some("git status --short"),
                Some("completed"),
                Some("clean")
            ),
        ]
    );
}

#[tokio::test]
async fn subagent_work_becomes_steps() {
    let recorded = run_turn("19-subagent", Start::Fresh, Action::Watch)
        .await
        .recorded;
    let signals = &recorded.signals;
    let steps: Vec<(&str, AgentStepKind, &str, Option<&str>)> = signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::AgentStep {
                call_id,
                step_id,
                kind,
                text,
                status,
                ..
            }) => {
                assert_eq!(call_id, "toolu_agent");
                Some((step_id.as_str(), *kind, text.as_str(), status.as_deref()))
            }
            _ => None,
        })
        .collect();
    let read_title = "Read /repo/src/App.tsx";
    assert_eq!(
        steps,
        [
            (
                "msg_sub_1:thinking",
                AgentStepKind::Reasoning,
                "Start with the reducer.",
                None
            ),
            (
                "msg_sub_1:text",
                AgentStepKind::Message,
                "I will grep for tokens",
                None
            ),
            (
                "toolu_sub_read",
                AgentStepKind::Tool,
                read_title,
                Some("in_progress")
            ),
            ("toolu_sub_read", AgentStepKind::Tool, "", Some("completed")),
            (
                "toolu_agent:report",
                AgentStepKind::Message,
                "Review done: no issues.",
                None
            ),
        ]
    );
    position(
        signals,
        &event(HarnessEvent::ToolUpdated {
            call_id: "toolu_agent".into(),
            title: None,
            kind: Some("agent".into()),
            status: None,
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: Some("claude-haiku-4-5".into()),
        }),
    );
    let leaked = |text: &str| {
        signals.iter().any(|s| match s {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text: t }) => t.contains(text),
            _ => false,
        })
    };
    assert!(
        !leaked("grep for tokens") && !leaked("subagent streaming"),
        "{signals:#?}"
    );
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::Context {
                used: Some(50_000),
                ..
            })
        )),
        0
    );
    position_of(signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, title, kind: Some(kind), status: Some(status), .. })
                if call_id == "toolu_agent" && title == "Correctness review" && kind == "agent" && status == "in_progress"
        )
    });
    assert_eq!(
        last_update(signals, "toolu_agent"),
        ("completed", Some("Review done: no issues."), None)
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn usage_and_context_are_reported() {
    let recorded = run_turn("20-usage-context", Start::Fresh, Action::Watch)
        .await
        .recorded;
    let usage: Vec<&HarnessSignal> = recorded
        .signals
        .iter()
        .filter(|s| {
            matches!(
                s,
                HarnessSignal::Event(HarnessEvent::Context { .. } | HarnessEvent::TurnMetrics(_))
            )
        })
        .collect();
    assert_eq!(
        usage,
        [
            &event(HarnessEvent::Context {
                used: Some(3000),
                window: Some(500_000),
            }),
            &event(HarnessEvent::Context {
                used: Some(5520),
                window: None,
            }),
            &event(HarnessEvent::Context {
                used: Some(5520),
                window: None,
            }),
            &event(HarnessEvent::TurnMetrics(TurnMetrics {
                input_tokens: Some(1000),
                output_tokens: Some(20),
                cache_read_tokens: Some(4000),
                cache_write_tokens: Some(500),
                cache_hit_percent: Some(4000.0 / 5500.0 * 100.0),
            })),
            &event(HarnessEvent::Context {
                used: Some(5600),
                window: Some(500_000),
            }),
        ]
    );
}

#[tokio::test]
async fn background_work_is_reported_until_it_ends() {
    let recorded = run_turn("24-background-work", Start::Fresh, Action::Watch)
        .await
        .recorded;
    let signals = &recorded.signals;
    let waiting = position(
        signals,
        &event(HarnessEvent::BackgroundUpdated {
            tasks: vec!["Build the app".into()],
            agents: 0,
        }),
    );
    let done = position(
        signals,
        &event(HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        }),
    );
    let reply = position(signals, &delta("The build passed."));
    let end = position(signals, &completed_turn());
    assert!(
        waiting < done && done < reply && reply < end,
        "{signals:#?}"
    );
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::BackgroundUpdated { .. })
        )),
        2
    );
}

#[tokio::test]
async fn exit_plan_mode_is_an_ordinary_tool() {
    let recorded =
        run(Setup::turn("36-exit-plan-mode-allowed", Action::Watch).config(full_access()))
            .await
            .recorded;
    let signals = &recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
        )),
        0,
        "{signals:#?}"
    );
    let (status, _, _) = last_update(signals, "toolu_exit");
    assert_eq!(status, "completed", "{signals:#?}");
}

#[tokio::test]
async fn a_todo_write_is_also_a_task_list() {
    let signals = run_turn("28-todo-task-list", Start::Fresh, Action::Watch)
        .await
        .recorded
        .signals;
    let lists: Vec<(usize, &HarnessSignal)> = signals
        .iter()
        .enumerate()
        .filter(|(_, signal)| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::TasksUpdated { .. })
            )
        })
        .collect();
    let item = |text: &str, status| TaskItem {
        id: None,
        text: text.into(),
        status,
    };
    let [(at, list)] = lists[..] else {
        panic!("expected one TasksUpdated in {signals:#?}");
    };
    assert_eq!(
        list,
        &event(HarnessEvent::TasksUpdated {
            key: None,
            explanation: None,
            merge: false,
            authoritative: false,
            provider_session_id: None,
            items: vec![
                item("Read the code", TaskStatus::Completed),
                item("Write the fix", TaskStatus::InProgress),
                item("Running the tests", TaskStatus::Pending),
            ],
        })
    );
    let row = position_of(&signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, kind: Some(kind), .. })
                if call_id == "toolu_todo" && kind == "tasks"
        )
    });
    assert!(row < at, "{signals:#?}");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
}
