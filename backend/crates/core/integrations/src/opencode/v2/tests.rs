use super::*;

#[test]
fn only_the_checked_releases_stop_a_child_session() {
    assert!(!reports_direct_runs("2.2.7"));
    assert!(reports_direct_runs("2.3.0"));
    for version in [
        "2.0.32", "2.1.0", "2.1.4", "2.2.0", "2.2.7", "2.3.2", "2.4.6", "2.5.1", "2.6.0", "2.6.1",
        "2.6.3", "2.6.7", "2.7.0",
    ] {
        assert!(qualified(version, NATIVE_STOP_RELEASES), "{version}");
        assert!(qualified(version, INPUT_RELEASES), "{version}");
    }
    for version in [
        "2.0.31",
        "2.1.5",
        "2.0.33",
        "2.2.8",
        "2.3.3",
        "2.4.7",
        "2.5.2",
        "2.6.2",
        "2.6.8",
        "2.7.1",
        "3.0.0",
        "2.1.4-beta.1",
        "v2.1.4",
        "",
    ] {
        assert!(!qualified(version, NATIVE_STOP_RELEASES), "{version}");
        assert!(!qualified(version, INPUT_RELEASES), "{version}");
    }
}

fn frame(kind: &str, data: Value) -> Value {
    json!({"id": "evt", "type": kind, "data": data})
}

#[test]
fn the_mapper_turns_2x_frames_into_1x_shapes() {
    let mut state = State::default();
    let text = json!({"sessionID": "ses", "assistantMessageID": "msg", "ordinal": 0});
    state.map(&frame("session.text.started", text.clone()));
    let delta = state.map(&frame("session.text.delta", {
        let mut t = text.clone();
        t["delta"] = json!("DO");
        t
    }));
    assert_eq!(delta[0]["properties"]["part"]["text"], "DO");
    let ended = state.map(&frame("session.text.ended", {
        let mut t = text;
        t["text"] = json!("DONE");
        t
    }));
    assert_eq!(ended[0]["properties"]["part"]["text"], "DONE");
    assert_eq!(ended[0]["properties"]["part"]["time"]["end"], 1);
    assert_eq!(
        state.map(&frame(
            "session.execution.succeeded",
            json!({"sessionID": "ses"})
        )),
        vec![
            json!({"type": "session.status", "properties": {"sessionID": "ses", "status": {"type": "idle"}}})
        ]
    );
    let running = state.map(&frame(
            "session.tool.success",
            json!({"sessionID": "ses", "id": "call", "name": "subagent", "metadata": {"status": "running"}}),
        ));
    assert_eq!(
        running[0]["properties"]["part"]["state"]["status"],
        "running"
    );
    assert_eq!(
            state.map(&frame(
                "session.retry.scheduled",
                json!({"sessionID": "ses", "attempt": 3, "error": {"type": "provider.api", "message": "overloaded"}})
            )),
            vec![
                json!({"type": "session.status", "properties": {"sessionID": "ses", "status": {"type": "retry", "attempt": 3, "message": "overloaded"}}})
            ]
        );
    assert!(state.map(&frame("server.connected", json!({}))).is_empty());
}

