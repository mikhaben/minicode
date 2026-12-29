use super::*;

#[test]
fn a_durable_child_start_replaces_the_old_period_and_late_recovery_cannot_replace_a_live_start() {
    let mut stream = Stream::new("s").with_native_stop(true).with_direct(true);
    let mut out = accepted(&mut stream, settings());
    feed(&mut stream, vec![subagent_tool("running", true)], &mut out);
    stream.end(Ending::Idle, &mut out);
    let started = |seq| {
        (
            "session.execution.started",
            json!({"sessionID":"child","durableSeq":seq}),
        )
    };
    feed(&mut stream, vec![started(12)], &mut out);
    stream.execution_disconnected(&mut out);
    assert_eq!(
        stream.stop_native("child", "s:call"),
        Err(NativeRefusal::Stale)
    );
    let active = ["child".to_owned()];
    assert_eq!(stream.disconnected_children(&active), active);
    stream.recover_child("child", Some(30), &mut out);
    stream.execution_recovered(&active, &mut out);
    assert_eq!(
        stream.stop_native("child", "s:call"),
        Err(NativeRefusal::Stale)
    );
    assert_eq!(stream.stop_native("child", "child:execution:30"), Ok(()));
    stream.execution_disconnected(&mut out);
    feed(&mut stream, vec![started(40)], &mut out);
    stream.recover_child("child", Some(30), &mut out);
    assert_eq!(
        stream.child_execution("child").as_deref(),
        Some("child:execution:40")
    );
    assert_eq!(stream.stop_native("child", "child:execution:40"), Ok(()));
}

#[test]
fn a_child_delivery_across_a_gap_never_borrows_a_run_without_a_matching_start() {
    use minicode_harness::api::{NativeAction, NativeAdmission, NativeAgentOperation};
    for (delivery, expected) in [
        (None, None),
        (Some(49), None),
        (Some(51), Some("child:execution:50")),
    ] {
        let mut stream = Stream::new("s").with_native_stop(true).with_direct(true);
        let mut out = accepted(&mut stream, settings());
        feed(&mut stream, vec![subagent_tool("running", true)], &mut out);
        stream.end(Ending::Idle, &mut out);
        let op = NativeAgentOperation {
            operation_id: "op".into(),
            agent_key: "child".into(),
            execution_key: "s:call".into(),
            action: NativeAction::Steer { text: "one".into() },
        };
        let mut result = stream.child_input(&op, "msg").unwrap();
        stream.execution_disconnected(&mut out);
        stream.execution_recovered(&["child".into()], &mut out);
        if delivery.is_some() {
            feed(
                &mut stream,
                vec![
                    (
                        "session.execution.started",
                        json!({"sessionID":"child","durableSeq":50}),
                    ),
                    (
                        "session.execution.interrupted",
                        json!({"sessionID":"child","durableSeq":48}),
                    ),
                ],
                &mut out,
            );
        }
        feed(
            &mut stream,
            vec![
                (
                    "session.inbox.delivered",
                    json!({"sessionID":"other","inboxID":"msg"}),
                ),
                (
                    "session.inbox.delivered",
                    json!({"sessionID":"child","inboxID":"msg","durableSeq":delivery}),
                ),
            ],
            &mut out,
        );
        assert_eq!(
            result.try_recv().unwrap(),
            NativeAdmission::Delivered {
                agent_key: "child".into(),
                execution_key: expected.map(str::to_owned)
            }
        );
    }
}

