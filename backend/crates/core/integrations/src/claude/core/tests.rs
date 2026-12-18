use super::*;
mod account_block;
mod agent_prompt;
mod api_retry;
mod progress_names;

fn running(native_id: &str) -> Core {
    let mut core = Core::new(
        native_id,
        &TurnConfig::default(),
        false,
        Tasks::opened(native_id, None),
        None,
    );
    core.begin_turn(false);
    core
}

#[test]
fn a_foreground_subagent_is_read_only() {
    let mut core = running("sess_1");
    let mut fx = Effects::default();
    core.line(
        &json!({"type": "system", "subtype": "task_started", "task_id": "t1",
                "tool_use_id": "toolu_1", "description": "Inline", "task_type": "local_agent",
                "is_backgrounded": false}),
        Instant::now(),
        &mut fx,
    );
    let seen = fx.signals.iter().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(obs) => Some(obs.clone()),
        _ => None,
    });
    let seen = seen.expect("the subagent is observed");
    assert_eq!(seen.profile, NativeControlProfile::ReadOnly);
    assert_eq!(core.stop_agent_line("t1", "toolu_1"), None);
}

#[test]
fn a_subagent_record_carries_the_effort_it_runs_at() {
    let config = TurnConfig {
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
        ..TurnConfig::default()
    };
    let mut core = Core::new(
        "sess_1",
        &config,
        false,
        Tasks::opened("sess_1", None),
        None,
    );
    core.begin_turn(false);
    let call = |core: &mut Core, call: &str, task: &str, input: Value| {
        let mut fx = Effects::default();
        core.line(
                &json!({"type": "assistant", "message": {"id": format!("m_{call}"), "role": "assistant",
                    "content": [{"type": "tool_use", "id": call, "name": "Agent", "input": input}]}}),
                Instant::now(),
                &mut fx,
            );
        core.line(
            &json!({"type": "system", "subtype": "task_started", "task_id": task,
                    "tool_use_id": call, "description": "Survey", "task_type": "local_agent",
                    "is_backgrounded": true}),
            Instant::now(),
            &mut fx,
        );
        fx.signals.iter().find_map(|signal| match signal {
            HarnessSignal::NativeAgent(obs) => Some(obs.effort.clone()),
            _ => None,
        })
    };
    let asked = json!({"description": "Survey", "prompt": "Go", "effort": "low", "run_in_background": true});
    assert_eq!(
        call(&mut core, "toolu_1", "t1", asked),
        Some(Some("low".to_owned()))
    );
    let plain = json!({"description": "Survey", "prompt": "Go", "run_in_background": true});
    assert_eq!(
        call(&mut core, "toolu_2", "t2", plain.clone()),
        Some(Some("high".to_owned()))
    );
    core.apply_config(&TurnConfig {
        model_settings: [("effort".to_owned(), "max".to_owned())].into(),
        ..TurnConfig::default()
    });
    assert_eq!(
        call(&mut core, "toolu_3", "t3", plain),
        Some(Some("max".to_owned()))
    );
}

#[test]
fn duplicate_native_question_text_is_declined_without_showing_a_broken_form() {
    let mut core = running("sess_1");
    let mut fx = Effects::default();
    core.line(
        &json!({"type": "control_request", "request_id": "duplicate-question",
        "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion",
            "input": {"questions": [
                {"question": "Same prompt", "header": "First", "options": [{"label": "Yes"}]},
                {"question": "Same prompt", "header": "Second", "options": [{"label": "No"}]}
            ]}}}),
        Instant::now(),
        &mut fx,
    );
    assert_eq!(fx.writes.len(), 1, "{:?}", fx.writes);
    assert_eq!(fx.writes[0]["response"]["response"]["behavior"], "deny");
    assert!(
        fx.writes[0]["response"]["response"]["message"]
            .as_str()
            .unwrap()
            .contains("duplicate question text")
    );
    assert!(fx.signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::Error {
            continues: true,
            ..
        })
    )));
    assert!(!fx.signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::QuestionAsked { .. })
    )));
    assert!(core.questions.is_empty());
}