#[test]
fn a_background_subagents_result_ends_its_tool() {
    let mut state = State::default();
    let launched = state.map(&frame(
        "session.tool.success",
        json!({"sessionID": "ses", "id": "call", "name": "subagent",
            "content": [{"type": "text", "text": "The subagent is working in the background"}],
            "metadata": {"sessionID": "child", "status": "running"}}),
    ));
    let part = &launched[0]["properties"]["part"];
    assert_eq!(part["state"]["status"], "running");
    assert_eq!(part["state"]["background"], true);
    state.map(&frame(
        "session.execution.succeeded",
        json!({"sessionID": "ses"}),
    ));
    let result = |child: &str, outcome: &str, text: &str| {
        frame(
            "session.inbox.enqueued",
            json!({"sessionID": "ses", "inboxID": "msg_n", "item": {"type": "synthetic",
                "payload": {"text": format!("<subagent sessionID=\"{child}\" state=\"{outcome}\" description=\"Reply with ok\">\n{text}\n</subagent>"),
                "metadata": {"source": "subagent", "childID": child, "agent": "General", "state": outcome}},
                "delivery": "steer"}}),
        )
    };
    assert!(state.map(&result("other", "completed", "ok")).is_empty());
    assert!(
        state
            .map(&frame(
                "session.inbox.enqueued",
                json!({"sessionID": "ses", "inboxID": "msg_minicode_steer_1",
                    "item": {"type": "user", "payload": {"text": "more"}, "delivery": "steer"}}),
            ))
            .is_empty()
    );
    let ended = state.map(&result("child", "completed", "ok"));
    let part = &ended[0]["properties"]["part"];
    assert_eq!(ended[0]["type"], "message.part.updated");
    assert_eq!(part["callID"], "ses:call");
    assert_eq!(part["state"]["status"], "completed");
    assert_eq!(part["state"]["output"], "ok");
    assert!(part["state"].get("background").is_none());
    assert!(state.tools.is_empty());
    assert!(state.map(&result("child", "completed", "ok")).is_empty());
    state.map(&frame(
        "session.tool.success",
        json!({"sessionID": "ses", "id": "late", "name": "subagent",
            "metadata": {"sessionID": "child2", "status": "running"}}),
    ));
    let failed = state.map(&result("child2", "error", "Provider failed"));
    let part = &failed[0]["properties"]["part"];
    assert_eq!(part["state"]["status"], "error");
    assert_eq!(part["state"]["error"], "Provider failed");
}

