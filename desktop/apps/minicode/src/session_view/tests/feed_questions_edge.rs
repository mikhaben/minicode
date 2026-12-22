use super::*;

#[gpui::test]
fn agent_questions_with_duplicate_ids_stay_sticky_when_scrolled_preserve_sender_and_errors(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(720.)));

    opened.view.update(opened.cx, |view, cx| {
        let mut blocks = Vec::new();
        for index in 0..30 {
            blocks.push(json!({
                "id": format!("u{index}"),
                "role": "user",
                "text": format!("Long history turn {index} to push tail well offscreen")
            }));
            blocks.push(json!({
                "id": format!("a{index}"),
                "role": "assistant",
                "text": format!("Assistant reply {index} with several lines of context.\nLine 2.\nLine 3.")
            }));
        }
        let snap: Result<Step<SessionTopic>, CommandError> = Ok(Step::Snapshot {
            data: serde_json::from_value(json!({
                "kind": "snapshot",
                "value": {
                    "projectId": "p",
                    "app": "minicode",
                    "revision": 1,
                    "status": "running",
                    "createdAt": 0,
                    "updatedAt": 0,
                    "session": {
                        "id": "s-1",
                        "harness": "claude",
                        "model": "",
                        "modelSettings": {},
                        "runtimeMode": "supervised",
                        "title": "Parent",
                        "cwd": "/work/atlas",
                        "busy": true,
                        "blocks": blocks
                    }
                }
            }))
            .expect("long session snapshot"),
            cursor: "c1".into(),
        });
        view.step(snap, cx);
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([
            {
                "sessionId": "agent-a",
                "relation": "child",
                "reports": true,
                "row": {
                    "projectId": "p",
                    "title": "Worker Alpha",
                    "status": "needs_input",
                    "needsInput": true,
                    "createdAt": 1,
                    "parentSessionId": "s-1"
                }
            },
            {
                "sessionId": "agent-b",
                "relation": "child",
                "reports": true,
                "row": {
                    "projectId": "p",
                    "title": "Worker Beta",
                    "status": "needs_input",
                    "needsInput": true,
                    "createdAt": 2,
                    "parentSessionId": "s-1"
                }
            }
        ]))
        .expect("watched agents");
        view.take_agent_feeds(Some(watched), None, cx);
        let dup_question = |prompt: &str| TurnRequest::Question {
            run_id: Some("run-1".into()),
            question: serde_json::from_value(json!({
                "requestId": "q-dup",
                "title": "Clarify",
                "questions": [{
                    "id": "ans",
                    "prompt": prompt,
                    "multiSelect": false,
                    "allowCustom": true,
                    "options": [{ "id": "yes", "label": "Yes" }]
                }]
            }))
            .expect("agent question"),
        };
        let approval = TurnRequest::Approval(
            minicode_app_client::rules::requests::ApprovalRequest {
                request_id: minicode_connection::minicode_protocol::sessions::RequestId(
                    "appr-a".into(),
                ),
                run_id: Some("run-1".into()),
                title: "Run cargo test".into(),
                command: Some("cargo test".into()),
                decided: None,
            },
        );
        if let Some(agent_a) = view.agent_feeds.live.get_mut("agent-a") {
            agent_a.requests = vec![approval, dup_question("Question from Alpha")];
        }
        if let Some(agent_b) = view.agent_feeds.live.get_mut("agent-b") {
            agent_b.requests = vec![dup_question("Question from Beta")];
        }
        cx.notify();
    });
    settle(opened.cx);

    opened.view.update_in(opened.cx, |view, window, cx| {
        window.focus(&view.pane_focus, cx);
    });
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(
            !state.is_following_tail(),
            "scrolling up must leave tail following"
        );
        assert_eq!(
            state.logical_scroll_top().item_ix,
            0,
            "Home must scroll to the top of the long transcript"
        );
    });

    assert!(
        opened.cx.debug_bounds(SESSION_QUESTIONS).is_some(),
        "agent questions must live in sticky session-questions even while scrolled to top"
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-card-agent:agent-a:q-dup")
            .is_some()
            && opened
                .cx
                .debug_bounds("question-from-agent:agent-a:q-dup")
                .is_some()
            && opened
                .cx
                .debug_bounds("question-card-agent:agent-b:q-dup")
                .is_none(),
        "the first agent's question shows alone with its sender attribution"
    );
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    assert!(
        opened
            .cx
            .debug_bounds("question-card-agent:agent-b:q-dup")
            .is_some()
            && opened
                .cx
                .debug_bounds("question-from-agent:agent-b:q-dup")
                .is_some(),
        "the duplicate request_id from the second agent mounts as its own request"
    );
    assert!(
        opened.cx.debug_bounds("agent-request-agent-b").is_some(),
        "question-only waiting agent keeps its agent-request selector in the sticky stack"
    );
    assert!(
        opened.cx.debug_bounds("agent-requests").is_none(),
        "tail agent approvals scroll out of view at top while agent questions remain sticky"
    );

    let from_labels: Vec<Option<String>> = opened.view.read_with(opened.cx, |view, cx| {
        view.question_forms()
            .into_iter()
            .map(|form| form.read(cx).from().map(|from| from.label.clone()))
            .collect()
    });
    assert_eq!(
        from_labels,
        vec![Some("Worker Alpha".into()), Some("Worker Beta".into())]
    );

    click(opened.cx, crate::question_form::QUESTION_QUEUE_PREVIOUS);
    opened.view.update(opened.cx, |view, cx| {
        view.request_failed(Some("agent-a"), "q-dup", "Agent A timeout".into(), cx);
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("question-error-agent:agent-a:q-dup")
            .is_some(),
        "agent question error must render on its own sticky question card"
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-error-agent:agent-b:q-dup")
            .is_none(),
        "duplicate request_id on agent-b must not inherit agent-a's error"
    );
    let errors: Vec<Option<String>> = opened.view.read_with(opened.cx, |view, cx| {
        view.question_forms()
            .into_iter()
            .map(|form| form.read(cx).error().map(str::to_owned))
            .collect()
    });
    assert_eq!(errors, vec![Some("Agent A timeout".into()), None]);

    click(opened.cx, "question-collapse-agent:agent-a:q-dup");
    settle(opened.cx);
    let collapsed: Vec<bool> = opened.view.read_with(opened.cx, |view, cx| {
        view.question_forms()
            .into_iter()
            .map(|form| form.read(cx).is_collapsed())
            .collect()
    });
    assert_eq!(
        collapsed,
        vec![true, false],
        "collapsing agent-a's duplicate-id question must leave agent-b expanded"
    );

    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx);
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("agent-requests").is_some()
            && opened.cx.debug_bounds("agent-request-agent-a").is_some(),
        "agent approvals remain in the feed tail"
    );
}