#[test]
fn idle_compaction_waits_for_exact_pending_input_resolution() {
    for state in ["started", "cancelled", "refused"] {
        let mut core = Core::new(
            "sess_1",
            &TurnConfig::default(),
            true,
            Tasks::opened("sess_1", None),
            None,
        );
        core.readiness = Readiness::Ready;
        assert!(core.idle_compaction_ready());
        core.pending_inputs.insert("owned".into());
        for (id, receipt) in [
            ("other", state),
            ("owned", "admitted"),
            ("owned", "completed"),
        ] {
            core.line(
                &json!({"type":"command_lifecycle", "command_uuid":id, "state":receipt}),
                Instant::now(),
                &mut Effects::default(),
            );
            assert!(!core.idle_compaction_ready());
        }
        core.line(
            &json!({"type":"command_lifecycle", "command_uuid":"owned", "state":state}),
            Instant::now(),
            &mut Effects::default(),
        );
        assert!(core.idle_compaction_ready());
    }
}

#[test]
fn current_task_activity_reaches_the_idle_parking_clock() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let task = json!({"task_id":"build-1","task_type":"local_bash","description":"Build"});
    core.line(
        &json!({"type":"system","subtype":"background_tasks_changed","tasks":[task.clone()]}),
        now,
        &mut Effects::default(),
    );
    for line in [
        json!({"type":"system","subtype":"task_updated","task_id":"build-1",
                "patch":{"status":"running"}}),
        json!({"type":"system","subtype":"task_progress","task_id":"build-1",
                "description":"Build","last_tool_name":"Bash"}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[task]}),
    ] {
        let mut fx = Effects::default();
        core.line(&line, now, &mut fx);
        assert!(
            fx.signals.iter().any(|signal| matches!(signal,
                HarnessSignal::ExecutionState { running, agents, known: true }
                    if running == &["build-1"] && agents.is_empty()
            )),
            "task activity vanished: {:?}",
            fx.signals
        );
    }
    core.line(
            &json!({"type":"system","subtype":"task_notification","task_id":"build-1","status":"completed"}),
            now,
            &mut Effects::default(),
        );
    for id in ["build-1", "unrelated"] {
        let mut fx = Effects::default();
        core.line(
            &json!({"type":"system","subtype":"task_progress","task_id":id,"description":"stale"}),
            now,
            &mut fx,
        );
        assert!(fx.signals.is_empty(), "stale progress: {:?}", fx.signals);
    }
}

#[test]
fn subagents_are_reported_apart_from_background_commands() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut fx = Effects::default();
    for (id, kind) in [("b1", "local_bash"), ("a1", "local_agent")] {
        core.line(
            &json!({"type":"system","subtype":"task_started","task_id":id,"task_type":kind,
                    "is_backgrounded":true,"description":id}),
            now,
            &mut fx,
        );
    }
    let last = fx.signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::ExecutionState {
            running, agents, ..
        } => Some((running.clone(), agents.clone())),
        _ => None,
    });
    assert_eq!(
        last,
        Some((
            vec!["b1".to_owned(), "a1".to_owned()],
            vec!["a1".to_owned()]
        )),
        "{:?}",
        fx.signals
    );
}

#[test]
fn background_work_lists_subagents_and_workflows_first_and_counts_them() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut fx = Effects::default();
    for (id, kind) in [
        ("b1", "local_bash"),
        ("w1", "local_workflow"),
        ("a1", "local_agent"),
    ] {
        core.line(
            &json!({"type":"system","subtype":"task_started","task_id":id,"task_type":kind,
                    "is_backgrounded":true,"description":format!("{id} task")}),
            now,
            &mut fx,
        );
    }
    core.line(
        &json!({"type":"result","subtype":"success","is_error":false}),
        now,
        &mut fx,
    );
    let last = fx.signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::Event(HarnessEvent::BackgroundUpdated { tasks, agents }) => {
            Some((tasks.clone(), *agents))
        }
        _ => None,
    });
    assert_eq!(
        last,
        Some((
            vec![
                "w1 task".to_owned(),
                "a1 task".to_owned(),
                "b1 task".to_owned()
            ],
            2
        )),
        "{:?}",
        fx.signals
    );
}

