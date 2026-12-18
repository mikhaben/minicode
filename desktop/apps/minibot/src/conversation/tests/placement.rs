use super::*;

#[gpui::test]
fn the_feed_column_stays_centered_when_the_transcript_scrolls(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
        minicode_ui::locator::start_locating(cx);
    });
    let runtime = minicode_connection::runtime().expect("runtime");
    let live = cx.new(|cx| Live::new(None, runtime.handle(), cx));
    live.update(cx, |live, _| {
        live.status = Status::Open { generation: 1, environment: "atlas".into() };
        live.home = Some(session(serde_json::json!({ "id": "answer", "role": "assistant", "text": "A paragraph\n\n".repeat(100) }), None));
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live, None, cx));
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.run_until_parked();
    conversation.update(cx, |conversation, cx| {
        conversation.reveal_capture_prompt("u1", cx)
    });
    cx.run_until_parked();
    let bubbles: Vec<_> = cx.read(|cx| {
        minicode_ui::locator::located(cx)
            .iter()
            .filter(|item| item.id.as_deref() == Some("conversation-bubble"))
            .map(|item| item.bounds)
            .collect()
    });
    assert!(!bubbles.is_empty(), "user rows are drawn");
    for bubble in bubbles {
        assert_eq!(bubble.size.width, px(712.));
        assert_eq!(
            bubble.center().x,
            px(720.),
            "the scrollbar cannot move the feed off the composer axis"
        );
    }
}

fn failed_feed(cx: &mut gpui::TestAppContext, busy: bool) -> Built {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(failed_session(busy));
    });
    live.read_with(cx, |live, _| items(live, &None, None, None, None))
}

fn failed_of(built: &Built) -> Option<&Failed> {
    built.items.iter().find_map(|item| match item {
        Item::Failed(failed) => Some(failed.as_ref()),
        _ => None,
    })
}

#[gpui::test]
fn a_failed_turn_draws_its_notices_then_the_error_card_with_retry_only_when_idle(
    cx: &mut gpui::TestAppContext,
) {
    let idle = failed_feed(cx, false);
    let rows: Vec<String> = idle
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Block(block, _) => Some(block.id().to_owned()),
            Item::Note(text) | Item::TurnNote { text, .. } => Some(text.to_string()),
            Item::Failed(failed) => Some(failed.title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        rows,
        ["error-user", "Interrupted", "Claude Code couldn't finish"]
    );
    let failed = failed_of(&idle).expect("the error card");
    assert_eq!(
        (
            failed.message.as_str(),
            failed.detail.as_deref(),
            failed.retry
        ),
        ("No access", None, Some("Retry"))
    );
    assert_eq!(failed.resend, Some(("try again".to_owned(), Vec::new())));
    assert!(!failed.disabled);
    assert_eq!(
        failed_of(&failed_feed(cx, true)).and_then(|failed| failed.retry),
        None
    );
}

#[gpui::test]
fn the_feed_opens_on_the_first_unread_turn_and_at_its_end_when_all_was_seen(
    cx: &mut gpui::TestAppContext,
) {
    let built = failed_feed(cx, false);
    let row = opening_row(&built.turns, &built.starts, None).expect("never shown");
    assert!(matches!(&built.items[row], Item::TurnNote { text, .. } if text == "Interrupted"));
    assert_eq!(
        opening_row(&built.turns, &built.starts, Some(i64::MAX)),
        None
    );
}