#[gpui::test]
fn long_multiline_decision_and_free_text_remain_scrollable_and_submittable_in_short_window(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(520.), px(440.)));
    opened.cx.update(|window, cx| window.bounds_changed(cx));

    let recorder = PinRecorder::default();
    let calls = recorder.calls.clone();
    let long_lines = (1..=30)
        .map(|i| format!("Line {i:02}: detail item"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(long_lines.chars().count() <= 1_000);

    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(recorder.clone()));
            pins.apply(
                vec![note(
                    "d-long",
                    "decision",
                    "open",
                    json!({ "text": long_lines }),
                )],
                cx,
            );
        });
    });
    settle(opened.cx);

    let options_box = opened
        .cx
        .debug_bounds("question-options")
        .expect("options scroll area must exist");
    assert!(
        options_box.size.height >= px(48.),
        "30-line prompt must not starve question-options to zero height: {options_box:?}"
    );
    opened.cx.simulate_event(gpui::ScrollWheelEvent {
        position: options_box.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-10_000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    settle(opened.cx);

    let approve = opened
        .cx
        .debug_bounds("question-option-sticky-note:d-long-approve")
        .expect("Approve option must be reachable after scrolling");
    assert!(
        approve.bottom() <= options_box.bottom() + px(2.)
            && approve.top() >= options_box.top() - px(2.),
        "Approve option must lie inside visible options viewport: approve={approve:?} box={options_box:?}"
    );
    click(opened.cx, "question-option-sticky-note:d-long-approve");
    click(opened.cx, "question-continue-sticky-note:d-long");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "d-long".into(),
            action: PinAction::Approve,
            text: None,
            choices: Vec::new(),
        })
    );

    opened.view.update(opened.cx, |view, cx| {
        view.pins.update(cx, |pins, cx| {
            pins.apply(
                vec![note(
                    "q-long-free",
                    "question",
                    "open",
                    json!({ "text": long_lines }),
                )],
                cx,
            );
        });
    });
    settle(opened.cx);

    let answer_box = opened
        .cx
        .debug_bounds("question-answer")
        .expect("free-text answer scroll area must exist");
    assert!(
        answer_box.size.height >= px(48.),
        "30-line prompt must not starve free-text answer area: {answer_box:?}"
    );
    opened.cx.simulate_event(gpui::ScrollWheelEvent {
        position: answer_box.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-10_000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    settle(opened.cx);
    let field_box = opened
        .cx
        .debug_bounds("question-other-field-sticky-note:q-long-free")
        .expect("free-text input must be reachable after scrolling");
    assert!(
        field_box.bottom() <= answer_box.bottom() + px(2.),
        "free-text input must scroll into visible viewport: field={field_box:?} box={answer_box:?}"
    );
    click(opened.cx, "question-other-field-sticky-note:q-long-free");
    opened.cx.simulate_input("Ship after soak");
    settle(opened.cx);
    click(opened.cx, "question-continue-sticky-note:q-long-free");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-long-free".into(),
            action: PinAction::Answer,
            text: Some("Ship after soak".into()),
            choices: Vec::new(),
        })
    );
}