#[test]
fn a_reply_the_cli_never_gets_fails_the_turn() {
    let mut core = running("sess_1");
    let mut fx = Effects::default();
    let request = json!({
        "type": "control_request", "request_id": "child_permission",
        "parent_tool_use_id": "toolu_agent",
        "request": {"subtype": "can_use_tool", "tool_name": "Read",
                    "input": {"file_path": "/home/user/.gitconfig"}},
    });
    core.line(&request, Instant::now(), &mut fx);
    assert!(
        matches!(
            fx.signals.as_slice(),
            [
                HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. }),
                HarnessSignal::ExecutionState { running, known: true, .. },
            ] if running.is_empty()
        ),
        "{:?}",
        fx.signals
    );
    let allow = InteractionReply::Approval(PermissionDecision::Allow);
    core.reply(&RequestId("child_permission".into()), &allow)
        .expect("the reply line");
    core.delivery_failed("writing the reply to Claude Code failed: Broken pipe".into());
    let mut fx = Effects::default();
    core.wake(&mut fx);
    assert_eq!(
        fx.signals,
        [
            event(HarnessEvent::ApprovalResolved {
                request_id: RequestId("child_permission".into()),
                decision: ApprovalDecision::Allow,
            }),
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "writing the reply to Claude Code failed: Broken pipe".into(),
                    auth_required: false,
                    unavailable: None,
                }
            },
        ]
    );
}

#[test]
fn peer_results_do_not_complete_local_turns_or_compactions() {
    for compact in [false, true] {
        let mut core = running("sess_1");
        core.begin_turn(compact);
        let now = Instant::now();
        core.line(
            &json!({"type":"system","subtype":"init","session_id":"sess_1"}),
            now,
            &mut Effects::default(),
        );
        core.steered = true;
        let mut fx = Effects::default();
        core.line(
            &json!({"type":"result","subtype":"success","is_error":false,
                "result":"PEER_ACK","origin":{"kind":"peer"},
                "usage":{"input_tokens":999,"output_tokens":999}}),
            now,
            &mut fx,
        );
        assert!(
            fx.signals.is_empty(),
            "peer metrics/settlement leaked: {:?}",
            fx.signals
        );
        assert!(core.settle.is_active(), "peer settled the local turn");
        assert!(
            !core.settle.result_seen(),
            "peer consumed the local result slot"
        );
        assert!(core.steered, "peer cleared the local steer marker");
        if compact {
            core.line(
                &json!({"type":"system","subtype":"compact_boundary"}),
                now,
                &mut fx,
            );
        }
        core.line(
            &json!({"type":"result","subtype":"success","is_error":false}),
            now,
            &mut fx,
        );
        assert!(
            fx.signals.contains(&HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed
            }),
            "{:?}",
            fx.signals
        );
        assert!(!core.settle.is_active());
    }
}

#[test]
fn untagged_and_unknown_origin_failures_still_complete_local_turns() {
    for origin in [Value::Null, json!({"kind":"future-origin"})] {
        let mut core = running("sess_1");
        let now = Instant::now();
        core.line(
            &json!({"type":"system","subtype":"init","session_id":"sess_1"}),
            now,
            &mut Effects::default(),
        );
        let mut fx = Effects::default();
        core.line(
            &json!({"type":"result","subtype":"success","is_error":true,
                "result":"Not logged in","origin":origin}),
            now,
            &mut fx,
        );
        assert!(
            fx.signals.contains(&HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "Not logged in".into(),
                    auth_required: true,
                    unavailable: None,
                }
            }),
            "{:?}",
            fx.signals
        );
    }
}

