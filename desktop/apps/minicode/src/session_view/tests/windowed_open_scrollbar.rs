use gpui::{Modifiers, MouseButton, point};
use minicode_ui::scrollbar::thumb;

use super::*;

fn tall_turns(
    range: std::ops::Range<usize>,
    needles: &[usize],
    tall_turn: Option<usize>,
) -> serde_json::Value {
    let mut blocks = Vec::with_capacity(range.len() * 2);
    for i in range {
        let marker = if needles.contains(&i) {
            "needle_term"
        } else {
            "ordinary_term"
        };
        blocks.push(json!({
            "role": "user",
            "id": format!("u{i}"),
            "text": format!("Prompt {i}"),
            "durationMs": 1200,
            "turn": { "runId": format!("r{i}"), "state": "settled" }
        }));
        let body = if tall_turn == Some(i) {
            (0..60)
                .map(|line| format!("Tall reply paragraph {line} for turn {i} ({marker})."))
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            format!("Reply {i} mentioning {marker} with **markdown** and `code_{i}`.")
        };
        blocks.push(json!({
            "role": "assistant",
            "id": format!("a{i}"),
            "text": body
        }));
    }
    json!(blocks)
}

fn blocks_of(value: serde_json::Value) -> Vec<Arc<Block>> {
    serde_json::from_value::<Vec<Block>>(value)
        .expect("synthetic blocks")
        .into_iter()
        .map(Arc::new)
        .collect()
}

fn scrollbar_geometry(
    session: &mut Opened,
) -> (gpui::Bounds<gpui::Pixels>, minicode_ui::scrollbar::Thumb) {
    let feed = session
        .cx
        .debug_bounds(feed::FEED)
        .expect("mounted feed bounds");
    let shown = session.view.read_with(session.cx, |view, _| {
        let state = view.transcript().feed().state();
        let viewport = state.viewport_bounds().size.height;
        let max_offset = state.max_offset_for_scrollbar().y;
        let scrolled = -state.scroll_px_offset_for_scrollbar().y;
        thumb(viewport, max_offset, scrolled).expect("scrollable feed renders a thumb")
    });
    (feed, shown)
}

fn hover_scrollbar(session: &mut Opened, y: gpui::Pixels) -> gpui::Point<gpui::Pixels> {
    let feed = session
        .cx
        .debug_bounds(feed::FEED)
        .expect("mounted feed bounds");
    let pos = point(feed.right() - px(3.), y);
    session.cx.simulate_mouse_move(pos, None, Modifiers::none());
    settle(session.cx);
    pos
}