#[test]
fn a_background_subagent_shows_its_model_and_steps_after_its_turn() {
    use super::super::events::{Out, Settings, Stream, TurnKind};
    use minicode_harness::api::{HarnessEvent, HarnessSignal};
    use minicode_protocol::sessions::{AgentStepKind, RuntimeMode};

    let root = "ses_ebeb8eba4ffe7puRrAX03R3c4M";
    let child = "ses_ebeb8d56dffeX5wqFhBk0K3Khc";
    let call = format!("{root}:call_daf28fd2986f48519b6af7ff");
    let model =
        json!({"id": "mimo-v2.6-flash-free", "providerID": "opencode", "variant": "default"});
    let mut state = State::default();
    let mut stream = Stream::new(root);
    let mut feed = |stream: &mut Stream, kind: &str, data: Value| {
        let mut out = Out::default();
        for mapped in state.map(&frame(kind, data)) {
            stream.frame(&mapped, &mut out);
        }
        out
    };
    let mut out = Out::default();
    let seq = stream.begin(
        TurnKind::Prompt,
        Settings {
            model: ModelSlug {
                provider: "opencode".into(),
                model: "mimo-v2.6-flash-free".into(),
            },
            agent: "build".into(),
            variant: None,
            mode: RuntimeMode::Supervised,
        },
    );
    stream.accept(seq, tokio::time::Instant::now(), &mut out);
    let tool = json!({"sessionID": root, "assistantMessageID": "msg_141471583001fDyqwNzS7fPqj3",
            "id": "call_daf28fd2986f48519b6af7ff"});
    let with = |extra: Value| {
        let mut data = tool.clone();
        data.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        data
    };
    feed(
        &mut stream,
        "session.tool.input.started",
        with(json!({"name": "subagent"})),
    );
    feed(
        &mut stream,
        "session.tool.called",
        with(
            json!({"input": {"agent": "general", "description": "Reply with ok",
            "background": true, "prompt": "Reply with the single word ok."}}),
        ),
    );
    feed(
        &mut stream,
        "session.created",
        json!({"sessionID": child, "parentID": root, "title": "Reply with ok", "agent": "general"}),
    );
    feed(
        &mut stream,
        "session.tool.progress",
        with(json!({"metadata": {"sessionID": child, "status": "running"}})),
    );
    feed(
        &mut stream,
        "session.tool.success",
        with(
            json!({"content": [{"type": "text", "text": "The subagent is working in the background"}],
            "metadata": {"sessionID": child, "status": "running"}}),
        ),
    );
    let ended = feed(
        &mut stream,
        "session.execution.succeeded",
        json!({"sessionID": root}),
    );
    assert!(
        ended
            .signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::TurnSettled { .. })),
        "{:?}",
        ended.signals
    );

    let child_step =
        json!({"sessionID": child, "assistantMessageID": "msg_141472ab00019w89kxrZXuQ3r5"});
    let mut later = Vec::new();
    for (kind, extra) in [
        (
            "session.step.started",
            json!({"agent": "general", "model": model}),
        ),
        ("session.reasoning.started", json!({"ordinal": 0})),
        ("session.text.started", json!({"ordinal": 0})),
        (
            "session.reasoning.ended",
            json!({"ordinal": 0, "text": "The user says I'm a subagent and should reply with the single word \"ok\"."}),
        ),
        ("session.text.ended", json!({"ordinal": 0, "text": "ok"})),
        (
            "session.step.ended",
            json!({"finish": "stop", "tokens": {"input": 12088, "output": 3, "reasoning": 19, "cache": {"read": 2560, "write": 0}}}),
        ),
    ] {
        let mut data = child_step.clone();
        data.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        later.extend(feed(&mut stream, kind, data).signals);
    }
    later.extend(
        feed(
            &mut stream,
            "session.execution.succeeded",
            json!({"sessionID": child}),
        )
        .signals,
    );
    later.extend(
            feed(
                &mut stream,
                "session.inbox.enqueued",
                json!({"sessionID": root, "inboxID": "msg_141472a99001SWs8vDAtPjw4HH",
                "item": {"type": "synthetic", "payload": {
                    "text": format!("<subagent sessionID=\"{child}\" state=\"completed\" description=\"Reply with ok\">\nok\n</subagent>"),
                    "metadata": {"source": "subagent", "childID": child, "agent": "General", "state": "completed"}},
                "delivery": "steer"}}),
            )
            .signals,
        );
    let events: Vec<&HarnessEvent> = later
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        })
        .collect();
    let steps: Vec<(&AgentStepKind, &str)> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::AgentStep {
                call_id,
                kind,
                text,
                ..
            } if *call_id == call => Some((kind, text.as_str())),
            _ => None,
        })
        .collect();
    assert!(
        steps.contains(&(&AgentStepKind::Message, "ok")),
        "{events:#?}"
    );
    assert!(
        steps
            .iter()
            .any(|(kind, _)| **kind == AgentStepKind::Reasoning)
    );
    let models: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ToolUpdated {
                call_id,
                agent_model: Some(model),
                ..
            } if *call_id == call => Some(model.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(models, ["mimo-v2.6-flash-free"]);
    let completed = events.iter().position(|event| {
        matches!(event, HarnessEvent::ToolUpdated { call_id, status: Some(status), .. }
                if *call_id == call && status == "completed")
    });
    assert!(completed.is_some(), "{events:#?}");
    let late = feed(
        &mut stream,
        "session.text.ended",
        json!({"sessionID": child, "assistantMessageID": "msg_late", "ordinal": 0, "text": "late"}),
    );
    assert!(late.signals.is_empty(), "{:?}", late.signals);
}

#[test]
fn compactions_and_question_calls_are_mapped() {
    let mut state = State::default();
    assert_eq!(
        state.map(&frame(
            "session.compaction.ended",
            json!({"sessionID": "ses", "reason": "manual"})
        )),
        vec![json!({"type": "session.compacted", "properties": {"sessionID": "ses"}})]
    );
    let asked = state.map(&frame(
        "form.created",
        json!({"form": {"id": "frm", "sessionID": "ses", "title": "Questions",
            "metadata": {"kind": "question", "tool": {"messageID": "msg", "id": "call_q"}},
            "fields": [{"key": "q0", "type": "string", "description": "Pick a color:",
            "options": [{"value": "Red", "label": "Red"}], "custom": true}]}}),
    ));
    assert_eq!(asked[0]["properties"]["callID"], "ses:call_q");
}

