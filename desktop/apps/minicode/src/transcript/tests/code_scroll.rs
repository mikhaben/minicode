use super::*;
use gpui::{ListOffset, Modifiers};

fn wide_line() -> String {
    format!(
        "cd /tmp/p1 && {}",
        (0..60)
            .map(|at| format!("STEP_{at:02}=on "))
            .collect::<String>()
    )
}

fn wide_reply(open: bool) -> String {
    let fence = if open { "" } else { "```\n\nThen wait.\n" };
    format!("Run this:\n\n```sh\n{}\n{fence}", wide_line())
}

fn filler() -> String {
    "A long settled paragraph that keeps the feed tall. ".repeat(6) + "\n\n"
}

fn conversation(reply: &str, later_turns: usize) -> HostSession {
    let mut blocks = vec![
        json!({ "role": "user", "id": "u1", "text": "Show the command" }),
        json!({ "role": "assistant", "id": "a1", "text": reply }),
    ];
    for turn in 0..later_turns {
        blocks.push(json!({ "role": "user", "id": format!("u{}", turn + 2), "text": "More" }));
        blocks.push(json!({ "role": "assistant", "id": format!("a{}", turn + 2),
            "text": filler().repeat(40) }));
    }
    session(Value::Array(blocks))
}

fn mount_conversation<'a>(
    host_session: &HostSession,
    cx: &'a mut TestAppContext,
) -> (Entity<Host>, &'a mut VisualTestContext) {
    let mut transcript = Transcript::default();
    transcript.sync(host_session);
    mount_host(transcript, cx)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn swipe(cx: &mut VisualTestContext, at: Point<Pixels>, delta: ScrollDelta, phase: TouchPhase) {
    cx.simulate_event(ScrollWheelEvent {
        position: at,
        delta,
        modifiers: Modifiers::none(),
        touch_phase: phase,
    });
    cx.run_until_parked();
}

fn trackpad(cx: &mut VisualTestContext, at: Point<Pixels>, x: f32, y: f32) {
    swipe(
        cx,
        at,
        ScrollDelta::Pixels(point(px(x), px(y))),
        TouchPhase::Started,
    );
}

fn feed_top(host: &Entity<Host>, cx: &mut VisualTestContext) -> (usize, Pixels) {
    host.read_with(cx, |host, _| {
        let top = host.transcript.feed().state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    })
}

fn bring_code_into_view(host: &Entity<Host>, cx: &mut VisualTestContext) {
    host.read_with(cx, |host, _| {
        host.transcript.feed().state().scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        })
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let viewport = host.read_with(cx, |host, _| {
        host.transcript.feed().state().viewport_bounds()
    });
    let code = drawn(cx, "markdown-code-body");
    host.read_with(cx, |host, _| {
        host.transcript
            .feed()
            .state()
            .scroll_by(code.top() - viewport.top() - px(120.))
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn a_wide_code_block_in_the_feed_scrolls_sideways_under_a_trackpad_and_a_shift_wheel(
    cx: &mut TestAppContext,
) {
    let (host, cx) = mount_conversation(&conversation(&wide_reply(false), 0), cx);
    let lines = drawn(cx, "markdown-code-lines");
    let body = drawn(cx, "markdown-code-body");
    assert!(
        lines.size.width > body.size.width,
        "{lines:?} is wider than {body:?}"
    );
    let pinned = [
        "markdown-code-header",
        "markdown-code-copy",
        "markdown-code-gutter",
    ]
    .map(|selector| drawn(cx, selector));
    let feed = feed_top(&host, cx);
    trackpad(cx, body.center(), -120., 0.);
    assert_eq!(
        drawn(cx, "markdown-code-lines").left(),
        lines.left() - px(120.),
        "a sideways trackpad swipe scrolls the code"
    );
    for (selector, before) in [
        "markdown-code-header",
        "markdown-code-copy",
        "markdown-code-gutter",
    ]
    .into_iter()
    .zip(pinned)
    {
        assert_eq!(drawn(cx, selector), before, "{selector} stays put");
    }
    assert_eq!(feed_top(&host, cx), feed, "the feed does not move");
    let scrolled = drawn(cx, "markdown-code-lines").left();
    cx.simulate_event(ScrollWheelEvent {
        position: body.center(),
        delta: ScrollDelta::Lines(point(-2., 0.)),
        modifiers: Modifiers::shift(),
        touch_phase: TouchPhase::Moved,
    });
    cx.run_until_parked();
    assert!(
        drawn(cx, "markdown-code-lines").left() < scrolled,
        "a shift wheel, which the platform turns sideways, scrolls the code further"
    );
    assert_eq!(feed_top(&host, cx), feed, "the feed still does not move");
}

#[gpui::test]
fn a_vertical_or_mostly_vertical_swipe_over_a_code_block_scrolls_the_feed_and_not_the_code(
    cx: &mut TestAppContext,
) {
    let (host, cx) = mount_conversation(&conversation(&wide_reply(false), 3), cx);
    bring_code_into_view(&host, cx);
    for (x, y) in [(0., -90.), (-25., -90.)] {
        let lines = drawn(cx, "markdown-code-lines");
        let body = drawn(cx, "markdown-code-body");
        let feed = feed_top(&host, cx);
        trackpad(cx, body.center(), x, y);
        assert_ne!(feed_top(&host, cx), feed, "({x}, {y}) scrolls the feed");
        let moved = drawn(cx, "markdown-code-lines");
        assert_eq!(moved.left(), lines.left(), "({x}, {y}) leaves the code");
        assert_eq!(moved.top(), lines.top() + px(y), "the code rides the feed");
    }
}

#[gpui::test]
fn a_code_blocks_sideways_offset_survives_streaming_and_leaving_the_feeds_view(
    cx: &mut TestAppContext,
) {
    let (host, cx) = mount_conversation(&conversation(&wide_reply(true), 0), cx);
    let one_line = drawn(cx, "markdown-code-lines");
    let start = one_line.left();
    let body = drawn(cx, "markdown-code-body");
    trackpad(cx, body.center(), -200., 0.);
    let scrolled = start - px(200.);
    assert_eq!(drawn(cx, "markdown-code-lines").left(), scrolled);
    let streamed = format!("{}{}\n", wide_reply(true), wide_line());
    let sync = |cx: &mut VisualTestContext, later_turns| {
        host.update(cx, |host, cx| {
            host.transcript.sync(&conversation(&streamed, later_turns));
            cx.notify();
        });
        cx.run_until_parked();
    };
    sync(cx, 0);
    let grown = drawn(cx, "markdown-code-lines");
    assert!(
        grown.size.height > one_line.size.height,
        "the streamed line is drawn"
    );
    assert_eq!(
        grown.left(),
        scrolled,
        "a streamed line keeps the block where it was scrolled"
    );
    sync(cx, 4);
    let last = host.read_with(cx, |host, _| host.transcript.feed().rows().len() - 1);
    host.read_with(cx, |host, _| {
        host.transcript.feed().state().scroll_to(ListOffset {
            item_ix: last,
            offset_in_item: px(0.),
        })
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("markdown-code-lines").is_none(),
        "the reply left the feed's drawn rows"
    );
    host.read_with(cx, |host, _| {
        host.transcript.feed().state().scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        })
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        drawn(cx, "markdown-code-lines").left(),
        scrolled,
        "scrolling back finds the block where it was left"
    );
}