#[gpui::test]
fn mounted_scrollbar_track_paging_and_thumb_drag_supersede_pending_find_and_reveal(
    cx: &mut gpui::TestAppContext,
) {
    let needles = [5, 15, 45];
    let mut session = opened(cx);
    session.view.update_in(session.cx, |view, window, cx| {
        view.step(
            windowed_snapshot(tall_turns(40..60, &needles, None), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &needles, None)),
                before: None,
            },
            cx,
        );
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
        view.find_step(1, cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.shown.as_deref(), Some("a15"));
        assert_eq!(view.find.active, 1);
    });

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(tall_turns(40..60, &needles, None), true),
            cx,
        );
    });
    settle(session.cx);

    let (feed_bounds, shown) = scrollbar_geometry(&mut session);
    let track_click_y = if shown.top > px(20.) {
        feed_bounds.top() + px(8.)
    } else {
        feed_bounds.bottom() - px(8.)
    };
    let track_point = hover_scrollbar(&mut session, track_click_y);
    let offset_before_track = session.view.read_with(session.cx, |view, _| {
        view.transcript()
            .feed()
            .state()
            .scroll_px_offset_for_scrollbar()
            .y
    });
    session
        .cx
        .simulate_mouse_down(track_point, MouseButton::Left, Modifiers::none());
    session
        .cx
        .simulate_mouse_up(track_point, MouseButton::Left, Modifiers::none());
    settle(session.cx);

    let (rows_before_track, top_after_track, offset_after_track) =
        session.view.read_with(session.cx, |view, _| {
            let state = view.transcript().feed().state();
            (
                view.transcript().feed().rows().len(),
                state.logical_scroll_top(),
                state.scroll_px_offset_for_scrollbar().y,
            )
        });
    assert_ne!(
        offset_after_track, offset_before_track,
        "clicking the scrollbar track must page the feed: {offset_before_track:?} -> {offset_after_track:?}"
    );

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &needles, None)),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before_track;
        let top = view.transcript().feed().state().logical_scroll_top();
        let a15_row = view.transcript().row_of_block("a15").expect("a15 hydrated");
        assert_eq!(
            top.item_ix,
            top_after_track.item_ix + added,
            "track paging on mounted scrollbar must prevent delayed Find restore from yanking back to a15 (row {a15_row})"
        );
    });

    session.view.update_in(session.cx, |view, window, cx| {
        view.close_find(window, cx);
        view.step(
            windowed_snapshot(tall_turns(40..60, &needles, None), true),
            cx,
        );
        view.reveal_block("u5", cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), Some("u5"));
    });

    let (feed_bounds, shown) = scrollbar_geometry(&mut session);
    let thumb_y = feed_bounds.top() + shown.top + shown.height / 2.;
    let drag_start = hover_scrollbar(&mut session, thumb_y);
    let drag_end_y = if shown.top > px(40.) {
        feed_bounds.top() + px(24.)
    } else {
        feed_bounds.bottom() - px(24.)
    };
    let drag_end = point(drag_start.x, drag_end_y);
    let offset_before_drag = session.view.read_with(session.cx, |view, _| {
        view.transcript()
            .feed()
            .state()
            .scroll_px_offset_for_scrollbar()
            .y
    });
    session
        .cx
        .simulate_mouse_down(drag_start, MouseButton::Left, Modifiers::none());
    session
        .cx
        .simulate_mouse_move(drag_end, Some(MouseButton::Left), Modifiers::none());
    session
        .cx
        .simulate_mouse_up(drag_end, MouseButton::Left, Modifiers::none());
    settle(session.cx);

    let (rows_before_drag, top_after_drag, offset_after_drag) =
        session.view.read_with(session.cx, |view, _| {
            assert_eq!(
                view.transcript().pending_reveal(),
                None,
                "dragging the mounted scrollbar thumb must cancel a pending unloaded reveal"
            );
            let state = view.transcript().feed().state();
            (
                view.transcript().feed().rows().len(),
                state.logical_scroll_top(),
                state.scroll_px_offset_for_scrollbar().y,
            )
        });
    assert_ne!(
        offset_after_drag, offset_before_drag,
        "dragging the mounted scrollbar thumb must move the feed: {offset_before_drag:?} -> {offset_after_drag:?}"
    );

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &needles, None)),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before_drag;
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix,
            top_after_drag.item_ix + added,
            "arriving older history after thumb drag must keep the thumb-dragged position"
        );
    });
}

#[gpui::test]
fn tall_assistant_reply_footer_anchor_restores_to_footer_row_not_prose_start(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(tall_turns(40..60, &[], Some(15)), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &[], Some(15))),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    let (prose_row, footer_row) = session.view.read_with(session.cx, |view, _| {
        let prose = view
            .transcript()
            .row_of_block("a15")
            .expect("a15 prose row");
        let u16 = view
            .transcript()
            .row_of_block("u16")
            .expect("u16 next turn");
        assert_eq!(
            u16,
            prose + 2,
            "completed assistant turn with prose has a distinct item row and tail footer row"
        );
        (prose, prose + 1)
    });

    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: footer_row,
            offset_in_item: px(6.),
        });
        cx.notify();
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(tall_turns(40..60, &[], Some(15)), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &[], Some(15))),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let restored_prose = view.transcript().row_of_block("a15").expect("a15 restored");
        let expected_footer = restored_prose + 1;
        let top = view.transcript().feed().state().logical_scroll_top();
        assert!(!view.transcript().feed().is_following());
        assert_eq!(
            top.item_ix, expected_footer,
            "viewport starting in a tall reply's footer must restore to its footer row ({expected_footer}), not prose start ({restored_prose})"
        );
        assert_eq!(top.offset_in_item, px(6.));
    });

    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: prose_row,
            offset_in_item: px(120.),
        });
        cx.notify();
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(tall_turns(40..60, &[], Some(15)), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_of(tall_turns(0..40, &[], Some(15))),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let restored_prose = view.transcript().row_of_block("a15").expect("a15 restored");
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix, restored_prose,
            "viewport starting in a tall reply's prose must restore to the prose row"
        );
        assert_eq!(top.offset_in_item, px(120.));
    });
}
