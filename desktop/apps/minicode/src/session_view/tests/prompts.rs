use super::*;

const PROMPTS: usize = 30;

fn many_prompts() -> Result<Step<SessionTopic>, CommandError> {
    let blocks: Vec<serde_json::Value> = (0..PROMPTS)
        .flat_map(|turn| {
            [
                json!({ "id": format!("u{turn}"), "role": "user", "text": format!("Prompt {turn}") }),
                json!({ "id": format!("a{turn}"), "role": "assistant", "text": "Done." }),
            ]
        })
        .collect();
    snapshot(json!(blocks))
}

#[gpui::test]
fn the_keyboard_jumps_to_latest_and_operates_find_controls(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(many_prompts(), cx));
    settle(opened.cx);
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_prompt("u0", window, cx)
    });
    finish_glide(&opened.view, opened.cx);
    opened.cx.update(|window, _| window.activate_window());
    let tab_to = |cx: &mut gpui::VisualTestContext, name: &str| {
        cx.simulate_a11y_activation();
        let mut passed = Vec::new();
        for _ in 0..100 {
            cx.update(|window, cx| {
                window.focus_next(cx);
                window.refresh();
            });
            cx.run_until_parked();
            let focused = cx
                .update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused())
                .map(|control| control.name);
            if focused.as_deref() == Some(name) {
                return;
            }
            passed.push(focused);
        }
        panic!("Tab never reaches {name}: {passed:?}");
    };
    let press = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("key"),
        });
        cx.run_until_parked();
    };
    tab_to(opened.cx, crate::prompt_history::JUMP_TO_LATEST);
    press(opened.cx);
    finish_glide(&opened.view, opened.cx);
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.transcript.feed().is_following())
    );
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("Prompt", cx));
        view.find_changed(cx);
    });
    settle(opened.cx);
    tab_to(opened.cx, crate::transcript_find::NEXT_MATCH);
    press(opened.cx);
    assert_eq!(
        opened.view.read_with(opened.cx, |view, _| view.find.active),
        1
    );
    tab_to(opened.cx, crate::transcript_find::PREVIOUS_MATCH);
    press(opened.cx);
    assert_eq!(
        opened.view.read_with(opened.cx, |view, _| view.find.active),
        0
    );
    tab_to(opened.cx, crate::transcript_find::CLOSE_FIND);
    press(opened.cx);
    assert!(!opened.view.read_with(opened.cx, |view, _| view.find.open));
}

#[gpui::test]
fn the_prompt_list_opens_on_the_prompt_being_read(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(many_prompts(), cx);
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    click(opened.cx, "prompt-count");
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let list = opened
        .cx
        .debug_bounds("prompt-history-list")
        .expect("the list opens");
    let last = format!("prompt-history-row-{}", PROMPTS - 1).leak();
    let current = opened
        .cx
        .debug_bounds(last)
        .expect("the current prompt's row is drawn");
    assert!(
        list.top() <= current.top() && current.bottom() <= list.bottom(),
        "the prompt being read is in view: {current:?} in {list:?}"
    );
}

#[gpui::test]
fn opening_the_prompt_list_moves_focus_into_it_so_escape_closes_only_the_list(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(many_prompts(), cx);
    });
    opened.cx.update(|window, cx| {
        window.activate_window();
        let composer = opened.view.read(cx).composer().clone();
        window.focus(&composer.read(cx).focus_handle(cx), cx);
    });
    click(opened.cx, "prompt-count");
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.history.open)
    );
    opened.cx.simulate_keystrokes("escape");
    settle(opened.cx);
    assert!(
        !opened
            .view
            .read_with(opened.cx, |view, _| view.history.open),
        "Escape must close the prompt list, not remain in the composer"
    );
    assert!(
        opened.events.borrow().is_empty(),
        "dismissing history must not navigate or close the conversation"
    );
}

