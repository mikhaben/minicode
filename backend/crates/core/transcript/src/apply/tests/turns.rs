use super::*;

#[test]
fn tracks_background_work_past_the_end_of_the_turn() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "hi", 0);
    let changed = apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: vec!["npm test".into()],
            agents: 0,
        },
    );
    assert_eq!(s.background_tasks, ["npm test"]);
    assert!(changed.fields && changed.ids.is_empty());
    apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        },
    );
    assert!(s.background_tasks.is_empty());
    apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: vec!["npm run dev".into()],
            agents: 0,
        },
    );
    stop_streaming(&mut s, 0);
    assert_eq!(s.background_tasks, ["npm run dev"]);
    apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: vec!["Review the change".into(), "npm run dev".into()],
            agents: 1,
        },
    );
    assert_eq!(s.background_agents, 1);
    apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: vec!["Review the change".into()],
            agents: 3,
        },
    );
    assert_eq!(s.background_agents, 1);
    apply(
        &mut s,
        HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        },
    );
    assert_eq!(s.background_agents, 0);
}

#[test]
fn keeps_one_updating_retry_line_and_clears_it() {
    let mut s = new_session(codex::ID, "/tmp");
    send(&mut s, "hi", 0);
    let retry = |text: Option<&str>| HarnessEvent::RetryUpdated {
        text: text.map(Into::into),
    };
    apply(&mut s, retry(Some("Reconnecting... 1/5")));
    apply(&mut s, retry(Some("Reconnecting... 2/5")));
    assert_eq!(s.provider_retry.as_deref(), Some("Reconnecting... 2/5"));
    assert_eq!(s.blocks.len(), 1);
    apply(&mut s, retry(None));
    assert_eq!(s.provider_retry, None);
    apply(&mut s, retry(Some("Reconnecting... 1/5")));
    stop_streaming(&mut s, 0);
    assert_eq!(s.provider_retry, None);
}

#[test]
fn stamps_how_long_the_agent_worked_when_the_turn_ends() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "hi", 1_000);
    assert!(s.busy);
    assert_eq!(user_at(&s, 0).started_at, Some(1_000));
    assert_eq!(user_at(&s, 0).duration_ms, None);
    stop_streaming(&mut s, 26_000);
    assert!(!s.busy);
    assert_eq!(user_at(&s, 0).duration_ms, Some(25_000));
}

#[test]
fn does_not_overwrite_a_duration_already_recorded() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "hi", 1_000);
    stop_streaming(&mut s, 5_000);
    let changed = stop_streaming(&mut s, 90_000);
    assert_eq!(user_at(&s, 0).duration_ms, Some(4_000));
    assert!(changed.is_empty());
}

#[test]
fn records_duration_when_the_turn_errors() {
    let mut s = new_session(pi::ID, "/tmp");
    send(&mut s, "hi", 1_000);
    apply(&mut s, fatal("boom"));
    assert!(!s.busy);
    assert_eq!(user_at(&s, 0).duration_ms, None);
    stop_streaming(&mut s, 8_000);
    assert_eq!(user_at(&s, 0).duration_ms, Some(7_000));
}

#[test]
fn marks_orphaned_subagent_work_failed_when_the_provider_dies() {
    let mut s = new_session(codex::ID, "/tmp");
    send(&mut s, "delegate it", 0);
    apply(
        &mut s,
        started(
            "agent-1",
            "Inspect auth",
            Some("agent"),
            Some("in_progress"),
        ),
    );
    apply(&mut s, fatal("Codex app-server exited"));
    assert!(!s.busy);
    let agent = tool(&s, "agent-1");
    assert!(!agent.streaming);
    assert_eq!(agent.kind.as_deref(), Some("agent"));
    assert_eq!(agent.status.as_deref(), Some("failed"));
    let notice = system_at(&s, s.blocks.len() - 1);
    assert_eq!(notice.text, "Codex app-server exited");
    assert_eq!(notice.notice, Some(NoticeKind::Error));
}

#[test]
fn a_continuing_error_adds_its_line_and_stops_nothing() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "hi", 1_000);
    apply(&mut s, delta("Work"));
    apply(
        &mut s,
        HarnessEvent::Error {
            message: "A new conversation started.".into(),
            continues: true,
            auth_required: false,
            unavailable: None,
        },
    );
    apply(&mut s, delta("ing"));
    assert!(s.busy);
    assert_eq!(texts(&s), ["hi", "Working", "A new conversation started."]);
    assert_eq!(streams(&s), [false, true, false]);
    assert_eq!(user_at(&s, 0).duration_ms, None);
    assert!(!system_at(&s, 2).auth_required);
}

#[test]
fn an_error_that_asks_for_sign_in_marks_its_line() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "hi", 1_000);
    apply(
        &mut s,
        HarnessEvent::Error {
            message: "Not logged in. Run `claude login`.".into(),
            continues: false,
            auth_required: true,
            unavailable: None,
        },
    );
    apply(&mut s, fatal("Claude Code exited (code 1)"));
    let asks = system_at(&s, 1);
    assert_eq!(asks.notice, Some(NoticeKind::Error));
    assert!(asks.auth_required);
    assert!(!system_at(&s, 2).auth_required);
}

fn waiting_for_approval() -> Session {
    let mut s = new_session(codex::ID, "/tmp");
    send(&mut s, "check it", 0);
    apply(
        &mut s,
        started("shell-1", "Run npm test", Some("execute"), Some("pending")),
    );
    apply(
        &mut s,
        approval("7", Some("shell-1"), "Run npm test", Some("execute")),
    );
    s
}

