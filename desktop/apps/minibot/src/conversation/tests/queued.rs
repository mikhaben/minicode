use super::*;

const YOURS: &str = r#"{"id": "q-you", "text": "Ship it"}"#;

const AUTOMATED: &str = r#"{"id": "q-auto", "text": "<minicode>raw</minicode>", "agentMessages": [
        {"version": 1, "kind": "task", "from": "home-1", "to": "home-1", "body": "Check the build.",
            "automation": {"id": "nightly", "name": "Nightly build"}}]}"#;

const REPORTED: &str = r#"{"id": "q-report", "text": "<minicode>raw</minicode>", "agentMessages": [
        {"version": 1, "kind": "outcome", "status": "settled", "from": "child-1", "to": "home-1",
            "body": "Both repos are fine."}]}"#;

#[gpui::test]
fn reported_to_mini_closes_the_thread_after_its_queue(cx: &mut gpui::TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(queued_session(
            false,
            serde_json::json!({"queueStatus": "paused", "queuePause": "edit"}),
            &[YOURS],
        ));
    });
    let asker = |reported: Option<subagent_panel::Reported>| Asker {
        session_id: "home-1".into(),
        name: "Mini".into(),
        face: AskedFace::Bot,
        reported,
    };
    let tail = |asker: &Asker| -> Vec<String> {
        live.read_with(cx, |live, _| {
            let mut rows: Vec<String> = items(live, &None, None, None, Some(asker))
                .items
                .iter()
                .map(|item| match item {
                    Item::Queued { .. } => "queued".to_owned(),
                    Item::QueuePause(_) => "paused".to_owned(),
                    Item::Reported(block) => format!("reported {block}"),
                    Item::Bottom => "bottom".to_owned(),
                    _ => "other".to_owned(),
                })
                .collect();
            rows.drain(..rows.len() - 4);
            rows
        })
    };
    assert_eq!(
        tail(&asker(Some(subagent_panel::Reported {
            block: "r3".into(),
            home: gpui::WeakEntity::new_invalid(),
        }))),
        ["queued", "paused", "reported r3", "bottom"],
        "React draws Reported to Mini after the queue, at the thread's end"
    );
    assert_eq!(
        tail(&asker(None)),
        ["other", "queued", "paused", "bottom"],
        "no delivered report draws no return button"
    );
}

fn queue_rows(cx: &mut gpui::TestAppContext, home: HostSession) -> Vec<String> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(home);
    });
    let offered = |discard: &Option<Action>| match discard {
        Some(action) if action.enabled => " +discard",
        Some(_) => " +discard(off)",
        None => "",
    };
    live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Queued {
                    id, copy, discard, ..
                } => Some(format!(
                    "{id} {} [{}]{}",
                    copy.text,
                    copy.note,
                    offered(discard)
                )),
                Item::QueuedAutomation {
                    id,
                    automation,
                    discard,
                } => Some(format!(
                    "{id} {} asked [{}]{}",
                    automation.name,
                    automation.note.as_deref().unwrap_or(""),
                    offered(discard)
                )),
                Item::QueuedReceipts { group, discard } => Some(format!(
                    "{} receipts{}{}",
                    group.id,
                    if group.queued { " queued" } else { "" },
                    offered(discard)
                )),
                Item::QueuePause(resume) => Some(format!(
                    "paused{}",
                    if resume.enabled { " +resume" } else { "" }
                )),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn a_paused_queue_offers_discard_where_it_holds_messages_and_one_resume_after_them(
    cx: &mut gpui::TestAppContext,
) {
    let edit = serde_json::json!({"queueStatus": "paused", "queuePause": "edit"});
    assert_eq!(
        queue_rows(
            cx,
            queued_session(
                false,
                edit,
                &[YOURS, YOURS.replace("q-you", "q-later").as_str()]
            )
        ),
        [
            "q-you Ship it [Queued · Paused] +discard",
            "q-later Ship it [Queued · Paused]",
            "paused +resume",
        ]
    );
    let stopped = serde_json::json!({"queueStatus": "paused", "queuePause": "stopped"});
    assert_eq!(
        queue_rows(
            cx,
            queued_session(false, stopped.clone(), &[YOURS, AUTOMATED, REPORTED])
        ),
        [
            "q-you Ship it [Queued · Paused]",
            "q-auto Nightly build asked [Queued · Paused] +discard",
            "q-report receipts queued +discard",
            "paused +resume",
        ]
    );
    assert_eq!(
        queue_rows(cx, queued_session(false, stopped, &[YOURS])),
        ["q-you Ship it [Queued · Paused]"],
        "a paused queue holding only your message is held for no one to resume"
    );
    let steering = REPORTED.replace(
        r#""id": "q-report","#,
        r#""id": "q-report", "followUp": "steer","#,
    );
    let active = serde_json::json!({"queueStatus": "paused", "queuePause": "stopped"});
    assert_eq!(
        queue_rows(cx, queued_session(true, active, &[&steering])),
        ["q-report receipts"],
        "a report steering into the running turn is neither queued nor held"
    );
}

