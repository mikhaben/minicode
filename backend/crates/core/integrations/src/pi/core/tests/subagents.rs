use super::*;

#[test]
pub(super) fn idle_compaction_skips_async_subagents_without_lifecycle_receipts() {
    let (mut core, _) = running();
    feed(
        &mut core,
        &[
            json!({"type":"tool_execution_start","toolCallId":"unreported","toolName":"subagent","args":{"task":"Remote work","async":true}}),
            json!({"type":"tool_execution_end","toolCallId":"unreported","toolName":"subagent","result":{"content":[],"details":{"results":[]}},"isError":false}),
        ],
    );
    core.turn = None;
    assert!(!core.idle_compaction_ready());
}

#[test]
pub(super) fn an_async_subagent_follows_launch_and_completion_notifications() {
    let (mut core, _) = running();
    feed(
        &mut core,
        &[
            json!({"type": "tool_execution_start", "toolCallId": "spawn", "toolName": "subagent",
                    "args": {"agent": "reviewer", "task": "Review the timeout fix", "async": true,
                             "model": "openai-codex/gpt-6-astra"}}),
            json!({"type": "tool_execution_end", "toolCallId": "spawn", "toolName": "subagent",
                    "result": {"content": [{"type": "text", "text": "Detached"}], "details": {
                        "mode": "single", "asyncId": "run-1", "runId": "run-1", "results": []}},
                    "isError": false}),
        ],
    );
    let launched = events(core.take_outbox());
    assert!(
        launched.iter().any(|event| matches!(event,
            HarnessEvent::ToolStarted { call_id, title, kind: Some(kind),
                status: Some(status), background: true, agent_model: Some(model), .. }
            if call_id == "spawn" && title == "Review the timeout fix" && kind == "agent"
                && status == "in_progress" && model == "openai-codex/gpt-6-astra"
        )),
        "{launched:?}"
    );
    assert!(
        launched.iter().any(|event| matches!(event,
            HarnessEvent::BackgroundUpdated { tasks, .. } if tasks == &["Review the timeout fix"]
        )),
        "{launched:?}"
    );

    core.turn = None;
    assert!(
        !core.idle_compaction_ready(),
        "an async launch is still executing after its parent turn"
    );
    feed(
        &mut core,
        &[
            json!({"type": "message_start", "message": {"role": "custom",
                "customType": "subagent-notify", "content": "reviewer completed",
                "display": false, "details": {"runs": [{"agent": "reviewer",
                    "runId": "run-1", "status": "completed"}]}}}),
            json!({"type": "message_end", "message": {"role": "custom",
                "customType": "subagent-notify", "content": "reviewer completed",
                "display": false, "details": {"runs": [{"agent": "reviewer",
                    "runId": "run-1", "status": "completed"}]}}}),
        ],
    );
    assert!(
        core.idle_compaction_ready(),
        "the supported terminal receipt proves quiescence"
    );
    let completed = events(core.take_outbox());
    assert!(
        completed.iter().any(|event| matches!(event,
            HarnessEvent::ToolUpdated { call_id, status: Some(status), .. }
            if call_id == "spawn" && status == "completed"
        )),
        "{completed:?}"
    );
    assert!(
        completed.iter().any(|event| matches!(event,
            HarnessEvent::BackgroundUpdated { tasks, .. } if tasks.is_empty()
        )),
        "{completed:?}"
    );
    assert_eq!(
        completed
            .iter()
            .filter(|event| matches!(event, HarnessEvent::ToolUpdated { .. }))
            .count(),
        1,
        "{completed:?}"
    );
}