#[gpui::test]
fn prompt_rows_follow_reading_order_in_the_windows_tab_ring(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                {"id":"u0","role":"user","text":"First"},
                {"id":"a0","role":"assistant","text":"Done."},
                {"id":"u1","role":"user","text":"Second"},
                {"id":"a1","role":"assistant","text":"Done."},
                {"id":"u2","role":"user","text":"Third"}
            ])),
            cx,
        );
    });
    opened.cx.update(|window, _| window.activate_window());
    click(opened.cx, "prompt-count");
    opened.cx.simulate_a11y_activation();
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let stops = opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("prompt tree")
            .tab_stop_count()
    });
    let focused = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("prompt tree")
                .focused()
                .map(|control| control.name)
        })
    };
    let mut found = false;
    for _ in 0..=stops {
        opened.cx.update(|window, cx| window.focus_next(cx));
        if focused(opened.cx).as_deref() == Some("1 First") {
            found = true;
            break;
        }
    }
    assert!(found, "the first prompt must be reachable by Tab");
    for name in ["2 Second", "3 Third"] {
        opened.cx.update(|window, cx| window.focus_next(cx));
        assert_eq!(focused(opened.cx).as_deref(), Some(name));
    }
    opened.cx.update(|window, cx| window.focus_prev(cx));
    assert_eq!(focused(opened.cx).as_deref(), Some("2 Second"));
}

#[gpui::test]
fn streaming_a_reply_keeps_navigation_without_revisiting_unchanged_prompts(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(many_prompts(), cx);
    });
    let prompts = opened
        .view
        .read_with(opened.cx, |view, _| view.prompts.clone());
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let append = "\n\nStream café 🦀 [late][ref].\n\n[ref]: https://example.invalid/";
    let id = format!("a{}", PROMPTS - 1);
    opened.view.update(opened.cx, |view, cx| {
        let mut header = view.live.value().expect("loaded session").clone();
        let base = header.revision;
        header.revision += 1;
        header.session.blocks.clear();
        view.step(
            Ok(Step::Event {
                data: minicode_connection::minicode_protocol::sessions::SessionSync::Delta {
                    base,
                    value: header,
                    block_ids: None,
                    blocks: Vec::new(),
                    appends: vec![
                        minicode_connection::minicode_protocol::sessions::SessionAppend {
                            block_id: id.clone(),
                            from: 5,
                            append: append.into(),
                        },
                    ],
                },
                cursor: "append".into(),
            }),
            cx,
        );
    });
    let measured = gpui::frame_stats::take();
    opened.view.read_with(opened.cx, |view, _| {
        assert_eq!(view.prompts, prompts);
        assert_eq!(
            view.transcript.prepared_text(&id),
            Some(format!("Done.{append}").as_str())
        );
        for prompt in &prompts {
            assert_eq!(view.transcript.row_of_block(&prompt.id), prompt.row);
        }
    });
    let queries = measured
        .counters
        .iter()
        .find(|(name, _)| *name == "prompt row queries")
        .map_or(0, |(_, count)| *count);
    assert_eq!(
        queries, 0,
        "assistant appends leave prompt navigation unchanged"
    );
    let delivery_queries = measured
        .counters
        .iter()
        .find(|(name, _)| *name == "delivery block IDs visited")
        .map_or(0, |(_, count)| *count);
    assert_eq!(
        delivery_queries, 0,
        "without a pending delivery there are no command IDs to settle"
    );
}

