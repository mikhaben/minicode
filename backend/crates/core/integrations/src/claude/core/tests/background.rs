use super::*;

#[test]
pub(super) fn a_background_subagent_ends_the_turn_at_its_result_and_wakes_it_with_its_report() {
    let mut core = running(SID);
    let agent = "toolu_01Eip6Pf5yeTsbJV56gw2Rp6";
    let sub = |content: Value, kind: &str| {
        json!({"type":kind,"session_id":SID,"parent_tool_use_id":agent,
            "agent_id":"ac635b3e353bfead6","message":{"model":"claude-haiku-5-5",
            "id":format!("msg_{kind}_{}", content[0]["type"].as_str().unwrap_or("x")),
            "role":kind,"content":content}})
    };
    let turn = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_011Cg4km9hy1YUhgNkJiRzN5",
                "role":"assistant","content":[{"type":"tool_use","id":agent,"name":"Agent",
                "input":{"description":"Background sleep subagent",
                "prompt":"Run the Bash command sleep 10, then reply with the words bg sub ok.",
                "subagent_type":"general-purpose","run_in_background":true}}]}}),
            json!({"type":"system","subtype":"background_tasks_changed","session_id":SID,
                "tasks":[{"task_id":"ac635b3e353bfead6","task_type":"local_agent",
                "subagent_type":"general-purpose","description":"Background sleep subagent"}]}),
            json!({"type":"system","subtype":"task_started","session_id":SID,
                "task_id":"ac635b3e353bfead6","tool_use_id":agent,
                "description":"Background sleep subagent","subagent_type":"general-purpose",
                "is_backgrounded":true,"task_type":"local_agent"}),
            json!({"type":"user","session_id":SID,"parent_tool_use_id":null,"message":{"role":"user",
                "content":[{"tool_use_id":agent,"type":"tool_result","content":[{"type":"text",
                "text":"Async agent launched successfully."}]}]}}),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_011Cg4kmFN37hggaBNc1rN9k",
                "role":"assistant","content":[{"type":"text","text":"launched"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"launched",
                "stop_reason":"end_turn","terminal_reason":"completed","session_id":SID}),
        ],
    );
    let settled_at = turn
        .signals
        .iter()
        .position(|signal| {
            *signal
                == HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Completed,
                }
        })
        .unwrap_or_else(|| panic!("the turn settles at its result: {:?}", turn.signals));
    assert!(
        turn.signals[..settled_at].contains(&event(HarnessEvent::BackgroundUpdated {
            tasks: vec!["Background sleep subagent".into()],
            agents: 1,
        })),
        "{:?}",
        turn.signals
    );
    let work = feed(
        &mut core,
        &[
            sub(
                json!([{"type":"tool_use","id":"toolu_01BXE4rTdPfNZSAiJBhhdW4C","name":"Bash",
                    "input":{"command":"sleep 10","description":"Sleep for 10 seconds"}}]),
                "assistant",
            ),
            json!({"type":"system","subtype":"task_progress","session_id":SID,
                "task_id":"ac635b3e353bfead6","tool_use_id":agent,
                "description":"Running Sleep for 10 seconds","subagent_type":"general-purpose",
                "last_tool_name":"Bash"}),
            sub(
                json!([{"tool_use_id":"toolu_01BXE4rTdPfNZSAiJBhhdW4C","type":"tool_result",
                    "content":"(Bash completed with no output)","is_error":false}]),
                "user",
            ),
            sub(json!([{"type":"text","text":"bg sub ok"}]), "assistant"),
            json!({"type":"system","subtype":"task_updated","session_id":SID,
                "task_id":"ac635b3e353bfead6","patch":{"status":"completed"}}),
            json!({"type":"system","subtype":"task_notification","session_id":SID,
                "task_id":"ac635b3e353bfead6","tool_use_id":agent,"status":"completed",
                "summary":"bg sub ok"}),
            json!({"type":"system","subtype":"background_tasks_changed","session_id":SID,
                "tasks":[]}),
        ],
    );
    let steps: Vec<(&str, &str, &str)> = work
        .signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::AgentStep {
                call_id,
                step_id,
                text,
                ..
            }) => Some((call_id.as_str(), step_id.as_str(), text.as_str())),
            _ => None,
        })
        .collect();
    assert!(
        steps
            .iter()
            .any(|(call, _, text)| *call == agent && *text == "bg sub ok"),
        "{:?}",
        work.signals
    );
    assert!(
        steps
            .iter()
            .any(|(call, step, _)| *call == agent && *step == "toolu_01BXE4rTdPfNZSAiJBhhdW4C")
    );
    let row_updates: Vec<(Option<&str>, Option<&str>)> = work
        .signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                status,
                agent_model,
                ..
            }) if call_id == agent => Some((status.as_deref(), agent_model.as_deref())),
            _ => None,
        })
        .collect();
    assert!(row_updates.contains(&(None, Some("claude-haiku-5-5"))));
    assert_eq!(row_updates.last(), Some(&(Some("completed"), None)));
    assert!(
        work.signals
            .contains(&event(HarnessEvent::BackgroundUpdated {
                tasks: Vec::new(),
                agents: 0,
            }))
    );
    let wake = feed(
        &mut core,
        &[
            main_init(),
            json!({"type":"system","subtype":"status","status":"requesting","session_id":SID}),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_011Cg4knDe8Cjx1HHZ7oNtKA",
                "role":"assistant","content":[{"type":"text","text":"bg sub ok"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"bg sub ok",
                "origin":{"kind":"task-notification","producer":"session-task"},"session_id":SID}),
        ],
    );
    assert!(
        wake.signals.contains(&HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Background,
                summary: Some("bg sub ok".into()),
            }
        }),
        "{:?}",
        wake.signals
    );
    assert!(wake.signals.contains(&event(HarnessEvent::MessageDelta {
        text: "bg sub ok".into()
    })));
    assert!(
        !wake
            .signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::Status { .. }))),
        "{:?}",
        wake.signals
    );
    assert!(core.settle.is_active(), "the wake waits for the CLI's idle");
    let idle = feed(&mut core, &[cli_state("idle")]);
    assert!(idle.signals.contains(&HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed
    }));
}