#[gpui::test]
fn literal_other_sticky_choice_submits_directly_while_custom_answer_stays_separate(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(900.)));

    let recorder = PinRecorder::default();
    let calls = recorder.calls.clone();

    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(recorder.clone()));
            pins.apply(
                vec![note(
                    "q-other",
                    "question",
                    "open",
                    json!({
                        "text": "Pick a category",
                        "choices": ["Keep it", "Other"]
                    }),
                )],
                cx,
            );
        });
    });
    settle(opened.cx);

    assert!(
        opened
            .cx
            .debug_bounds("question-option-sticky-note:q-other-choice-1")
            .is_some()
            && opened
                .cx
                .debug_bounds("question-option-sticky-note:q-other-__custom__")
                .is_some(),
        "literal Other choice and synthetic custom option must both render distinctly"
    );

    click(opened.cx, "question-option-sticky-note:q-other-choice-1");
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("question-other-field-sticky-note:q-other")
            .is_none(),
        "selecting literal Other choice must not require opening the custom text field"
    );
    click(opened.cx, "question-continue-sticky-note:q-other");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-other".into(),
            action: PinAction::Answer,
            text: None,
            choices: vec!["Other".into()],
        })
    );

    click(opened.cx, "question-option-sticky-note:q-other-__custom__");
    settle(opened.cx);
    opened.cx.simulate_input("Written custom reply");
    settle(opened.cx);
    click(opened.cx, "question-continue-sticky-note:q-other");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-other".into(),
            action: PinAction::Answer,
            text: Some("Written custom reply".into()),
            choices: Vec::new(),
        })
    );
}

fn scroll_stack_until_visible(
    cx: &mut gpui::VisualTestContext,
    selector: &'static str,
) -> gpui::Bounds<gpui::Pixels> {
    let visible = |cx: &mut gpui::VisualTestContext| {
        let stack = cx.debug_bounds(SESSION_QUESTIONS)?;
        let target = cx.debug_bounds(selector)?;
        (target.top() >= stack.top() - px(1.) && target.bottom() <= stack.bottom() + px(1.))
            .then_some(target)
    };
    if let Some(bounds) = visible(cx) {
        return bounds;
    }
    let stack = cx
        .debug_bounds(SESSION_QUESTIONS)
        .expect("sticky questions stack");
    for (delta, steps) in [(-36., 24), (36., 24), (-12., 72)] {
        for _ in 0..steps {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: stack.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(delta))),
                modifiers: gpui::Modifiers::none(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            settle(cx);
            if let Some(bounds) = visible(cx) {
                return bounds;
            }
        }
    }
    panic!(
        "{selector} never scrolled into visible {SESSION_QUESTIONS} viewport: stack={:?} target={:?}",
        cx.debug_bounds(SESSION_QUESTIONS),
        cx.debug_bounds(selector)
    );
}