#[gpui::test]
fn a_pending_prompt_is_replaced_once_when_its_command_id_arrives(cx: &mut gpui::TestAppContext) {
    use minicode_app_client::rules::session_turns::Turn;
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([{"role":"assistant","id":"a","text":"Start."}])),
            cx,
        );
        view.dispatch_prepared(
            "Pending prompt".into(),
            Vec::new(),
            FollowUpBehavior::Steer,
            FollowUpMethod::Send,
            None,
            cx,
        );
        assert_eq!(view.outgoing.len(), 1);
        let pending = view
            .transcript
            .turns()
            .iter()
            .find_map(|turn| match turn {
                Turn::User(user) if user.local => Some(user.block.id.clone()),
                _ => None,
            })
            .expect("a local prompt while delivery is pending");
        stream_delta(
            view,
            vec![
                minicode_connection::minicode_protocol::sessions::SessionAppend {
                    block_id: "a".into(),
                    from: 6,
                    append: " More.".into(),
                },
            ],
            Vec::new(),
            cx,
        );
        assert_eq!(
            view.transcript.prepared_text("a"),
            Some("Start. More."),
            "pending delivery keeps bookkeeping synchronous"
        );
        view.step(
            snapshot(json!([{"role":"user","id":pending,"text":"Pending prompt"}])),
            cx,
        );
        assert!(
            view.outgoing.is_empty(),
            "the accepted ID settles delivery in the same update"
        );
        let prompts: Vec<_> = view
            .transcript
            .turns()
            .iter()
            .filter_map(|turn| match turn {
                Turn::User(user) => Some(user),
                _ => None,
            })
            .collect();
        assert_eq!(prompts.len(), 1);
        assert!(!prompts[0].local);
        assert_eq!(prompts[0].block.id, pending);
        assert_eq!(prompts[0].copy_text, "Pending prompt");
    });
}

#[gpui::test]
fn a_sent_prompt_rises_once_from_its_send_through_its_server_echo(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                {"role":"user","id":"u0","text":"Earlier"},
                {"role":"assistant","id":"a","text":"Start."}
            ])),
            cx,
        );
        view.dispatch_prepared(
            "Pending prompt".into(),
            Vec::new(),
            FollowUpBehavior::Steer,
            FollowUpMethod::Send,
            None,
            cx,
        );
        let sent = view
            .anchor
            .rise()
            .map(|rise| (rise.prompt.clone(), rise.started))
            .expect("the prompt starts rising while its delivery is pending");
        assert_ne!(sent.0, "u0", "the rise belongs to the prompt just sent");
        view.step(
            snapshot(json!([
                {"role":"user","id":"u0","text":"Earlier"},
                {"role":"assistant","id":"a","text":"Start."},
                {"role":"user","id":sent.0,"text":"Pending prompt"}
            ])),
            cx,
        );
        assert_eq!(
            view.anchor
                .rise()
                .map(|rise| (rise.prompt.clone(), rise.started)),
            Some(sent),
            "the server's copy keeps the rise that began at send"
        );
    });
}

fn at_end(opened: &mut Opened<'_>) -> (bool, gpui::Pixels, gpui::Pixels) {
    opened.view.read_with(opened.cx, |view, _| {
        let feed = view.transcript().feed();
        let state = feed.state();
        (
            feed.is_following(),
            -state.scroll_px_offset_for_scrollbar().y,
            state.max_offset_for_scrollbar().y,
        )
    })
}

fn send_a_long_prompt(anchor: bool, scrolled_away: bool, cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.chat.anchor = anchor;
        view.step(super::long_conversation(), cx);
    });
    settle(opened.cx);
    if scrolled_away {
        opened.view.update(opened.cx, |view, _| {
            view.transcript().feed().state().scroll_by(gpui::px(-600.));
        });
        settle(opened.cx);
        assert!(!at_end(&mut opened).0, "the reader left the end");
    }
    let long = (0..80)
        .map(|line| format!("Line {line} of a long prompt."))
        .collect::<Vec<_>>()
        .join("\n");
    opened.view.update(opened.cx, |view, cx| {
        view.dispatch_prepared(
            long,
            Vec::new(),
            FollowUpBehavior::Steer,
            FollowUpMethod::Send,
            None,
            cx,
        );
    });
    settle(opened.cx);
    let (following, scrolled, end) = at_end(&mut opened);
    assert!(
        following && scrolled >= end - gpui::px(1.),
        "a sent prompt shows its end: following {following}, at {scrolled:?} of {end:?}"
    );
}

#[gpui::test]
fn a_long_prompt_sent_from_the_end_without_anchoring_shows_its_end(cx: &mut gpui::TestAppContext) {
    send_a_long_prompt(false, false, cx);
}