#[test]
fn a_real_cli_401_asks_for_sign_in() {
    const CAPTURE: &str = include_str!(
        "../../../../../../server/tests/captures/t3code/claude_result_is_error/claude_transcript.ndjson"
    );
    let frame = |label: &str| {
        CAPTURE
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("capture line"))
            .find(|record| record["label"] == label)
            .expect("recorded frame")["frame"]
            .clone()
    };
    let mut core = running("aa401aa4-e597-4e40-8e40-1e401e401e40");
    let now = Instant::now();
    let mut fx = Effects::default();
    for label in ["assistant:synthetic_auth_error", "result:1_is_error"] {
        core.line(&frame(label), now, &mut fx);
    }
    assert!(
        fx.signals.contains(&HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed {
                message:
                    "Failed to authenticate. API Error: 401 Invalid authentication credentials"
                        .into(),
                auth_required: true,
                unavailable: None,
            }
        }),
        "{:?}",
        fx.signals
    );
}

#[test]
fn the_assistant_error_code_marks_the_failed_turn_unavailable() {
    for (code, expected) in [
        ("overloaded", Some(FallbackReason::Overloaded)),
        ("model_not_found", Some(FallbackReason::ModelUnavailable)),
        ("invalid_request", None),
    ] {
        let mut core = running("sess_1");
        let now = Instant::now();
        let mut fx = Effects::default();
        core.line(
                &json!({"type":"assistant","error":code,"session_id":"sess_1",
                    "message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"API Error"}]}}),
                now,
                &mut fx,
            );
        core.line(
            &json!({"type":"result","subtype":"success","is_error":true,"result":"API Error",
                    "session_id":"sess_1"}),
            now,
            &mut fx,
        );
        let outcome = fx.signals.iter().find_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome.clone()),
            _ => None,
        });
        assert_eq!(
            outcome.and_then(|outcome| outcome.unavailable()),
            expected,
            "{code}: {:?}",
            fx.signals
        );
    }
}

#[test]
fn a_background_subagent_that_ends_between_turns_closes_its_row() {
    for status in ["completed", "stopped"] {
        let mut core = running("sess_1");
        let now = Instant::now();
        let state =
            |state: &str| json!({"type":"system","subtype":"session_state_changed","state":state});
        let mut fx = Effects::default();
        core.line(&state("running"), now, &mut fx);
        core.line(
            &json!({"type":"system","subtype":"task_started","task_id":"task_bg",
                "tool_use_id":"toolu_bg","task_type":"local_agent","description":"Audit",
                "is_backgrounded":true}),
            now,
            &mut fx,
        );
        core.line(
            &json!({"type":"result","subtype":"success","is_error":false}),
            now,
            &mut fx,
        );
        core.line(&state("idle"), now, &mut fx);
        assert!(!core.settle.is_active(), "{:?}", fx.signals);
        let mut fx = Effects::default();
        core.line(
            &json!({"type":"system","subtype":"task_notification","task_id":"task_bg",
                "tool_use_id":"toolu_bg","status":status}),
            now,
            &mut fx,
        );
        let closed = fx.signals.iter().any(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status: Some(s), .. })
                    if call_id == "toolu_bg" && s != "in_progress"
            )
        });
        assert!(closed, "{status}: {:?}", fx.signals);
    }
}

#[test]
fn an_exit_closes_the_rows_of_its_subagents() {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"system","subtype":"task_started","task_id":"task_bg",
            "tool_use_id":"toolu_bg","task_type":"local_agent","description":"Audit",
            "is_backgrounded":true}),
        now,
        &mut fx,
    );
    let mut fx = Effects::default();
    core.exited(TurnOutcome::Cancelled, &mut fx);
    let failed = fx.signals.iter().any(|signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status: Some(s), .. })
                if call_id == "toolu_bg" && s == "failed"
        )
    });
    assert!(failed, "{:?}", fx.signals);
    assert!(core.settle.agents().is_empty());
}

const SID: &str = "01a1417f-c0ea-773f-9bc8-e6e513bbf219";

fn cli_state(state: &str) -> Value {
    json!({"type":"system","subtype":"session_state_changed","state":state,"session_id":SID})
}

fn main_init() -> Value {
    json!({"type":"system","subtype":"init","session_id":SID,"model":"claude-haiku-5-5",
        "capabilities":["interrupt_receipt_v1","interrupt_cancel_queued_v1"]})
}