fn cancelled_request() -> Option<ToolApproval> {
    Some(ToolApproval {
        request_id: RequestId("7".into()),
        decided: Some(ApprovalDecision::Cancelled),
    })
}

#[test]
fn cancels_an_unresolved_request_when_its_turn_stops() {
    let mut s = waiting_for_approval();
    stop_streaming(&mut s, 0);
    assert!(!s.busy);
    let shell = tool(&s, "shell-1");
    assert!(!shell.streaming);
    assert_eq!(shell.status.as_deref(), Some("cancelled"));
    assert_eq!(shell.approval, cancelled_request());
}

#[test]
fn cancels_a_stale_request_before_a_later_turn() {
    let mut s = waiting_for_approval();
    s.busy = false;
    stop_streaming(&mut s, 0);
    assert_eq!(tool(&s, "shell-1").approval, cancelled_request());
    assert!(!has_pending_approval(&s.blocks));
    send(&mut s, "continue", 0);
    assert_eq!(text(last(&s)), "continue");
}

#[test]
fn a_waiting_request_row_goes_when_its_turn_ends() {
    let mut s = new_session(claude::ID, "/tmp");
    s.blocks.push(Arc::new(Block::Approval(ApprovalBlock {
        id: "ask".into(),
        text: "Allow the hook?".into(),
        request_id: RequestId("9".into()),
        decided: None,
    })));
    let changed = stop_streaming(&mut s, 0);
    assert!(s.blocks.is_empty());
    assert!(changed.fields && !changed.is_empty());
}

#[test]
fn tracks_the_newest_context_level() {
    let mut s = new_session(claude::ID, "/repo");
    apply(
        &mut s,
        HarnessEvent::Context {
            used: Some(30_000),
            window: Some(200_000),
        },
    );
    apply(
        &mut s,
        HarnessEvent::Context {
            used: Some(55_000),
            window: None,
        },
    );
    assert_eq!(
        s.context,
        Some(ContextUsage {
            used: 55_000,
            window: Some(200_000)
        })
    );
}

#[test]
fn keeps_the_context_level_when_only_a_window_arrives() {
    let mut s = new_session(claude::ID, "/repo");
    apply(
        &mut s,
        HarnessEvent::Context {
            used: Some(12_000),
            window: None,
        },
    );
    apply(
        &mut s,
        HarnessEvent::Context {
            used: None,
            window: Some(400_000),
        },
    );
    assert_eq!(
        s.context,
        Some(ContextUsage {
            used: 12_000,
            window: Some(400_000)
        })
    );
}

#[test]
fn an_unknown_context_level_clears_the_reading() {
    let mut s = new_session(codex::ID, "/repo");
    apply(
        &mut s,
        HarnessEvent::Context {
            used: Some(190_000),
            window: Some(200_000),
        },
    );
    let changed = apply(&mut s, HarnessEvent::ContextUnknown);
    assert_eq!(s.context, None);
    assert!(changed.fields && changed.ids.is_empty());
}

#[test]
fn a_context_reading_leaves_blocks_alone() {
    let mut s = new_session(codex::ID, "/repo");
    let changed = apply(
        &mut s,
        HarnessEvent::Context {
            used: Some(1_000),
            window: Some(200_000),
        },
    );
    assert!(s.blocks.is_empty());
    assert!(changed.fields && changed.ids.is_empty());
}

#[test]
fn a_steer_leaves_the_turn_on_its_prompt() {
    let mut s = new_session(opencode::ID, "/repo");
    send(&mut s, "Write the numbers from 1 to 80", 0);
    apply(
        &mut s,
        tasks(None, vec![item(Some("1"), "Count", TaskStatus::InProgress)]),
    );
    steer(
        &mut s,
        "Also add the word banana on its own line at the very end.",
    );
    apply(
        &mut s,
        HarnessEvent::TurnStarted {
            provider_turn_id: "msg_141821edb".into(),
        },
    );
    let metrics = TurnMetrics {
        input_tokens: Some(1_687),
        output_tokens: Some(509),
        cache_read_tokens: Some(30_080),
        cache_write_tokens: Some(0),
        cache_hit_percent: Some(94.689_457_613_246_45),
    };
    apply(&mut s, HarnessEvent::TurnMetrics(metrics.clone()));
    apply(
        &mut s,
        tasks(None, vec![item(Some("1"), "Count", TaskStatus::Completed)]),
    );
    let prompt = user_at(&s, 0);
    assert_eq!(prompt.turn_metrics, Some(metrics));
    assert_eq!(prompt.provider_turn_id.as_deref(), Some("msg_141821edb"));
    let steered = user_at(&s, 2);
    assert_eq!(
        (
            steered.turn_metrics.as_ref(),
            steered.provider_turn_id.as_ref()
        ),
        (None, None)
    );
    assert_eq!(task_lists(&s).len(), 1);
}

#[test]
fn attaches_metrics_to_the_latest_user_turn() {
    let mut s = new_session(claude::ID, "/repo");
    send(&mut s, "Explain this", 0);
    let metrics = TurnMetrics {
        input_tokens: Some(1_000),
        output_tokens: Some(250),
        cache_read_tokens: Some(800),
        cache_write_tokens: None,
        cache_hit_percent: Some(44.4),
    };
    apply(&mut s, HarnessEvent::TurnMetrics(metrics.clone()));
    assert_eq!(user_at(&s, 0).turn_metrics, Some(metrics));
}