#[test]
pub(super) fn an_idle_stop_waits_for_the_terminal_background_notification() {
    let (mut core, _) = running();
    feed(
        &mut core,
        &[
            json!({"type": "tool_execution_start", "toolCallId": "spawn", "toolName": "subagent",
                    "args": {"agent": "worker", "task": "Fix the parser", "async": true}}),
            json!({"type": "tool_execution_end", "toolCallId": "spawn", "toolName": "subagent",
                    "result": {"content": [], "details": {"mode": "single", "runId": "run-1",
                        "results": []}}, "isError": false}),
        ],
    );
    core.take_outbox();
    core.turn = None;

    let ids = core.background_stop_ids();
    assert_eq!(ids, ["run-1"]);
    assert!(core.suppress_wake);
    feed(
        &mut core,
        &[
            json!({"type": "message_start", "message": {"role": "custom",
                "customType": "subagent-notify", "content": "worker stopped",
                "display": true, "details": {"runs": [{"agent": "worker",
                    "runId": "run-1", "status": "stopped"}]}}}),
        ],
    );
    let stopped = events(core.take_outbox());
    assert!(
        stopped.iter().any(|event| matches!(event,
            HarnessEvent::ToolUpdated { call_id, status: Some(status), .. }
            if call_id == "spawn" && status == "stopped"
        )),
        "{stopped:?}"
    );
    assert!(
        stopped.iter().any(|event| matches!(event,
            HarnessEvent::BackgroundUpdated { tasks, .. } if tasks.is_empty()
        )),
        "{stopped:?}"
    );
}

pub(super) fn natives(signals: Vec<HarnessSignal>) -> Vec<NativeAgentObservation> {
    signals
        .into_iter()
        .filter_map(|signal| match signal {
            HarnessSignal::NativeAgent(observation) => Some(observation),
            _ => None,
        })
        .collect()
}

#[test]
pub(super) fn a_background_run_is_a_native_record_with_a_stop_of_its_own() {
    let (mut core, _) = running();
    feed(
        &mut core,
        &[
            json!({"type": "tool_execution_start", "toolCallId": "spawn", "toolName": "subagent",
                    "args": {"agent": "worker", "task": "Fix the parser", "async": true}}),
            json!({"type": "tool_execution_end", "toolCallId": "spawn", "toolName": "subagent",
                    "result": {"content": [], "details": {"mode": "single", "runId": "run-1",
                        "results": []}}, "isError": false}),
            json!({"type": "tool_execution_start", "toolCallId": "batch", "toolName": "subagent",
                    "args": {"tasks": [{"agent": "a", "task": "One"}, {"agent": "b", "task": "Two"}],
                        "async": true}}),
            json!({"type": "tool_execution_end", "toolCallId": "batch", "toolName": "subagent",
                    "result": {"content": [], "details": {"mode": "parallel", "runId": "run-2",
                        "results": []}}, "isError": false}),
        ],
    );
    let launched = natives(core.take_outbox());
    let shown: Vec<_> = launched
        .iter()
        .map(|observation| {
            (
                observation.key.as_str(),
                observation.call_id.as_deref(),
                observation.profile,
                observation
                    .execution
                    .as_ref()
                    .map(|run| (run.key.as_str(), run.state)),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                "run-1",
                Some("spawn"),
                NativeControlProfile::StopOnly,
                Some(("run-1", NativeExecutionState::Running))
            ),
            (
                "run-2",
                Some("batch"),
                NativeControlProfile::ReadOnly,
                Some(("run-2", NativeExecutionState::Running))
            ),
        ]
    );
    assert_eq!(launched[0].name.as_deref(), Some("Fix the parser"));
    let refused = |result: Result<(), (NativeRefusal, &str)>| result.map_err(|(reason, _)| reason);
    assert_eq!(
        refused(core.native_stop("run-1", "run-1")),
        Err(NativeRefusal::Unsupported)
    );
    core.turn = None;
    assert_eq!(
        refused(core.native_stop("run-1", "run-0")),
        Err(NativeRefusal::Stale)
    );
    assert_eq!(
        refused(core.native_stop("run-9", "run-9")),
        Err(NativeRefusal::Unavailable)
    );
    assert_eq!(
        refused(core.native_stop("run-2", "run-2")),
        Err(NativeRefusal::Unsupported)
    );
    assert_eq!(refused(core.native_stop("run-1", "run-1")), Ok(()));
    feed(
        &mut core,
        &[
            json!({"type": "message_start", "message": {"role": "custom",
                "customType": "subagent-notify", "content": "worker stopped",
                "display": true, "details": {"runs": [{"agent": "worker",
                    "runId": "run-1", "status": "stopped"}]}}}),
        ],
    );
    let [stopped] = natives(core.take_outbox())
        .try_into()
        .expect("one record ends");
    assert_eq!(
        (stopped.key.as_str(), stopped.execution.map(|run| run.state)),
        ("run-1", Some(NativeExecutionState::Stopped))
    );
    assert_eq!(
        refused(core.native_stop("run-1", "run-1")),
        Err(NativeRefusal::Unavailable)
    );
}