#[test]
pub(super) fn concurrent_children_pair_by_metadata_and_replay_their_latest_parts() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    let part = |session: &str, part: Value| {
        let mut part = part;
        part["sessionID"] = json!(session);
        ("message.part.updated", json!({"part": part}))
    };
    let task = |call: &str, child: &str| {
        part(
            "session_1",
            json!({"id": format!("part_{call}"), "type": "tool", "tool": "task", "callID": call,
                "state": {"status": "running", "title": format!("Task {call}"), "metadata": {"sessionId": child}}}),
        )
    };
    let mut frames = vec![
        (
            "session.created",
            json!({"info": {"id": "child_b", "parentID": "session_1"}}),
        ),
        (
            "session.created",
            json!({"info": {"id": "child_a", "parentID": "session_1"}}),
        ),
        (
            "message.updated",
            json!({"info": {"sessionID": "child_a", "id": "msg_a", "role": "assistant", "modelID": "claude-haiku-4-5"}}),
        ),
        (
            "message.updated",
            json!({"info": {"sessionID": "child_b", "id": "msg_b", "role": "assistant"}}),
        ),
        part(
            "child_b",
            json!({"id": "prose_b", "messageID": "msg_b", "type": "text", "text": "Second child"}),
        ),
    ];
    for i in 0..70 {
        frames.push(part(
                "child_a",
                json!({"id": "prose_a", "messageID": "msg_a", "type": "text", "text": format!("First child {i}")}),
            ));
    }
    frames.push(task("a", "child_a"));
    frames.push(task("b", "child_b"));
    frames.push((
        "session.status",
        json!({"sessionID": "child_a", "status": {"type": "idle"}}),
    ));
    feed(&mut stream, frames, &mut out);
    let shown = events(&out);
    let steps: Vec<(&str, &str)> = shown
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::AgentStep { call_id, text, .. } => {
                Some((call_id.as_str(), text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(steps, [("a", "First child 69"), ("b", "Second child")]);
    assert!(shown.contains(&HarnessEvent::ToolUpdated {
        call_id: "a".into(),
        title: None,
        kind: Some("agent".into()),
        status: None,
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: Some("claude-haiku-4-5".into()),
    }));
    assert!(
        !shown
            .iter()
            .any(|event| matches!(event, HarnessEvent::MessageDelta { .. }))
    );
    assert!(settled(&out).is_empty(), "a child's idle settled the turn");
}

#[test]
pub(super) fn child_reasoning_and_tools_show_without_user_or_hidden_text() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    let part = |session: &str, part: Value| {
        let mut part = part;
        part["sessionID"] = json!(session);
        ("message.part.updated", json!({"part": part}))
    };
    let message = |session: &str, id: &str, role: &str, agent: Option<&str>| {
        (
            "message.updated",
            json!({"info": {"sessionID": session, "id": id, "role": role, "agent": agent}}),
        )
    };
    feed(
        &mut stream,
        vec![
            part(
                "session_1",
                json!({"id": "part_a", "type": "tool", "tool": "task", "callID": "a",
                    "state": {"status": "running", "metadata": {"sessionId": "child"}}}),
            ),
            (
                "session.created",
                json!({"info": {"id": "child", "parentID": "session_1"}}),
            ),
            message("child", "user_msg", "user", None),
            message("child", "hidden_msg", "assistant", Some("compaction")),
            message("child", "assistant_msg", "assistant", None),
            part(
                "child",
                json!({"id": "input", "type": "text", "messageID": "user_msg", "text": "Private prompt"}),
            ),
            part(
                "child",
                json!({"id": "hidden", "type": "text", "messageID": "hidden_msg", "text": "Hidden summary"}),
            ),
            part(
                "child",
                json!({"id": "think", "type": "reasoning", "messageID": "assistant_msg", "text": "Trace "}),
            ),
            part(
                "child",
                json!({"id": "think", "type": "reasoning", "messageID": "assistant_msg", "text": "Trace imports"}),
            ),
            part(
                "child",
                json!({"id": "read", "type": "tool", "tool": "read", "callID": "read", "messageID": "assistant_msg",
                    "state": {"status": "error", "input": {"filePath": "auth.ts"}, "error": "File missing"}}),
            ),
            (
                "session.created",
                json!({"info": {"id": "grandchild", "parentID": "child"}}),
            ),
            message("grandchild", "nested_msg", "assistant", None),
            part(
                "grandchild",
                json!({"id": "nested_text", "type": "text", "messageID": "nested_msg", "text": "Nested answer"}),
            ),
            part(
                "child",
                json!({"id": "nested_call", "type": "tool", "tool": "task", "callID": "nested_call", "messageID": "assistant_msg",
                    "state": {"status": "running", "metadata": {"sessionId": "grandchild"}}}),
            ),
            ("session.created", json!({"info": {"id": "unrelated"}})),
            message("unrelated", "other_msg", "assistant", None),
            part(
                "unrelated",
                json!({"id": "other", "type": "text", "messageID": "other_msg", "text": "Other session"}),
            ),
        ],
        &mut out,
    );
    let mut steps: Vec<(String, String, Option<String>)> = Vec::new();
    for event in events(&out) {
        if let HarnessEvent::AgentStep {
            step_id,
            text,
            detail,
            ..
        } = event
        {
            match steps.iter_mut().find(|(id, ..)| *id == step_id) {
                Some(step) => *step = (step_id, text, detail),
                None => steps.push((step_id, text, detail)),
            }
        }
    }
    let texts: Vec<&str> = steps.iter().map(|(_, text, _)| text.as_str()).collect();
    assert_eq!(
        texts,
        ["Trace imports", "Read auth.ts", "Subagent", "Nested answer"]
    );
    assert_eq!(steps[1].2.as_deref(), Some("File missing"));
    assert!(
        !events(&out)
            .iter()
            .any(|event| matches!(event, HarnessEvent::MessageDelta { .. }))
    );
}

#[test]
pub(super) fn a_background_subagent_outlives_its_turn() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    let tool = |status: &str, background: bool| {
        let mut state = json!({"status": status, "input": {"description": "Reply with ok"},
                "metadata": {"sessionID": "child", "status": "running"}});
        if background {
            state["background"] = json!(true);
        }
        (
            "message.part.updated",
            json!({"part": {"id": "s:call", "callID": "s:call", "sessionID": "s", "type": "tool",
                "tool": "subagent", "state": state}}),
        )
    };
    feed(&mut stream, vec![tool("running", true)], &mut out);
    stream.end(Ending::Idle, &mut out);
    let backgrounds = |out: &Out| -> Vec<Vec<String>> {
        events(out)
            .into_iter()
            .filter_map(|event| match event {
                HarnessEvent::BackgroundUpdated { tasks, .. } => Some(tasks),
                _ => None,
            })
            .collect()
    };
    let [running] = backgrounds(&out).try_into().expect("one report");
    assert_eq!(running.len(), 1);
    assert!(
        matches!(out.signals.last(), Some(HarnessSignal::TurnSettled { .. })),
        "{:?}",
        out.signals
    );
    let mut later = Out::default();
    feed(&mut stream, vec![tool("completed", false)], &mut later);
    let updates: Vec<_> = events(&later)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::ToolUpdated {
                call_id, status, ..
            } => Some((call_id, status)),
            _ => None,
        })
        .collect();
    assert_eq!(
        updates,
        [("s:call".to_owned(), Some("completed".to_owned()))]
    );
    assert_eq!(backgrounds(&later), [Vec::<String>::new()]);
    feed(&mut stream, vec![tool("completed", false)], &mut later);
    assert_eq!(events(&later).len(), 2, "a finished row is updated once");
}