#[gpui::test]
fn a_long_prompt_sent_while_reading_earlier_turns_shows_its_end(cx: &mut gpui::TestAppContext) {
    send_a_long_prompt(false, true, cx);
}

#[gpui::test]
fn an_anchored_prompt_sent_while_reading_earlier_turns_follows_the_end(
    cx: &mut gpui::TestAppContext,
) {
    send_a_long_prompt(true, true, cx);
}

fn stream_delta(
    view: &mut SessionView,
    appends: Vec<minicode_connection::minicode_protocol::sessions::SessionAppend>,
    blocks: Vec<std::sync::Arc<Block>>,
    cx: &mut Context<SessionView>,
) {
    let mut header = view.live.value().expect("loaded session").clone();
    assert!(
        blocks.iter().all(|replacement| header
            .session
            .blocks
            .iter()
            .any(|old| old.id() == replacement.id())),
        "stream_delta replaces existing IDs; insertions require explicit block_ids"
    );
    let base = header.revision;
    header.revision += 1;
    header.session.blocks.clear();
    view.step(
        Ok(Step::Event {
            data: minicode_connection::minicode_protocol::sessions::SessionSync::Delta {
                base,
                value: header,
                block_ids: None,
                blocks,
                appends,
            },
            cursor: "stream".into(),
        }),
        cx,
    );
}

#[gpui::test]
fn a_burst_keeps_every_protocol_append_and_prepares_its_final_text_once(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(many_prompts(), cx);
    });
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    opened.view.update(opened.cx, |view, cx| {
        for i in 0..8 {
            stream_delta(
                view,
                vec![
                    minicode_connection::minicode_protocol::sessions::SessionAppend {
                        block_id: "a29".into(),
                        from: (5 + " café 🦀".encode_utf16().count() * i) as u64,
                        append: " café 🦀".into(),
                    },
                ],
                Vec::new(),
                cx,
            );
            let Block::Assistant(last) = view
                .live
                .value()
                .expect("synthetic live session")
                .session
                .blocks
                .last()
                .expect("last streamed reply")
                .as_ref()
            else {
                panic!("reply")
            };
            assert_eq!(
                last.text,
                format!("Done.{}", " café 🦀".repeat(i + 1)),
                "protocol is synchronous and lossless"
            );
        }
    });
    let measured = gpui::frame_stats::take();
    opened.view.read_with(opened.cx, |view, _| {
        assert_eq!(
            view.transcript.prepared_text("a29"),
            Some(format!("Done.{}", " café 🦀".repeat(8)).as_str())
        );
    });
    assert_eq!(
        measured
            .counters
            .iter()
            .find(|(name, _)| *name == "session preparations")
            .map_or(0, |(_, count)| *count),
        1
    );
}

#[gpui::test]
fn a_request_flushes_prior_appends_in_the_same_update_without_a_later_duplicate(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([
            {"role":"user","id":"u29","text":"Ask","turn":{"runId":"stream-run","state":"running","dispatchedAt":1}},
            {"role":"tool","id":"approval","title":"Read","status":"completed"},
            {"role":"assistant","id":"a29","text":"Done."}
        ])), cx);
        let mut host = view.live.value().expect("synthetic live session").clone();
        host.status = minicode_connection::minicode_protocol::sessions::SessionStatus::Running;
        host.run_id = Some("stream-run".into());
        host.session.busy = true;
        view.seed(host, cx);
    });
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    opened.view.update(opened.cx, |view, cx| {
        stream_delta(view, vec![minicode_connection::minicode_protocol::sessions::SessionAppend {
            block_id: "a29".into(), from: 5, append: " Final.".into(),
        }], Vec::new(), cx);
        let approval = std::sync::Arc::new(serde_json::from_value(json!({"role":"approval","id":"approval","requestId":"approve","text":"Allow?"})).expect("synthetic pending approval"));
        stream_delta(view, Vec::new(), vec![approval], cx);
        assert_eq!(view.live.requests().len(), 1);
        assert_eq!(view.transcript.prepared_text("a29"), Some("Done. Final."));
        assert!(matches!(view.transcript.turns().last(), Some(minicode_app_client::rules::session_turns::Turn::Agent(agent)) if agent.request.is_some()));
    });
    let measured = gpui::frame_stats::take();
    assert_eq!(
        measured
            .counters
            .iter()
            .find(|(name, _)| *name == "session preparations")
            .map_or(0, |(_, count)| *count),
        1
    );
}