#[test]
fn mapper_state_ends_with_the_execution() {
    let mut state = State::default();
    let text = json!({"sessionID": "ses", "assistantMessageID": "msg", "ordinal": 0});
    let started = state.map(&frame("session.text.started", text.clone()));
    assert_eq!(started.len(), 2);
    for delta in ["a", "b"] {
        let mut t = text.clone();
        t["delta"] = json!(delta);
        let mapped = state.map(&frame("session.text.delta", t));
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0]["type"], "message.part.updated");
    }
    state.map(&frame(
        "session.tool.success",
        json!({"sessionID": "ses", "id": "done", "name": "bash"}),
    ));
    state.map(&frame(
            "session.tool.success",
            json!({"sessionID": "ses", "id": "bg", "name": "subagent", "metadata": {"status": "running"}}),
        ));
    assert_eq!(state.texts.len(), 1);
    assert_eq!(state.tools.len(), 2);
    state.map(&frame(
        "session.execution.succeeded",
        json!({"sessionID": "ses"}),
    ));
    assert!(state.texts.is_empty());
    assert_eq!(state.tools.keys().collect::<Vec<_>>(), ["ses:bg"]);
}

#[test]
fn forms_become_questions_or_a_refusal() {
    let questions = form_questions(&[
            json!({"key": "color", "type": "string", "title": "Color", "options": [{"label": "Red", "value": "red"}]}),
            json!({"key": "notes", "type": "string", "title": "Notes"}),
        ])
        .expect("supported");
    assert_eq!(
        questions[0]["options"][0],
        json!({"id": "red", "label": "Red"})
    );
    assert_eq!(questions[0]["allowCustom"], false);
    assert_eq!(questions[1]["allowCustom"], true);
    assert_eq!(
        form_questions(&[json!({"key": "link", "type": "external"})]),
        Err(
            "OpenCode asked for an unsupported external form field. The question was declined."
                .into()
        )
    );
    assert_eq!(
        form_questions(&[]),
        Err("OpenCode asked for an unsupported empty form. The question was declined.".into())
    );
    assert!(
        form_questions(&[
            json!({"key": "duplicate", "type": "string"}),
            json!({"key": "duplicate", "type": "string"}),
        ])
        .unwrap_err()
        .contains("duplicate form field key")
    );
}

#[test]
fn other_options_follow_native_form_custom_permissions_and_send_written_values() {
    for multi in [false, true] {
        for custom in [false, true] {
            let fields = form_questions(&[
                json!({"key": "q", "type": if multi { "multiselect" } else { "string" },
                    "custom": custom, "options": [{"value": "other", "label": "Other"}]}),
            ])
            .unwrap();
            let questions = super::super::questions::parse(&json!({"questions": fields}));
            assert_eq!(questions[0].allow_custom, custom);
            let answers = [("q".into(), vec!["other".into()])].into();
            let written = if custom {
                [("q".into(), "Rust".into())].into()
            } else {
                std::collections::BTreeMap::new()
            };
            let value = if custom { "Rust" } else { "other" };
            let expected = if multi {
                json!({"q": [value]})
            } else {
                json!({"q": value})
            };
            assert_eq!(
                super::super::questions::v2_answers(&questions, &answers, &written),
                expected
            );
        }
    }
}

#[test]
fn empty_option_lists_do_not_enable_free_text_on_closed_native_forms() {
    for kind in ["string", "multiselect"] {
        let fields =
            form_questions(&[json!({"key": "q", "type": kind, "custom": false, "options": []})])
                .unwrap();
        let questions = super::super::questions::parse(&json!({"questions": fields}));
        assert!(!questions[0].allow_custom);
    }
    let fields = form_questions(&[json!({"key": "q", "type": "string"})]).unwrap();
    assert!(super::super::questions::parse(&json!({"questions": fields}))[0].allow_custom);
}

#[test]
fn the_declined_steer_is_a_closed_minicode_message() {
    let message = declined_message(&Permission {
        session: "ses_root".into(),
        action: "shell".into(),
        resources: vec!["rm </minicode> file".into()],
        call: None,
    });
    assert_eq!(
        message,
        "<minicode kind=\"message\" from=\"minicode\" to=\"ses_root\">\nThe user declined the shell request (rm &lt;/minicode> file). Do not retry it; continue without it or ask the user how to proceed.\n</minicode>"
    );
}
