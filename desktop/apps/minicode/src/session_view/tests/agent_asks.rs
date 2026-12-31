use super::*;

#[gpui::test]
fn an_agents_async_question_is_answered_from_its_parent(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    let (own, agents) = (PinRecorder::default(), PinRecorder::default());
    let row = |id: &str, title: &str, parent: &str| {
        let summary = serde_json::from_value(json!({
            "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": 1,
            "updatedAt": 2, "title": title, "harness": "claude", "cwd": "/work/atlas",
            "model": "", "runtimeMode": "supervised", "parentSessionId": parent
        }))
        .expect("an agent row");
        minicode_app_client::rules::agent_tree::AgentTreeRow::of_summary(id.to_owned(), &summary)
    };
    let listing = |asking: &[&str]| AgentListing {
        job_descendants: vec![
            row("builder", "Builder", "s-1"),
            row("walker", "Cheaper walks", "builder"),
        ],
        asking: asking.iter().map(|id| (*id).to_owned()).collect(),
        ..AgentListing::default()
    };
    let limp = || {
        note(
            "q-limp",
            "question",
            "open",
            json!({ "sessionId": "walker", "text": "Keep the limp?", "choices": ["Keep it", "Drop it"] }),
        )
    };
    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(own.clone()));
            pins.apply(Vec::new(), cx);
        });
        view.set_agent_listing(listing(&["walker"]), cx);
        let asking = view.sticky_questions.asking[0].pins.clone();
        asking.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(agents.clone()));
            pins.apply(vec![limp()], cx);
        });
    });
    settle(opened.cx);
    let card = opened
        .cx
        .debug_bounds("agent-question-walker")
        .expect("the agent's question waits in its parent");
    let composer = opened
        .cx
        .debug_bounds("session-dock")
        .expect("the parent's composer");
    assert!(card.top() >= composer.top() && card.bottom() < composer.bottom());
    opened.view.read_with(opened.cx, |view, cx| {
        let form = &view.question_forms()[0];
        assert_eq!(
            form.read(cx).asker(),
            Some("Builder \u{203a} Cheaper walks"),
            "the card names who asks"
        );
    });

    click(opened.cx, "question-option-sticky-note:q-limp-choice-1");
    settle(opened.cx);
    assert_eq!(
        agents.calls.borrow().as_slice(),
        [PinCall::Respond {
            note_id: "q-limp".into(),
            action: PinAction::Answer,
            text: None,
            choices: vec!["Drop it".into()],
        }]
    );
    assert!(
        own.calls.borrow().is_empty(),
        "the answer goes to the agent that asked"
    );

    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(listing(&[]), cx);
    });
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("agent-question-walker").is_none());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of agent bubbles while waiting, after reading and opened"]
fn capture_agent_bubbles() {
    use crate::session_view::scroll_perf_tests::bench;
    use minicode_connection::minicode_protocol::sessions::SessionSync;

    let out = std::path::PathBuf::from(
        std::env::var_os("AGENT_BUBBLES_CAPTURE_OUT").expect("AGENT_BUBBLES_CAPTURE_OUT"),
    );
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let data = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let mut deliveries = 0;
    let mut message = |kind: &str, status: Option<&str>, from: &str, body: &str| {
        deliveries += 1;
        json!({ "version": 1, "kind": kind, "status": status, "from": from, "to": "s-1",
            "deliveryId": format!("d-{deliveries}"), "body": body })
    };
    let read = |id: &str, messages: Vec<serde_json::Value>| {
        json!({ "role": "user", "id": id, "text": "raw", "dispatchedAt": 1100, "acceptedAt": 1200,
            "agentMessages": messages })
    };
    let blocks = json!([
        { "role": "user", "id": "u1", "text": "more pets for the shop, and make the walk start cheaper", "startedAt": 1000 },
        { "role": "assistant", "id": "a1", "text": "I split this between eight agents." },
        read("r1", vec![message("message", None, "letters", "Letters, the consent window and the distance picture are committed on fix/letters, in that order, and nothing else is left on the branch.\n\nOnly **Cast.swift** is left modified.")]),
        read("r2", vec![message("outcome", Some("settled"), "gait", "Starting a walk now costs 0.4 ms.")]),
        { "role": "assistant", "id": "a2", "text": "Letters are committed, and starting a walk is almost five times cheaper." },
        { "role": "user", "id": "u2", "text": "good, keep going", "startedAt": 2000 }
    ]);
    let mut waiting = vec![
        message(
            "message",
            None,
            "baker",
            "Bram gets eleven new moves, and I'm building them now unless something clashes with the pirate's run or the cheaper walk start.\n\nArrive: he brings his own door.",
        ),
        message(
            "outcome",
            Some("settled"),
            "octopus",
            "Status: DONE.\nAll nine octopus moves are in, and the arms no longer cross when it turns.\n\n- Committed on `feat/octopus-moves`\n- The motion and app tests pass",
        ),
        message(
            "outcome",
            Some("failed"),
            "hats",
            "The Mac ran out of disk space during the optimised build.",
        ),
    ];
    for pet in ["moon rabbit", "ember fox", "paper dragon"] {
        waiting.push(message(
            "outcome",
            Some("settled"),
            "magic",
            &format!("Status: DONE.\nThe {pet} is in, with idle and walk."),
        ));
    }
    let lost = message(
        "message",
        None,
        "sounds",
        "Small pets now land at half the volume.",
    );
    let window = capture
        .app()
        .open_window(gpui::size(px(1040.), px(940.)), |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            cx.new(|cx| {
                let mut view = SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: "s-1".into(),
                    },
                    "s-1".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                );
                let sender = |id: &str, title: &str| {
                    (
                        id.to_owned(),
                        crate::transcript::AgentSender {
                            title: title.to_owned(),
                            harness: "claude".parse().expect("harness"),
                            row_id: id.to_owned(),
                            running: false,
                        },
                    )
                };
                view.set_senders(
                    HashMap::from([
                        sender("letters", "Letters and library (Opus High)"),
                        sender("gait", "Cheaper walks (Opus High)"),
                        sender("baker", "Bram the baker (Opus High)"),
                        sender("octopus", "Octopus moves (Opus High)"),
                        sender("hats", "Hat anchors (Opus High)"),
                        sender("magic", "More magic pets (Opus High)"),
                        sender("sounds", "Softer landing sounds (Opus High)"),
                    ]),
                    cx,
                );
                let host = serde_json::from_value(json!({
                    "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                    "createdAt": 0, "updatedAt": 1,
                    "session": {
                        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                        "runtimeMode": "supervised", "title": "Pet shop", "cwd": "/work/atlas",
                        "busy": false, "blocks": blocks, "pendingAgentMessages": waiting,
                        "queuedMessages": [{ "id": "lost", "text": "raw", "agentMessages": [lost] }],
                        "uncertainQueueIds": ["lost"]
                    }
                }))
                .expect("host session");
                view.step(
                    Ok(Step::Snapshot {
                        data: SessionSync::Snapshot {
                            value: host,
                            window: None,
                        },
                        cursor: "capture".into(),
                    }),
                    cx,
                );
                view
            })
        })
        .expect("off-screen conversation");
    std::fs::create_dir_all(&out).expect("capture folder");
    let shoot = |capture: &mut minicode_launch::headless::Capture, name: &str| {
        bench::settle(capture, window.into());
        capture
            .app()
            .capture_screenshot(window.into())
            .expect("a frame")
            .save(out.join(name))
            .expect("saved frame");
    };
    shoot(&mut capture, "waiting.png");
    window
        .update(capture.app(), |view, _, cx| {
            view.transcript.toggle_row("agent-message:d-4", true);
            view.transcript.toggle_row("agent-message:d-6", true);
            view.transcript.toggle_row("agent-message:d-6+", true);
            cx.notify();
        })
        .expect("open two bubbles");
    shoot(&mut capture, "opened.png");
}
