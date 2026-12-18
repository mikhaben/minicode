use super::*;
use gpui::{ScrollDelta, ScrollWheelEvent, point};
use minicode_connection::minicode_protocol::sessions::{SessionAppend, SessionSync};

fn short_two_prompts() -> Result<Step<SessionTopic>, CommandError> {
    snapshot(json!([
        { "id": "u0", "role": "user", "text": "First" },
        { "id": "a0", "role": "assistant", "text": "Done." },
        { "id": "u1", "role": "user", "text": "Second" },
        { "id": "a1", "role": "assistant", "text": "Done again." }
    ]))
}

fn swipe(opened: &mut Opened, lines: f32) {
    let viewport = opened.view.read_with(opened.cx, |view, _| {
        view.transcript.feed().state().viewport_bounds()
    });
    opened.cx.simulate_event(ScrollWheelEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(lines * 40.))),
        ..Default::default()
    });
    opened.cx.run_until_parked();
    for _ in 0..3 {
        glide_frame(opened.cx);
    }
}

fn badge(opened: &mut Opened) -> (usize, bool) {
    opened.view.read_with(opened.cx, |view, _| view.position)
}

fn following(opened: &mut Opened) -> bool {
    opened
        .view
        .read_with(opened.cx, |view, _| view.transcript.feed().is_following())
}

fn bubble(opened: &mut Opened, id: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    let selector: &'static str = format!("bubble-user:{id}").leak();
    opened.cx.debug_bounds(selector)
}

fn short_feed(cx: &mut gpui::TestAppContext) -> Opened<'_> {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(short_two_prompts(), cx));
    settle(opened.cx);
    opened
}

fn append(opened: &mut Opened, block_id: &str, from: u64, text: &str) {
    opened.view.update(opened.cx, |view, cx| {
        let mut header = view.live.value().expect("loaded session").clone();
        let base = header.revision;
        header.revision += 1;
        header.session.blocks.clear();
        view.step(
            Ok(Step::Event {
                data: SessionSync::Delta {
                    base,
                    value: header,
                    block_ids: None,
                    blocks: Vec::new(),
                    appends: vec![SessionAppend {
                        block_id: block_id.into(),
                        from,
                        append: text.into(),
                    }],
                },
                cursor: format!("append-{from}"),
            }),
            cx,
        );
    });
    settle(opened.cx);
}

#[gpui::test]
fn swipes_on_a_feed_with_nothing_to_scroll_keep_the_navigator_on_the_latest_prompt(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = short_feed(cx);
    let before = (badge(&mut opened), bubble(&mut opened, "u1"));
    assert_eq!(before.0, (1, false), "a short feed reads its latest prompt");
    assert!(before.1.is_some());
    for lines in [3., -3., 3., 1., -1., 10.] {
        swipe(&mut opened, lines);
        assert_eq!(
            (badge(&mut opened), bubble(&mut opened, "u1")),
            before,
            "a swipe of {lines} lines moves nothing and keeps 2/2"
        );
        assert!(opened.cx.debug_bounds("prompt-next").is_none());
        assert!(
            following(&mut opened),
            "a swipe of {lines} lines keeps following"
        );
    }
}

#[gpui::test]
fn scroll_keys_on_a_feed_with_nothing_to_scroll_keep_the_latest_prompt_and_following(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = short_feed(cx);
    let before = (badge(&mut opened), bubble(&mut opened, "u1"));
    for key in ["up", "pageup", "shift-space", "home", "down", "end"] {
        opened.view.update_in(opened.cx, |view, window, cx| {
            window.focus(&view.pane_focus, cx);
        });
        opened.cx.simulate_keystrokes(key);
        settle(opened.cx);
        assert_eq!(
            (badge(&mut opened), bubble(&mut opened, "u1")),
            before,
            "{key} moves nothing and keeps 2/2"
        );
        assert!(
            following(&mut opened),
            "{key} keeps a short feed following its end"
        );
    }
}