#[gpui::test]
fn a_sent_prompt_rises_below_the_session_cards_instead_of_carrying_them(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened
        .cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    let conversation = serde_json::json!([
        { "id": "u0", "role": "user", "text": "Prompt 0" },
        { "id": "a0", "role": "assistant", "text": "A reply." },
        { "id": "u1", "role": "user", "text": "One more question" }
    ]);
    opened.view.update(opened.cx, |view, cx| {
        view.chat.anchor = false;
        let Ok(Step::Snapshot {
            data: minicode_connection::minicode_protocol::sessions::SessionSync::Snapshot { mut value, .. },
            ..
        }) = super::snapshot(conversation)
        else {
            panic!("a session snapshot");
        };
        value.session.queued_messages = vec![serde_json::from_value(serde_json::json!({
            "id": "q1", "text": "",
            "agentMessages": [{ "version": 1, "kind": "task", "from": "helper", "to": "s-1", "body": "Review the waiting work" }]
        })).expect("a queued agent message")];
        view.step(
            Ok(Step::Snapshot {
                data: minicode_connection::minicode_protocol::sessions::SessionSync::Snapshot { value, window: None },
                cursor: "c1".into(),
            }),
            cx,
        );
    });
    settle(opened.cx);
    let card = opened
        .cx
        .debug_bounds("pending-agent-message-q1")
        .expect("the queued card is drawn");
    let reply = opened
        .cx
        .debug_bounds("bubble-user:u1")
        .expect("the newest prompt is drawn");
    assert!(
        card.bottom() <= reply.top(),
        "the session's cards stay under the reply before the newest prompt: card {card:?}, prompt {reply:?}"
    );
}

#[gpui::test]
fn previous_prompt_glides_up_and_a_wheel_during_the_glide_wins(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(many_prompts(), cx));
    settle(opened.cx);
    let u20_top = |cx: &mut gpui::VisualTestContext| {
        opened.view.read_with(cx, |view, _| {
            let state = view.transcript.feed().state();
            let row = view.transcript.row_of_block("u20").expect("u20's row");
            state
                .bounds_for_item(row)
                .map(|bounds| bounds.top() - state.viewport_bounds().top())
                .expect("u20 stays on screen")
        })
    };
    let gliding = |cx: &mut gpui::VisualTestContext| {
        opened
            .view
            .read_with(cx, |view, _| view.transcript.feed().glide().is_running())
    };
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_prompt("u20", window, cx)
    });
    finish_glide(&opened.view, opened.cx);
    let start = u20_top(opened.cx);
    click(opened.cx, "prompt-previous");
    glide_frame(opened.cx);
    let moving = u20_top(opened.cx);
    assert!(
        moving > start,
        "one frame in, the feed has moved down the screen from {start:?}: {moving:?}"
    );
    assert!(gliding(opened.cx), "the move is a glide, not a jump");
    let viewport = opened.view.read_with(opened.cx, |view, _| {
        view.transcript.feed().state().viewport_bounds()
    });
    opened.cx.simulate_event(gpui::ScrollWheelEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(20.))),
        ..Default::default()
    });
    opened.cx.run_until_parked();
    assert!(!gliding(opened.cx), "the wheel cancels the glide");
    let wheeled = u20_top(opened.cx);
    assert_eq!(wheeled, moving + px(20.));
    for _ in 0..30 {
        glide_frame(opened.cx);
    }
    assert_eq!(u20_top(opened.cx), wheeled, "nothing moves after the wheel");
}