fn feed(core: &mut Core, lines: &[Value]) -> Effects {
    let mut fx = Effects::default();
    for line in lines {
        core.line(line, Instant::now(), &mut fx);
    }
    fx
}

fn stop(core: &mut Core) -> (Vec<Value>, Effects) {
    core.cancelled = true;
    core.muted = true;
    let lines = core.stop_lines();
    core.finish_requested = true;
    let mut fx = Effects::default();
    core.wake(&mut fx);
    (lines, fx)
}

fn interrupts(writes: &[Value]) -> usize {
    writes
        .iter()
        .filter(|line| line["request"]["subtype"] == "interrupt")
        .count()
}

#[test]
fn a_stop_during_a_permission_interrupts_once_and_cancels_it() {
    let mut core = running(SID);
    feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
                "message":{"model":"claude-haiku-5-5","id":"msg_011Cg4kR93isBzvya8yEDgbD",
                "role":"assistant","content":[{"type":"tool_use","id":"toolu_01HHwRtYhKf9RQ5kTPthEKCF",
                "name":"Write","input":{"file_path":"/work/cancel.txt","content":"hello"}}]}}),
            cli_state("requires_action"),
            json!({"type":"control_request","request_id":"b31b1a78-95f4-4791-afb0-54ba358edc56",
                "request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write",
                "input":{"file_path":"/work/cancel.txt","content":"hello"},"description":"cancel.txt",
                "tool_use_id":"toolu_01HHwRtYhKf9RQ5kTPthEKCF"}}),
        ],
    );
    let (lines, fx) = stop(&mut core);
    assert_eq!(interrupts(&lines), 1, "{lines:?}");
    assert!(
        fx.signals.contains(&event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("b31b1a78-95f4-4791-afb0-54ba358edc56".into()),
            decision: ApprovalDecision::Cancelled,
        })),
        "{:?}",
        fx.signals
    );
    assert!(
        fx.signals.contains(&HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled
        }),
        "{:?}",
        fx.signals
    );
    let late = feed(
        &mut core,
        &[
            cli_state("running"),
            json!({"type":"control_response","response":{"subtype":"success","request_id":"mc_1",
                "response":{"still_queued":[],"cancelled":[]}}}),
            json!({"type":"user","session_id":SID,"parent_tool_use_id":null,"message":{"role":"user",
                "content":[{"type":"tool_result","content":"The user doesn't want to proceed with this tool use.",
                "is_error":true,"tool_use_id":"toolu_01HHwRtYhKf9RQ5kTPthEKCF"}]}}),
            json!({"type":"user","session_id":SID,"parent_tool_use_id":null,"message":{"role":"user",
                "content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}),
            json!({"type":"result","subtype":"error_during_execution","is_error":true,
                "stop_reason":"tool_use","session_id":SID}),
            cli_state("idle"),
        ],
    );
    assert_eq!(interrupts(&late.writes), 0, "{:?}", late.writes);
    let wake = feed(&mut core, &[cli_state("running")]);
    assert_eq!(interrupts(&wake.writes), 1, "{:?}", wake.writes);
}

#[test]
fn a_stop_that_crosses_its_prompt_interrupts_once() {
    let mut core = running(SID);
    let (lines, _) = stop(&mut core);
    assert_eq!(interrupts(&lines), 1);
    let late = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"system","subtype":"status","status":"requesting","session_id":SID}),
            json!({"type":"user","session_id":SID,"parent_tool_use_id":null,"message":{"role":"user",
                "content":[{"type":"text","text":"[Request interrupted by user]"}]}}),
            json!({"type":"result","subtype":"error_during_execution","is_error":true,
                "session_id":SID}),
            cli_state("idle"),
        ],
    );
    assert_eq!(interrupts(&late.writes), 0, "{:?}", late.writes);
    assert!(
        !late
            .signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnStarted { .. })),
        "{:?}",
        late.signals
    );
}