#[gpui::test]
fn a_short_feed_that_grows_past_the_window_keeps_following_its_end(cx: &mut gpui::TestAppContext) {
    let mut opened = short_feed(cx);
    swipe(&mut opened, 3.);
    opened.view.update_in(opened.cx, |view, window, cx| {
        window.focus(&view.pane_focus, cx);
    });
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    append(
        &mut opened,
        "a1",
        11,
        &"\n\nAnother line of the reply.".repeat(80),
    );
    assert!(following(&mut opened));
    assert_eq!(badge(&mut opened), (1, false));
    let state = opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        (
            -state.scroll_px_offset_for_scrollbar().y,
            state.max_offset_for_scrollbar().y,
        )
    });
    assert!(state.1 > px(0.), "the reply outgrew the window");
    assert!(state.0 >= state.1 - px(1.), "the end shows: {state:?}");
}

#[gpui::test]
fn picking_the_first_prompt_on_a_short_feed_then_swiping_returns_to_the_latest(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = short_feed(cx);
    let at_rest = bubble(&mut opened, "u1");
    click(opened.cx, "prompt-previous");
    finish_glide(&opened.view, opened.cx);
    assert_eq!(badge(&mut opened).0, 0, "the picked prompt is shown as 1/2");
    assert_eq!(bubble(&mut opened, "u1"), at_rest, "nothing scrolls");
    swipe(&mut opened, 2.);
    assert_eq!(badge(&mut opened), (1, false), "a swipe releases the pick");
    assert_eq!(bubble(&mut opened, "u1"), at_rest);
    assert!(following(&mut opened));
}

#[gpui::test]
fn finding_a_match_on_a_short_feed_moves_nothing_and_keeps_the_latest_prompt(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = short_feed(cx);
    let at_rest = bubble(&mut opened, "u1");
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("First", cx));
        view.find_changed(cx);
    });
    settle(opened.cx);
    assert_eq!(bubble(&mut opened, "u1"), at_rest);
    assert_eq!(badge(&mut opened), (1, false));
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.find
            .field
            .update(cx, |field, cx| field.set_text("nothing like this", cx));
        view.find_changed(cx);
        view.find_step(1, cx);
        view.find_step(-1, cx);
        view.close_find(window, cx);
    });
    settle(opened.cx);
    assert_eq!(bubble(&mut opened, "u1"), at_rest);
    assert_eq!(badge(&mut opened), (1, false));
    assert!(following(&mut opened));
}

#[gpui::test]
fn overscrolling_either_end_of_a_long_feed_moves_nothing(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(long_conversation(), cx));
    settle(opened.cx);
    let top = |opened: &mut Opened| {
        opened.view.read_with(opened.cx, |view, _| {
            -view
                .transcript
                .feed()
                .state()
                .scroll_px_offset_for_scrollbar()
                .y
        })
    };
    let end = top(&mut opened);
    swipe(&mut opened, -10.);
    assert!(following(&mut opened));
    assert_eq!(top(&mut opened), end);
    assert_eq!(badge(&mut opened), (2, false));
    opened.view.update_in(opened.cx, |view, window, cx| {
        window.focus(&view.pane_focus, cx);
    });
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    swipe(&mut opened, 10.);
    assert_eq!(top(&mut opened), px(0.));
    assert_eq!(badge(&mut opened), (0, true));
}

#[gpui::test]
fn resizing_the_window_while_reading_earlier_work_keeps_the_reading_place(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(long_conversation(), cx));
    settle(opened.cx);
    opened.view.update_in(opened.cx, |view, window, cx| {
        window.focus(&view.pane_focus, cx);
    });
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    swipe(&mut opened, -30.);
    let place = |opened: &mut Opened| {
        opened.view.read_with(opened.cx, |view, _| {
            view.transcript.feed().state().logical_scroll_top().item_ix
        })
    };
    let reading = place(&mut opened);
    assert!(
        badge(&mut opened).1,
        "reading earlier work shows Jump to latest"
    );
    for size in [(900., 500.), (1400., 1000.), (700., 300.)] {
        opened
            .cx
            .simulate_resize(gpui::size(px(size.0), px(size.1)));
        settle(opened.cx);
        assert_eq!(
            place(&mut opened),
            reading,
            "{size:?} keeps the reading place"
        );
        assert!(!following(&mut opened), "{size:?} does not jump to the end");
        assert!(badge(&mut opened).1, "{size:?} keeps Jump to latest");
    }
}