#[test]
pub(super) fn a_workflow_ends_the_turn_at_its_result_and_wakes_it_with_its_report() {
    let mut core = running(SID);
    let call = "toolu_01Ajzn5FmgtJsNw7CRUTZRXY";
    let turn = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_wf_call","role":"assistant",
                "content":[{"type":"tool_use","id":call,"name":"Workflow",
                "input":{"script":"export const meta = { name: 'probe-wait' }"}}]}}),
            json!({"type":"system","subtype":"background_tasks_changed","session_id":SID,
                "tasks":[{"task_id":"woydwszw9","task_type":"local_workflow",
                "description":"Probe: one agent waits then answers"}]}),
            json!({"type":"system","subtype":"task_started","session_id":SID,
                "task_id":"woydwszw9","tool_use_id":call,"task_type":"local_workflow",
                "workflow_name":"probe-wait","description":"Probe: one agent waits then answers"}),
            json!({"type":"user","session_id":SID,"parent_tool_use_id":null,"message":{"role":"user",
                "content":[{"tool_use_id":call,"type":"tool_result",
                "content":"Workflow launched in background. Task ID: woydwszw9"}]}}),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_wf_text","role":"assistant",
                "content":[{"type":"text","text":"launched"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"launched",
                "stop_reason":"end_turn","terminal_reason":"completed","session_id":SID}),
        ],
    );
    let settled_at = turn
        .signals
        .iter()
        .position(|signal| {
            *signal
                == HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Completed,
                }
        })
        .unwrap_or_else(|| panic!("the turn settles at its result: {:?}", turn.signals));
    assert!(
        turn.signals[..settled_at].contains(&event(HarnessEvent::BackgroundUpdated {
            tasks: vec!["Probe: one agent waits then answers".into()],
            agents: 1,
        })),
        "{:?}",
        turn.signals
    );
    let work = feed(
        &mut core,
        &[
            json!({"type":"system","subtype":"task_progress","session_id":SID,
                "task_id":"woydwszw9","tool_use_id":call,
                "description":"Probe: one agent waits then answers"}),
            json!({"type":"system","subtype":"task_updated","session_id":SID,
                "task_id":"woydwszw9","patch":{"status":"completed"}}),
            json!({"type":"system","subtype":"task_notification","session_id":SID,
                "task_id":"woydwszw9","tool_use_id":call,"status":"completed",
                "summary":"Probe: one agent waits then answers"}),
            json!({"type":"system","subtype":"background_tasks_changed","session_id":SID,
                "tasks":[]}),
        ],
    );
    assert!(
        work.signals
            .contains(&event(HarnessEvent::BackgroundUpdated {
                tasks: Vec::new(),
                agents: 0,
            })),
        "{:?}",
        work.signals
    );
    assert!(
        !work
            .signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnStarted { .. })),
        "{:?}",
        work.signals
    );
    let wake = feed(
        &mut core,
        &[
            main_init(),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_wf_report","role":"assistant",
                "content":[{"type":"text","text":"The workflow finished."}]}}),
            json!({"type":"result","subtype":"success","is_error":false,
                "result":"The workflow finished.","session_id":SID}),
        ],
    );
    assert!(
        wake.signals.iter().any(|signal| matches!(
            signal,
            HarnessSignal::TurnStarted {
                wake: Wake {
                    reason: WakeReason::Background,
                    ..
                }
            }
        )),
        "{:?}",
        wake.signals
    );
    assert!(core.settle.is_active(), "the wake waits for the CLI's idle");
    let idle = feed(&mut core, &[cli_state("idle")]);
    assert!(idle.signals.contains(&HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed
    }));
}

#[test]
fn terminal_command_lifecycle_states_clear_pending_inputs_for_idle_compaction() {
    let mut core = running(SID);
    core.readiness = Readiness::Ready;
    core.pending_inputs.insert("done-id".into());
    core.pending_inputs.insert("dropped-id".into());
    let _ = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":SID}),
            cli_state("idle"),
        ],
    );
    assert!(!core.idle_compaction_ready());
    let _ = feed(
        &mut core,
        &[
            json!({"type":"command_lifecycle","command_uuid":"done-id","state":"completed"}),
            json!({"type":"command_lifecycle","command_uuid":"dropped-id","state":"discarded"}),
        ],
    );
    assert!(core.pending_inputs.is_empty());
    assert!(core.idle_compaction_ready());
}