fn row_statuses<'a>(signals: &'a [HarnessSignal], id: &str) -> Vec<(&'a str, &'a str)> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolStarted {
                call_id,
                title,
                status: Some(status),
                ..
            }) if call_id == id => Some((title.as_str(), status.as_str())),
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                title: Some(title),
                status: Some(status),
                ..
            }) if call_id == id => Some((title.as_str(), status.as_str())),
            _ => None,
        })
        .collect()
}

fn block_delta(partial: &str) -> Value {
    json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta",
        "index":0,"delta":{"type":"input_json_delta","partial_json":partial}}})
}

#[test]
fn streamed_write_parses_only_once_and_preserves_escaped_input() {
    let input = json!({"file_path":"/work/a.txt", "content":"é🙂 \" \\ { } [ ]\n".repeat(100)});
    let raw = input.to_string();
    for fragments in [
        vec![raw.as_str()],
        raw.char_indices()
            .map(|(i, c)| &raw[i..i + c.len_utf8()])
            .collect(),
    ] {
        let mut core = running(SID);
        feed(
            &mut core,
            &[
                json!({"type":"stream_event","parent_tool_use_id":null,"event":{
                "type":"content_block_start","index":0,"content_block":{"type":"tool_use",
                "id":"write","name":"Write","input":{}}}}),
            ],
        );
        let mut updates = Vec::new();
        for (i, fragment) in fragments.iter().enumerate() {
            let fx = feed(&mut core, &[block_delta(fragment)]);
            if i + 1 < fragments.len() {
                assert!(
                    fx.signals.is_empty(),
                    "an incomplete object produced an update"
                );
            }
            updates.extend(fx.signals);
        }
        let tool = core.turn.tool_mut("write").unwrap();
        assert_eq!(tool.input, input);
        assert_eq!(tool.title, tools::title("Write", &input));
        assert_eq!(tool.parse_attempts, 1, "incomplete input was reparsed");
        assert!(
            matches!(&updates[..], [HarnessSignal::Event(HarnessEvent::ToolUpdated { preview, .. })]
                if *preview == tools::preview("Write", &input, None))
        );
    }
}

#[test]
fn approval_preserves_the_literal_shell_command() {
    for command in [
        "find /work -name '*.md' -delete",
        "echo first\nfind /work -delete",
    ] {
        let mut core = running(SID);
        let fx = feed(
            &mut core,
            &[json!({"type":"control_request","request_id":"permission",
                "request":{"subtype":"can_use_tool","tool_name":"Bash",
                "input":{"command":command},"tool_use_id":"bash"}})],
        );
        let preview = fx
            .signals
            .iter()
            .find_map(|signal| match signal {
                HarnessSignal::Event(HarnessEvent::ApprovalRequested { preview, .. }) => {
                    Some(serde_json::to_value(preview).unwrap())
                }
                _ => None,
            })
            .expect("an approval");
        assert_eq!(preview["command"], command);
    }
}

#[test]
fn a_complete_call_runs_until_its_result() {
    let mut core = running(SID);
    let call = "toolu_013m3eiiN7B9Q8EsDHMtYdHm";
    let input = json!({"command":"sleep 20 && echo done",
        "description":"Sleep 20 seconds then print done","run_in_background":false});
    let fx = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{
                "type":"content_block_start","index":0,"content_block":{"type":"tool_use",
                "id":call,"name":"Bash","input":{},"caller":{"type":"direct"}}}}),
            block_delta(""),
            block_delta("{\"command\": \"sleep 20"),
            block_delta(" && echo done"),
            block_delta("\", \"description\": \"Sleep 20 "),
            block_delta("seconds then print done"),
            block_delta("\", \"run_in_background\": false"),
            block_delta("}"),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{
                "model":"claude-haiku-5-5","id":"msg_011Cg4sG8igxHg5zMgAanwAz","role":"assistant",
                "content":[{"type":"tool_use","id":call,"name":"Bash","input":input,
                "caller":{"type":"direct"}}]}}),
            json!({"type":"stream_event","parent_tool_use_id":null,
                "event":{"type":"content_block_stop","index":0}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_stop"}}),
            json!({"type":"system","subtype":"task_started","task_id":"b40hw91sz",
                "tool_use_id":call,"description":"Sleep 20 seconds then print done",
                "is_backgrounded":false,"task_type":"local_bash"}),
        ],
    );
    assert_eq!(
        row_statuses(&fx.signals, call),
        [
            ("Shell", "pending"),
            ("sleep 20 && echo done", "pending"),
            ("sleep 20 && echo done", "in_progress"),
        ]
    );
    let done = feed(
        &mut core,
        &[
            json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
                {"tool_use_id":call,"type":"tool_result","content":"done","is_error":false}]}}),
        ],
    );
    assert_eq!(
        row_statuses(&done.signals, call),
        [("sleep 20 && echo done", "completed")]
    );
}