#[gpui::test]
fn a_queued_reports_discard_sits_at_the_column_end_on_its_first_line(
    cx: &mut gpui::TestAppContext,
) {
    let stopped = serde_json::json!({"queueStatus": "paused", "queuePause": "stopped"});
    let (_, cx) = drawn(cx, queued_session(false, stopped, &[REPORTED]));
    let line = cx
        .debug_bounds("receipt:q-report:child-1")
        .expect("the queued receipt line");
    let discard = cx.debug_bounds("queue:q-report").expect("its Discard");
    let resume = cx.debug_bounds(QUEUE_RESUME).expect("Resume");
    let paused = cx
        .debug_bounds(queue::QUEUE_PAUSED)
        .expect("the paused row");
    let column_end = paused.left() + px(COLUMN_WIDTH - 2. * FEED_PAD);
    assert_eq!(discard.top(), line.top());
    assert_eq!(discard.right(), column_end);
    assert!(discard.size.width < px(100.), "{discard:?}");
    assert!(resume.top() > line.bottom(), "{resume:?} {line:?}");
}

#[gpui::test]
fn another_sessions_task_reads_as_it_asking_never_its_envelope(cx: &mut gpui::TestAppContext) {
    let mut home = queued_session(false, serde_json::json!({}), &[]);
    home.session.blocks.push(Arc::new(
        serde_json::from_value(serde_json::json!({
            "role": "user", "id": "t1", "text": "<minicode kind=\"task\">raw</minicode>",
            "turn": {"runId": "run-2", "state": "settled"},
            "agentMessages": [{"version": 1, "kind": "task", "from": "child-1",
                "to": "home-1", "body": "Look again at superset."}],
        }))
        .expect("a task block"),
    ));
    let (live, cx) = drawn(cx, home);
    let asked: Vec<Asked> = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .into_iter()
            .filter_map(|item| match item {
                Item::Asked { asked, .. } => Some(asked),
                Item::Block(block, _) if block.id() == "t1" => {
                    panic!("the task drew as the user's own message")
                }
                _ => None,
            })
            .collect()
    });
    assert_eq!(
        asked,
        [Asked {
            face: AskedFace::Session(session_tone("child-1")),
            name: ANOTHER_SESSION.into(),
            text: "Look again at superset.".into(),
        }]
    );
    let parent = Asker {
        session_id: "child-1".into(),
        name: "Mini".into(),
        face: AskedFace::Bot,
        reported: None,
    };
    let stranger = Asker {
        session_id: "other".into(),
        name: "Mini".into(),
        face: AskedFace::Bot,
        reported: None,
    };
    let faces = |asker: &Asker| -> Vec<(AskedFace, String)> {
        live.read_with(cx, |live, _| {
            items(live, &None, None, None, Some(asker))
                .items
                .into_iter()
                .filter_map(|item| match item {
                    Item::Asked { asked, .. } => Some((asked.face, asked.name)),
                    _ => None,
                })
                .collect()
        })
    };
    assert_eq!(
        faces(&parent),
        [(AskedFace::Bot, "Mini".to_owned())],
        "a sub-agent's panel names its parent as the asker"
    );
    assert_eq!(
        faces(&stranger),
        [(
            AskedFace::Session(session_tone("child-1")),
            ANOTHER_SESSION.to_owned()
        )],
        "a message from another sender still reads as another session"
    );
}

#[gpui::test]
fn a_mention_reads_as_the_routine_name_in_a_queued_or_asked_message(cx: &mut gpui::TestAppContext) {
    let mentioned = r#"{"id": "q-you", "text": "Run [@@Evening wrap](automation:wrap-2) early"}"#;
    assert_eq!(
        queue_rows(
            cx,
            queued_session(false, serde_json::json!({}), &[mentioned])
        ),
        ["q-you Run Evening wrap early [Queued]"]
    );
    let mut home = queued_session(false, serde_json::json!({}), &[]);
    home.session.blocks.push(Arc::new(
        serde_json::from_value(serde_json::json!({
            "role": "user", "id": "t1", "text": "<minicode kind=\"task\">raw</minicode>",
            "turn": {"runId": "run-2", "state": "settled"},
            "agentMessages": [{"version": 1, "kind": "task", "from": "child-1", "to": "home-1",
                "body": "Ask [@@Morning brief](automation:brief-7) why it skipped."}],
        }))
        .expect("a task block"),
    ));
    let (live, cx) = drawn(cx, home);
    let asked: Vec<String> = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .into_iter()
            .filter_map(|item| match item {
                Item::Asked { asked, .. } => Some(asked.text),
                _ => None,
            })
            .collect()
    });
    assert_eq!(asked, ["Ask Morning brief why it skipped."]);
}

#[gpui::test]
fn a_sent_mention_reads_as_the_routine_name_in_its_bubble(cx: &mut gpui::TestAppContext) {
    let mut home = queued_session(false, serde_json::json!({}), &[]);
    home.session.blocks = vec![Arc::new(
        serde_json::from_value(serde_json::json!({
            "role": "user", "id": "u1", "text": "Why did [@@Evening wrap](automation:wrap-2) skip?",
            "turn": {"runId": "run-1", "state": "settled"},
        }))
        .expect("a sent block"),
    )];
    cx.update(minicode_ui::locator::start_locating);
    let (_live, cx) = drawn(cx, home);
    let bubble = cx
        .read(|cx| {
            minicode_ui::locator::located(cx)
                .iter()
                .find(|item| item.id.as_deref() == Some("conversation-bubble"))
                .map(|item| item.bounds)
        })
        .expect("the sent bubble is drawn");
    let at = gpui::point(bubble.right() - px(24.), bubble.center().y);
    for count in 1..=3 {
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            modifiers: gpui::Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: count,
        });
    }
    cx.run_until_parked();
    let selected = cx.update(|window, cx| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("the conversation is the root")
            .read(cx)
            .selection
            .text()
    });
    assert_eq!(selected.as_deref(), Some("Why did Evening wrap skip?"));
}