#[gpui::test]
fn content_shrinking_to_fit_while_reading_earlier_work_returns_to_the_latest_prompt(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(long_conversation(), cx));
    settle(opened.cx);
    swipe(&mut opened, 20.);
    assert!(badge(&mut opened).1);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "id": "u0", "role": "user", "text": "Prompt 0" },
                { "id": "a0", "role": "assistant", "text": "Short." },
                { "id": "u1", "role": "user", "text": "Prompt 1" },
                { "id": "a1", "role": "assistant", "text": "Short." },
                { "id": "u2", "role": "user", "text": "Prompt 2" },
                { "id": "a2", "role": "assistant", "text": "Short." }
            ])),
            cx,
        )
    });
    settle(opened.cx);
    assert_eq!(badge(&mut opened), (2, false));
    assert!(opened.cx.debug_bounds("jump-to-latest").is_none());
}

#[gpui::test]
fn a_single_long_prompt_offers_jump_to_latest_without_a_navigator(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "id": "u0", "role": "user", "text": "Only" },
                { "id": "a0", "role": "assistant", "text": "A line of the reply.\n\n".repeat(60) }
            ])),
            cx,
        )
    });
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("prompt-count").is_none());
    swipe(&mut opened, 20.);
    assert!(opened.cx.debug_bounds("prompt-count").is_none());
    click(opened.cx, "jump-to-latest");
    finish_glide(&opened.view, opened.cx);
    assert!(following(&mut opened));
    assert!(opened.cx.debug_bounds("jump-to-latest").is_none());
}

fn long_last_prompt() -> Result<Step<SessionTopic>, CommandError> {
    let text = "A long prompt with enough words to span several lines.\n".repeat(80);
    snapshot(json!([
        { "id": "u0", "role": "user", "text": "First" },
        { "id": "a0", "role": "assistant", "text": "Done." },
        { "id": "u1", "role": "user", "text": text }
    ]))
}

#[gpui::test]
fn show_more_and_less_on_the_last_prompt_keep_the_latest_prompt_and_its_bubble_in_view(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(long_last_prompt(), cx));
    settle(opened.cx);
    let viewport = opened.view.read_with(opened.cx, |view, _| {
        view.transcript.feed().state().viewport_bounds()
    });
    let rest = bubble(&mut opened, "u1").expect("the clamped prompt is drawn");
    click(opened.cx, "user:u1-more");
    settle(opened.cx);
    assert_eq!(badge(&mut opened), (1, false), "Show more keeps 2/2");
    let less = opened
        .cx
        .debug_bounds("user:u1-more")
        .expect("Show less is drawn");
    assert!(
        viewport.top() <= less.top() && less.bottom() <= viewport.bottom(),
        "Show less stays in view: {less:?} in {viewport:?}"
    );
    swipe(&mut opened, 5.);
    assert!(
        !following(&mut opened),
        "reading the expanded prompt pauses following"
    );
    swipe(&mut opened, -10.);
    assert!(following(&mut opened), "returning to the end follows again");
    click(opened.cx, "user:u1-more");
    settle(opened.cx);
    let collapsed = bubble(&mut opened, "u1").expect("the collapsed prompt is drawn");
    assert_eq!(collapsed.size, rest.size, "Show less clamps again");
    assert!(
        viewport.top() <= collapsed.top() && collapsed.bottom() <= viewport.bottom(),
        "the collapsed prompt is in view: {collapsed:?} in {viewport:?}"
    );
    assert_eq!(badge(&mut opened), (1, false), "Show less keeps 2/2");
}