#[test]
fn a_call_waits_while_its_permission_does_and_runs_once_allowed() {
    let mut core = running(SID);
    let call = "toolu_012ebze9oZ1PqcepvtUGx69d";
    let input = json!({"file_path":"/work/cancel.txt","content":"hello"});
    let fx = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{
                "type":"content_block_start","index":0,"content_block":{"type":"tool_use",
                "id":call,"name":"Write","input":{},"caller":{"type":"direct"}}}}),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{
                "model":"claude-haiku-5-5","id":"msg_011Cg4s7","role":"assistant",
                "content":[{"type":"tool_use","id":call,"name":"Write","input":input}]}}),
            json!({"type":"stream_event","parent_tool_use_id":null,
                "event":{"type":"content_block_stop","index":0}}),
            cli_state("requires_action"),
            json!({"type":"control_request","request_id":"4d613e11-5ccd-4148-bd3d-3584724855fe",
                "request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write",
                "input":input,"tool_use_id":call}}),
        ],
    );
    let statuses = |signals: &[HarnessSignal]| -> Vec<String> {
        row_statuses(signals, call)
            .into_iter()
            .map(|(_, status)| status.to_owned())
            .collect()
    };
    assert_eq!(
        statuses(&fx.signals),
        ["pending", "pending", "in_progress", "pending"]
    );
    let allow = InteractionReply::Approval(PermissionDecision::Allow);
    core.reply(
        &RequestId("4d613e11-5ccd-4148-bd3d-3584724855fe".into()),
        &allow,
    )
    .expect("the reply line");
    let mut fx = Effects::default();
    core.wake(&mut fx);
    assert_eq!(statuses(&fx.signals), ["in_progress"]);
}