pub(super) fn natives(out: &Out) -> Vec<NativeAgentObservation> {
    out.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::NativeAgent(observation) => Some(observation.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn subagent_tool(status: &str, background: bool) -> (&'static str, Value) {
    let mut state = json!({"status": status,
            "input": {"description": "Reply with ok", "agent": "general"},
            "metadata": {"sessionID": "child", "status": "running"}});
    if background {
        state["background"] = json!(true);
    }
    (
        "message.part.updated",
        json!({"part": {"id": "s:call", "callID": "s:call", "sessionID": "s", "type": "tool",
            "tool": "subagent", "state": state}}),
    )
}

#[test]
pub(super) fn a_background_subagent_is_a_native_record_past_its_turn() {
    let mut stream = Stream::new("s").with_native_stop(true);
    let mut out = accepted(&mut stream, settings());
    feed(
        &mut stream,
        vec![
            (
                "session.created",
                json!({"info": {"id": "child", "parentID": "s"}}),
            ),
            subagent_tool("running", true),
        ],
        &mut out,
    );
    let [first] = natives(&out).try_into().expect("one record");
    assert_eq!(
        first,
        NativeAgentObservation {
            key: "child".into(),
            parent_key: None,
            call_id: Some("s:call".into()),
            name: Some("Reply with ok".into()),
            agent_type: Some("general".into()),
            model: None,
            effort: None,
            profile: NativeControlProfile::StopOnly,
            execution: Some(NativeExecutionObservation {
                key: "s:call".into(),
                state: NativeExecutionState::Running,
            }),
            interactions: Vec::new(),
        }
    );
    stream.end(Ending::Idle, &mut out);
    assert_eq!(natives(&out).len(), 1, "the turn's end leaves it running");

    let mut idle = Out::default();
    feed(
        &mut stream,
        vec![
            (
                "permission.asked",
                json!({"id": "per_1", "sessionID": "child", "permission": "bash",
                    "patterns": ["find /work -name '*.md' -delete"]}),
            ),
            (
                "question.asked",
                json!({"id": "frm", "sessionID": "child",
                    "questions": [{"id": "q0", "prompt": "Pick a color:"}]}),
            ),
        ],
        &mut idle,
    );
    assert!(idle.replies.is_empty(), "{:?}", idle.replies);
    assert!(idle.declined.is_empty(), "{:?}", idle.declined);
    assert!(events(&idle).is_empty(), "no root card: {:?}", idle.signals);
    let waiting = natives(&idle).pop().expect("the record shows its requests");
    assert_eq!(
        waiting
            .interactions
            .iter()
            .find(|interaction| interaction.request_id.0 == "per_1")
            .unwrap()
            .command
            .as_deref(),
        Some("find /work -name '*.md' -delete")
    );
    let asked: Vec<_> = waiting
        .interactions
        .iter()
        .map(|interaction| (interaction.request_id.0.as_str(), interaction.kind))
        .collect();
    assert_eq!(
        asked,
        [
            ("frm", NativeInteractionKind::Question),
            ("per_1", NativeInteractionKind::Approval),
        ]
    );
    assert!(stream.resolve_approval("frm", true, &mut idle).is_err());
    assert_eq!(
        stream.resolve_approval("per_1", true, &mut idle),
        Ok("once")
    );
    let questions = stream
        .resolve_question("frm", &UserQuestionReply::Skipped, &mut idle)
        .expect("the question waits");
    assert_eq!(questions.len(), 1);
    let answered = natives(&idle).pop().expect("the answers update the record");
    assert!(answered.interactions.is_empty(), "{answered:?}");

    assert_eq!(
        stream.stop_native("child", "s:other"),
        Err(NativeRefusal::Stale)
    );
    assert_eq!(
        stream.stop_native("nobody", "s:call"),
        Err(NativeRefusal::Unavailable)
    );
    assert_eq!(stream.stop_native("child", "s:call"), Ok(()));
    assert_eq!(
        stream.stop_native("child", "s:call"),
        Err(NativeRefusal::Stale)
    );
    let mut ended = Out::default();
    feed(&mut stream, vec![subagent_tool("error", false)], &mut ended);
    let [stopped] = natives(&ended).try_into().expect("one end");
    assert_eq!(
        stopped.execution.map(|execution| execution.state),
        Some(NativeExecutionState::Stopped)
    );
    assert_eq!(
        stream.stop_native("child", "s:call"),
        Err(NativeRefusal::Unavailable)
    );
    let mut repeated = Out::default();
    feed(
        &mut stream,
        vec![subagent_tool("error", false)],
        &mut repeated,
    );
    assert!(natives(&repeated).is_empty(), "{:?}", repeated.signals);
}

#[test]
pub(super) fn a_foreground_subagent_ends_with_its_turn() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    feed(
        &mut stream,
        vec![
            (
                "session.created",
                json!({"info": {"id": "child", "parentID": "s"}}),
            ),
            subagent_tool("running", false),
        ],
        &mut out,
    );
    stream.end(Ending::Failed("provider failed".into()), &mut out);
    assert!(
        natives(&out)
            .iter()
            .all(|observation| observation.profile == NativeControlProfile::ReadOnly)
    );
    let states: Vec<_> = natives(&out)
        .into_iter()
        .filter_map(|observation| observation.execution.map(|execution| execution.state))
        .collect();
    assert_eq!(
        states,
        [
            NativeExecutionState::Running,
            NativeExecutionState::Interrupted
        ]
    );
    let mut idle = Out::default();
    feed(
        &mut stream,
        vec![(
            "permission.asked",
            json!({"id": "per_1", "sessionID": "child", "permission": "bash"}),
        )],
        &mut idle,
    );
    assert_eq!(idle.replies, [("per_1".to_owned(), "reject")]);
    assert!(natives(&idle).is_empty(), "{:?}", idle.signals);
}