#[gpui::test]
fn queued_questions_above_eight_line_draft_keep_answer_areas_reachable_and_preserve_draft(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(520.), px(440.)));
    opened.cx.update(|window, cx| window.bounds_changed(cx));

    let eight_line_draft = (1..=8)
        .map(|line| format!("Draft line {line}: keep this unsent note intact"))
        .collect::<Vec<_>>()
        .join("\n");
    let recorder = PinRecorder::default();
    let calls = recorder.calls.clone();

    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.composer.update(cx, |composer, cx| {
            composer.set_text(&eight_line_draft, cx);
        });
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([
            {
                "sessionId": "agent-a",
                "relation": "child",
                "reports": true,
                "row": {
                    "projectId": "p",
                    "title": "Worker Alpha",
                    "status": "needs_input",
                    "needsInput": true,
                    "createdAt": 1,
                    "parentSessionId": "s-1"
                }
            }
        ]))
        .expect("watched agent");
        view.take_agent_feeds(Some(watched), None, cx);
        if let Some(agent_a) = view.agent_feeds.live.get_mut("agent-a") {
            agent_a.requests = vec![TurnRequest::Question {
                run_id: Some("run-1".into()),
                question: serde_json::from_value(json!({
                    "requestId": "agent-q1",
                    "title": "Deploy choice",
                    "questions": [{
                        "id": "plan",
                        "prompt": "Choose rollout strategy for worker alpha",
                        "multiSelect": false,
                        "allowCustom": true,
                        "options": [
                            { "id": "keep", "label": "Keep plan" },
                            { "id": "switch", "label": "Switch plan" }
                        ]
                    }]
                }))
                .expect("agent question"),
            }];
        }
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(recorder.clone()));
            pins.apply(
                vec![note(
                    "q-free",
                    "question",
                    "open",
                    json!({ "text": "Why should we switch?" }),
                )],
                cx,
            );
        });
        cx.notify();
    });
    settle(opened.cx);

    let agent_answers = Rc::new(RefCell::new(Vec::new()));
    let heard = agent_answers.clone();
    opened.view.update(opened.cx, |view, cx| {
        let forms = view.question_forms();
        assert_eq!(
            forms.len(),
            2,
            "expected attributed agent + sticky free-text"
        );
        cx.subscribe(
            &forms[0],
            move |_, _, event: &crate::question_form::QuestionFormEvent, _| {
                if let crate::question_form::QuestionFormEvent::Answer(answer) = event {
                    heard.borrow_mut().push(answer.clone());
                }
            },
        )
        .detach();
    });

    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("session dock");
    let feed = opened
        .cx
        .debug_bounds("session-feed")
        .expect("session feed");
    let stack = opened
        .cx
        .debug_bounds(SESSION_QUESTIONS)
        .expect("sticky questions stack");
    assert!(
        dock.bottom() <= px(441.),
        "composer dock with 8-line draft must stay inside short 440px viewport: {dock:?}"
    );
    assert!(
        feed.size.height >= px(24.),
        "outer stack cap must preserve visible feed room above stacked questions: {feed:?}"
    );
    assert!(
        stack.bottom() < dock.bottom() - px(40.),
        "the shown request ends above the 8-line draft's composer: questions={stack:?} dock={dock:?}"
    );

    let options_box = opened
        .cx
        .debug_bounds("question-options")
        .expect("attributed agent options scroll area must exist");
    assert!(
        options_box.size.height >= px(40.),
        "stacked attributed agent card must not clip question-options to zero height: {options_box:?}"
    );

    let switch_bounds =
        scroll_stack_until_visible(opened.cx, "question-option-agent:agent-a:agent-q1-switch");
    opened
        .cx
        .simulate_click(switch_bounds.center(), gpui::Modifiers::none());
    settle(opened.cx);
    let continue_bounds =
        scroll_stack_until_visible(opened.cx, "question-continue-agent:agent-a:agent-q1");
    opened
        .cx
        .simulate_click(continue_bounds.center(), gpui::Modifiers::none());
    settle(opened.cx);
    assert!(
        matches!(
            agent_answers.borrow().last(),
            Some(minicode_app_client::rules::questions::QuestionAnswer::Answered { answers, .. })
                if answers.get("plan").is_some_and(|ids| ids == &vec!["switch".to_owned()])
        ),
        "attributed agent option must submit via real pointer clicks: {:?}",
        agent_answers.borrow()
    );

    let arrow = scroll_stack_until_visible(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    opened
        .cx
        .simulate_click(arrow.center(), gpui::Modifiers::none());
    settle(opened.cx);
    let field_bounds =
        scroll_stack_until_visible(opened.cx, "question-other-field-sticky-note:q-free");
    let answer_box = opened
        .cx
        .debug_bounds("question-answer")
        .expect("second stacked free-text card answer box must exist");
    assert!(
        answer_box.size.height >= px(40.),
        "second stacked free-text card must not clip question-answer: {answer_box:?}"
    );
    opened
        .cx
        .simulate_click(field_bounds.center(), gpui::Modifiers::none());
    settle(opened.cx);
    opened.cx.simulate_input("Both expanded reply");
    settle(opened.cx);
    let submit_bounds =
        scroll_stack_until_visible(opened.cx, "question-continue-sticky-note:q-free");
    opened
        .cx
        .simulate_click(submit_bounds.center(), gpui::Modifiers::none());
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-free".into(),
            action: PinAction::Answer,
            text: Some("Both expanded reply".into()),
            choices: Vec::new(),
        })
    );

    opened.view.update(opened.cx, |view, cx| {
        view.pins.update(cx, |pins, cx| {
            pins.apply(
                vec![note(
                    "q-free-mixed",
                    "question",
                    "open",
                    json!({ "text": "Second question with agent collapsed?" }),
                )],
                cx,
            );
        });
    });
    settle(opened.cx);

    let arrow =
        scroll_stack_until_visible(opened.cx, crate::question_form::QUESTION_QUEUE_PREVIOUS);
    opened
        .cx
        .simulate_click(arrow.center(), gpui::Modifiers::none());
    settle(opened.cx);
    let collapse_bounds =
        scroll_stack_until_visible(opened.cx, "question-collapse-agent:agent-a:agent-q1");
    opened
        .cx
        .simulate_click(collapse_bounds.center(), gpui::Modifiers::none());
    settle(opened.cx);
    let collapsed: Vec<bool> = opened.view.read_with(opened.cx, |view, cx| {
        view.question_forms()
            .into_iter()
            .map(|form| form.read(cx).is_collapsed())
            .collect()
    });
    assert_eq!(
        collapsed,
        vec![true, false],
        "mixed collapsed agent + expanded free-text card must keep independent collapse states"
    );

    let arrow = scroll_stack_until_visible(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    opened
        .cx
        .simulate_click(arrow.center(), gpui::Modifiers::none());
    settle(opened.cx);
    let mixed_field =
        scroll_stack_until_visible(opened.cx, "question-other-field-sticky-note:q-free-mixed");
    let mixed_answer_box = opened
        .cx
        .debug_bounds("question-answer")
        .expect("expanded card in mixed stack must keep question-answer");
    assert!(
        mixed_answer_box.size.height >= px(40.),
        "mixed collapsed/expanded stack must not clip expanded card body: {mixed_answer_box:?}"
    );
    opened
        .cx
        .simulate_click(mixed_field.center(), gpui::Modifiers::none());
    settle(opened.cx);
    opened.cx.simulate_input("Mixed stack reply");
    settle(opened.cx);
    let mixed_submit =
        scroll_stack_until_visible(opened.cx, "question-continue-sticky-note:q-free-mixed");
    opened
        .cx
        .simulate_click(mixed_submit.center(), gpui::Modifiers::none());
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-free-mixed".into(),
            action: PinAction::Answer,
            text: Some("Mixed stack reply".into()),
            choices: Vec::new(),
        })
    );

    let remaining_draft = opened.view.read_with(opened.cx, |view, cx| {
        view.composer.read(cx).field().read(cx).text().to_owned()
    });
    assert_eq!(
        remaining_draft, eight_line_draft,
        "unsent 8-line composer draft must remain completely intact"
    );
}