#[test]
fn a_command_a_subagent_backgrounds_shows_only_among_its_steps() {
    let mut core = running(SID);
    let agent = "toolu_01Au75jFQ2avHJFbh1G9Giz5";
    let bash = "toolu_01YUkcTYxy3s8EAps7fzyE62";
    let sub = |content: Value, kind: &str, id: &str| {
        json!({"type":kind,"parent_tool_use_id":agent,"agent_id":"a769b22d14a4664f8",
            "subagent_type":"general-purpose","task_description":"Background sleep check",
            "message":{"model":"claude-haiku-5-5","id":id,"role":kind,"content":content}})
    };
    let agent_task = json!({"task_id":"a769b22d14a4664f8","task_type":"local_agent",
        "subagent_type":"general-purpose","description":"Background sleep check"});
    let bash_task = json!({"task_id":"brn0erp2k","task_type":"local_bash",
        "description":"Sleep for 10 seconds","parent_task_id":"a769b22d14a4664f8"});
    let mut signals = feed(
        &mut core,
        &[
            cli_state("running"),
            main_init(),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{
                "model":"claude-haiku-5-5","id":"msg_011Cg4sHF3xmZ7bBsoU3wWVL","role":"assistant",
                "content":[{"type":"tool_use","id":agent,"name":"Agent","input":{
                "description":"Background sleep check",
                "prompt":"Run the Bash command `sleep 10`, then reply with the words bg sub ok.",
                "subagent_type":"general-purpose","run_in_background":true}}]}}),
            json!({"type":"system","subtype":"background_tasks_changed","tasks":[agent_task]}),
            json!({"type":"system","subtype":"task_started","task_id":"a769b22d14a4664f8",
                "tool_use_id":agent,"description":"Background sleep check",
                "subagent_type":"general-purpose","is_backgrounded":true,"spawn_depth":1,
                "task_type":"local_agent"}),
            json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
                {"tool_use_id":agent,"type":"tool_result","content":[{"type":"text",
                "text":"Async agent launched successfully."}]}]}}),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{
                "model":"claude-haiku-5-5","id":"msg_011Cg4sHTL9vUUMCk6gyJmPh","role":"assistant",
                "content":[{"type":"text","text":"launched"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"launched",
                "stop_reason":"end_turn","terminal_reason":"completed"}),
            sub(
                json!([{"type":"tool_use","id":bash,"name":"Bash","input":{
                    "command":"sleep 10","description":"Sleep for 10 seconds","timeout":30000,
                    "run_in_background":true}}]),
                "assistant",
                "msg_011Cg4sHPUjLYF8xe7NvVJR1",
            ),
            json!({"type":"system","subtype":"task_progress","task_id":"a769b22d14a4664f8",
                "tool_use_id":agent,"description":"Running Sleep for 10 seconds",
                "subagent_type":"general-purpose","last_tool_name":"Bash"}),
            json!({"type":"system","subtype":"background_tasks_changed",
                "tasks":[agent_task, bash_task]}),
            json!({"type":"system","subtype":"task_started","task_id":"brn0erp2k",
                "owned_by_subagent":true,"tool_use_id":bash,"description":"Sleep for 10 seconds",
                "is_backgrounded":true,"parent_task_id":"a769b22d14a4664f8",
                "task_type":"local_bash"}),
            sub(
                json!([{"tool_use_id":bash,"type":"tool_result","is_error":false,
                    "content":"Command running in background with ID: brn0erp2k."}]),
                "user",
                "msg_sub_result",
            ),
            sub(
                json!([{"type":"text","text":"The `sleep 10` is running in the background."}]),
                "assistant",
                "msg_011Cg4sHbFQGMHZFEKMb7Hgf",
            ),
            json!({"type":"system","subtype":"task_updated","task_id":"a769b22d14a4664f8",
                "patch":{"status":"completed"}}),
            json!({"type":"system","subtype":"task_notification","task_id":"a769b22d14a4664f8",
                "tool_use_id":agent,"status":"completed",
                "summary":"The `sleep 10` is running in the background."}),
            json!({"type":"system","subtype":"background_tasks_changed","tasks":[bash_task]}),
        ],
    )
    .signals;
    let wake = feed(
        &mut core,
        &[
            main_init(),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{
                "model":"claude-haiku-5-5","id":"msg_011Cg4sHjSWzNw41P6JUXw78","role":"assistant",
                "content":[{"type":"text","text":"The background agent is still running."}]}}),
            json!({"type":"result","subtype":"success","is_error":false,
                "result":"The background agent is still running.","stop_reason":"end_turn",
                "origin":{"kind":"task-notification","producer":"session-task"}}),
            cli_state("idle"),
        ],
    );
    assert!(
        wake.signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnStarted { .. })),
        "{:?}",
        wake.signals
    );
    assert!(
        wake.signals
            .contains(&event(HarnessEvent::BackgroundUpdated {
                tasks: vec!["Sleep for 10 seconds".into()],
                agents: 0,
            })),
        "the command still counts as the session's background work: {:?}",
        wake.signals
    );
    signals.extend(wake.signals);
    assert!(
        signals.iter().any(|signal| matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::AgentStep { call_id, step_id, .. })
                if call_id == agent && step_id == bash
        )),
        "{signals:?}"
    );
    let background_rows: Vec<&HarnessSignal> = signals
        .iter()
        .filter(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::ToolStarted {
                    background: true,
                    ..
                })
            )
        })
        .collect();
    assert!(background_rows.is_empty(), "{background_rows:?}");
}

#[test]
fn a_subagent_type_reads_as_words() {
    assert_eq!(spaced("code_reviewer"), "code reviewer");
    assert_eq!(spaced("deep--search_x"), "deep search x");
}

mod contexts;

mod background;