#[gpui::test]
fn a_search_jump_brings_its_turn_to_the_top_marks_it_and_a_gone_message_says_so(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(session(
            serde_json::json!({"role": "assistant", "id": "b2", "text": "Booked it."}),
            None,
        ));
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    cx.run_until_parked();
    let first = conversation.read_with(cx, |conversation, _| {
        let turn = conversation
            .turns
            .iter()
            .find(|turn| holds(turn, "b2"))
            .expect("the turn holding b2");
        conversation
            .starts
            .iter()
            .find(|(id, _)| id == turn.id())
            .map(|(_, index)| *index)
            .expect("its first row")
    });
    let top = conversation.update(cx, |conversation, cx| {
        conversation.jump_to("b2".into(), cx);
        conversation.feed.state().logical_scroll_top().item_ix
    });
    assert_eq!(top, first, "the found turn leads the feed");
    cx.run_until_parked();
    let found: &'static str = Box::leak(format!("found-row-{first}").into_boxed_str());
    assert!(cx.debug_bounds(found).is_some());
    assert!(cx.debug_bounds("search-jump-note").is_none());
    conversation.update(cx, |conversation, cx| {
        conversation.jump_to("gone".into(), cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("search-jump-note").is_some());
    conversation.update(cx, |conversation, cx| conversation.clear_missed(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("search-jump-note").is_none());
}

#[gpui::test]
fn a_feed_placed_on_its_unread_turn_is_not_away_before_it_is_laid_out_there(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(worked_session());
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    cx.run_until_parked();
    conversation.update(cx, |conversation, cx| {
        conversation.place(None);
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        !conversation.read_with(cx, |conversation, _| conversation.away()),
        "a frame drawn before the placed feed is measured offers no Jump to latest"
    );
    for _ in 0..2 {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    assert!(
        !conversation.read_with(cx, |conversation, _| conversation.away()),
        "a short feed placed on its unread turn reaches its end"
    );
}

#[gpui::test]
fn a_reply_placed_while_it_lays_out_short_keeps_its_place_once_it_grows(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(worked_session());
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    let frames = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
        }
    };
    frames(cx);
    let opening = conversation.read_with(cx, |conversation, _| {
        assert!(
            conversation.placed_unread,
            "a feed never shown opens on its last reply"
        );
        assert!(
            !conversation.away(),
            "the short reply ends inside the viewport"
        );
        opening_row(&conversation.turns, &conversation.starts, None).expect("the reply's row")
    });
    let mut grown = serde_json::to_value(worked_session()).expect("the session as JSON");
    grown["revision"] = 2.into();
    grown["session"]["blocks"][2]["text"] =
        vec!["A paragraph of the reply."; 120].join("\n\n").into();
    live.update(cx, |live, cx| {
        live.home = Some(serde_json::from_value(grown).expect("the grown session"));
        cx.notify();
    });
    frames(cx);
    conversation.read_with(cx, |conversation, _| {
        let state = conversation.feed.state();
        let reply = state
            .bounds_for_item(opening)
            .expect("the reply's first row is still in view");
        assert!(
            !conversation.feed.is_following()
                && reply.top() <= state.viewport_bounds().top() + px(FEED_EDGE),
            "the feed stays on the reply instead of following its end"
        );
        assert!(
            conversation.away(),
            "the grown reply runs past the end, so Jump to latest shows"
        );
    });
    let over_feed = gpui::point(px(400.), px(400.));
    cx.simulate_mouse_move(over_feed, None, gpui::Modifiers::none());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: over_feed,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-100_000.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    frames(cx);
    conversation.read_with(cx, |conversation, _| {
        assert!(
            conversation.feed.is_following() && !conversation.away(),
            "a reader who scrolls to the end has the feed follow it again"
        );
    });
}

#[gpui::test]
fn a_feed_shown_before_its_machine_opens_is_placed_for_it_only_once_open(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Connecting;
        live.home = Some(worked_session());
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    let frames = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
        }
    };
    frames(cx);
    assert!(
        !conversation.read_with(cx, |conversation, _| conversation.placed_live()),
        "a cached feed on a connecting machine is not yet where the open machine puts it"
    );
    live.update(cx, |live, cx| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        cx.notify();
    });
    frames(cx);
    assert!(conversation.read_with(cx, |conversation, _| conversation.placed_live()));
}

#[gpui::test]
fn an_accepted_send_brings_a_reader_back_from_older_messages(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(worked_session());
    });
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    cx.run_until_parked();
    conversation.update(cx, |conversation, cx| {
        conversation.pinned = true;
        conversation.away = true;
        cx.notify();
    });
    live.update(cx, |_, cx| {
        cx.emit(crate::live::Accepted {
            send_id: "s1".into(),
        })
    });
    cx.run_until_parked();
    assert_eq!(
        conversation.read_with(cx, |conversation, _| (
            conversation.pinned,
            conversation.away
        )),
        (false, false),
        "the accepted message is followed into view"
    );
}
