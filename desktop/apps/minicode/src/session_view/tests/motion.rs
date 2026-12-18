use super::*;
use minicode_connection::minicode_protocol::sessions::{Block, HostSession, SessionSync};
use std::time::Duration;

fn arrival_event(view: &mut SessionView, host: &mut HostSession, cx: &mut Context<SessionView>) {
    host.revision += 1;
    view.step(
        Ok(Step::Event {
            data: SessionSync::Snapshot {
                value: host.clone(),
                window: None,
            },
            cursor: "appearance".into(),
        }),
        cx,
    );
}

#[gpui::test]
fn feed_appearance_plays_for_the_first_prompt_of_a_new_chat(cx: &mut gpui::TestAppContext) {
    let Opened { view, cx, .. } = opened(cx);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    view.update(cx, |view, cx| {
        view.chat.anchor = false;
        view.expect_first_prompt_appearance();
        view.step(
            snapshot(json!([{"id":"first", "role":"user", "text":"First turn"}])),
            cx,
        );
    });
    minicode_launch::testing::render_frame(cx);
    assert!(visible_row(&view, "first", cx).is_some());
    assert!(appearance_count("visible appear") > 0);
}

fn appearance_count(name: &str) -> u32 {
    gpui::frame_stats::take()
        .counters
        .into_iter()
        .find_map(|(counter, count)| (counter == name).then_some(count))
        .unwrap_or(0)
}

fn visible_row(
    view: &Entity<SessionView>,
    id: &str,
    cx: &mut gpui::VisualTestContext,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    view.read_with(cx, |view, _| {
        let row = view.transcript.row_of_block(id)?;
        view.transcript.feed().state().bounds_for_item(row)
    })
}

#[gpui::test]
fn feed_appearance_plays_once_for_a_pending_agent_bubble_and_skips_hydrated_history(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::AgentMessage;

    let Opened { view, cx, .. } = opened(cx);
    let Ok(Step::Snapshot {
        data: SessionSync::Snapshot {
            value: mut host, ..
        },
        ..
    }) = snapshot(json!([
        { "role": "user", "id": "older", "text": "Already here" }
    ]))
    else {
        unreachable!();
    };
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    view.update(cx, |view, cx| view.seed(host.clone(), cx));
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appearance_count("visible appear"), 0);

    host.revision += 1;
    host.session.blocks.push(std::sync::Arc::new(
        serde_json::from_value::<Block>(json!({
            "role": "user", "id": "catch-up", "text": "Settled while the tab was closed"
        }))
        .expect("catch-up message"),
    ));
    view.update(cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: SessionSync::Snapshot {
                    value: host.clone(),
                    window: None,
                },
                cursor: "restore".into(),
            }),
            cx,
        );
    });
    minicode_launch::testing::render_frame(cx);
    assert!(visible_row(&view, "catch-up", cx).is_some());
    assert_eq!(appearance_count("visible appear"), 0);

    let agent: AgentMessage = serde_json::from_value(json!({
        "version": 1, "kind": "task", "from": "other", "to": "s-1",
        "body": "Found the issue", "deliveryId": "finding"
    }))
    .expect("agent delivery");
    host.session.pending_agent_messages.push(agent.clone());
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    assert!(appearance_count("visible appear") > 0);

    cx.executor().advance_clock(Duration::from_millis(330));
    minicode_launch::testing::render_frame(cx);
    gpui::frame_stats::take();
    host.session.pending_agent_messages.clear();
    host.session.blocks.push(std::sync::Arc::new(
        serde_json::from_value::<Block>(json!({
            "role": "user", "id": "incoming", "text": "Agent envelope",
            "acceptedAt": 3, "agentMessages": [agent]
        }))
        .expect("accepted delivery"),
    ));
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    assert!(visible_row(&view, "incoming", cx).is_some());
    assert_eq!(appearance_count("visible appear"), 0);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn feed_appearance_stress_streams_a_long_response_at_the_tail_and_below_the_viewport(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::feed_perf_tests::{
        apply,
        stress::{self, Case, Mutation},
    };
    use gpui::{FollowMode, ListOffset};

    let Opened { view, cx, .. } = opened(cx);
    let stress::Fixture {
        mut host,
        focus,
        mut expected,
        ..
    } = stress::fixture(140, "minicode", Case::Tail);
    host.session.id = "s-1".into();
    let mut header = host.clone();
    header.session.blocks.clear();
    let list = view.update(cx, |view, cx| {
        view.chat.anchor = false;
        view.seed(host, cx);
        let list = view.transcript.feed().state().clone();
        list.set_follow_mode(FollowMode::Tail);
        list
    });
    minicode_launch::testing::render_frame(cx);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();

    let mut moving = 0;
    for frame in 0..96 {
        let updates = (0..4)
            .map(|piece| {
                let next = if frame >= 32 && piece == 0 && frame % 4 == 0 {
                    "\n\n"
                } else {
                    "The **verified** result includes café, 🦀, and inline `code`. "
                };
                Mutation::Sync(Box::new(stress::delta(
                    &mut header,
                    &mut expected,
                    &focus,
                    next,
                )))
            })
            .collect();
        if frame == 48 {
            list.set_follow_mode(FollowMode::Normal);
            list.scroll_to(ListOffset {
                item_ix: 70,
                offset_in_item: px(0.),
            });
            minicode_launch::testing::render_frame(cx);
            gpui::frame_stats::take();
        }
        let before = list.logical_scroll_top();
        view.update(cx, |view, cx| apply(view, updates, cx));
        cx.executor().advance_clock(Duration::from_millis(17));
        minicode_launch::testing::render_frame(cx);
        let visible = appearance_count("visible stream focus");
        if frame < 48 {
            moving += u32::from(visible > 0);
        } else {
            assert_eq!(visible, 0, "offscreen chunks must not lease a frame");
            let after = list.logical_scroll_top();
            assert_eq!(
                (after.item_ix, after.offset_in_item),
                (before.item_ix, before.offset_in_item)
            );
        }
    }
    assert!(moving > 0, "the followed live tail painted focused glyphs");
    let full = expected.get(&focus).expect("entire response");
    assert!(full.len() > 20_000);
    view.read_with(cx, |view, _| {
        assert_eq!(view.transcript.prepared_text(&focus), Some(full.as_str()));
    });
    cx.executor().advance_clock(Duration::from_millis(330));
    list.set_follow_mode(FollowMode::Tail);
    minicode_launch::testing::render_frame(cx);
    assert_eq!(
        appearance_count("visible stream focus"),
        0,
        "returning to older chunks does not replay"
    );
}

#[gpui::test]
fn feed_appearance_paints_new_bubbles_and_visible_chunks_with_stable_geometry(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::SessionStatus;

    let Opened { view, cx, .. } = opened(cx);
    let Ok(Step::Snapshot {
        data: SessionSync::Snapshot {
            value: mut host, ..
        },
        ..
    }) = snapshot(json!([]))
    else {
        unreachable!();
    };
    view.update(cx, |view, cx| {
        view.chat.anchor = false;
        view.seed(host.clone(), cx);
    });
    minicode_launch::testing::render_frame(cx);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();

    host.status = SessionStatus::Running;
    host.session.busy = true;
    host.run_id = Some("run".into());
    host.session.blocks.push(std::sync::Arc::new(
        serde_json::from_value::<Block>(json!({
            "role": "user", "id": "prompt", "text": "Check the output",
            "startedAt": 3, "turn": { "runId": "run", "state": "running" }
        }))
        .expect("user bubble"),
    ));
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    assert!(appearance_count("visible appear") > 0);
    let pressed = visible_row(&view, "prompt", cx).expect("arriving bubble");
    cx.executor().advance_clock(Duration::from_millis(330));
    gpui::frame_stats::take();
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appearance_count("visible appear"), 0);
    assert_eq!(visible_row(&view, "prompt", cx), Some(pressed));

    let mut reply = "The output ![diagram](asset.png) is ".to_owned();
    let update = |host: &mut HostSession, reply: &str| {
        host.session.blocks.truncate(1);
        host.session.blocks.push(std::sync::Arc::new(
            serde_json::from_value::<Block>(json!({
                "role": "assistant", "id": "reply", "text": reply
            }))
            .expect("assistant chunk"),
        ));
    };
    for word in ["stable.", " Café", " 🦀", " **Verified.**"] {
        reply.push_str(word);
        update(&mut host, &reply);
        cx.executor().advance_clock(Duration::from_millis(33));
        view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
        minicode_launch::testing::render_frame(cx);
        assert!(appearance_count("visible stream focus") > 0, "{word}");
    }
    let focused = visible_row(&view, "reply", cx).expect("visible reply");
    cx.executor().advance_clock(Duration::from_millis(300));
    gpui::frame_stats::take();
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appearance_count("visible stream focus"), 0);
    assert_eq!(visible_row(&view, "reply", cx), Some(focused));

    cx.update(|_, cx| cx.set_reduce_motion(true));
    reply.push_str(" Fully visible.");
    update(&mut host, &reply);
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appearance_count("visible stream focus"), 0);
}

#[gpui::test]
fn the_first_send_moves_the_session_composer_from_the_empty_slot_to_its_dock(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let bounds = |opened: &mut Opened| {
        opened.view.read_with(opened.cx, |view, cx| {
            view.composer
                .read(cx)
                .layout_bounds()
                .expect("composer bounds")
        })
    };
    let mut opened = opened;
    let from = bounds(&mut opened);
    opened.view.update(opened.cx, |view, cx| {
        view.undo_send = false;
        view.send("First turn".to_owned(), false, Vec::new(), cx);
        view.step(
            snapshot(json!([{ "id": "first", "role": "user", "text": "First turn" }])),
            cx,
        );
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let start = bounds(&mut opened);
    assert_eq!(start.top(), from.top());
    assert_eq!(start.center().x, from.center().x);
    opened
        .cx
        .executor()
        .advance_clock(Duration::from_millis(120));
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let middle = bounds(&mut opened);
    assert!(middle.top() > start.top(), "{start:?} -> {middle:?}");
    opened
        .cx
        .executor()
        .advance_clock(Duration::from_millis(360));
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    assert!(bounds(&mut opened).top() > middle.top());
}

fn appear_opacity() -> Option<f32> {
    let counters = gpui::frame_stats::take().counters;
    let count = |name: &str| {
        counters
            .iter()
            .find_map(|(counter, count)| (*counter == name).then_some(*count))
    };
    let shown = count("visible appear")?;
    Some(count("visible appear opacity permille").unwrap_or(0) as f32 / shown as f32 / 1000.)
}

fn push_block(host: &mut HostSession, block: serde_json::Value) {
    host.session.blocks.push(std::sync::Arc::new(
        serde_json::from_value::<Block>(block).expect("feed block"),
    ));
}

#[gpui::test]
fn feed_appearance_fades_live_items_in_over_several_frames_and_skips_history_and_growth(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::SessionStatus;

    let Opened { view, cx, .. } = opened(cx);
    let Ok(Step::Snapshot {
        data: SessionSync::Snapshot {
            value: mut host, ..
        },
        ..
    }) = snapshot(json!([
        { "role": "user", "id": "u0", "text": "Earlier question" },
        { "role": "assistant", "id": "a0", "text": "Earlier answer" },
        { "role": "system", "id": "n0", "text": "Earlier notice" }
    ]))
    else {
        unreachable!();
    };
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    view.update(cx, |view, cx| {
        view.chat.anchor = false;
        view.seed(host.clone(), cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appear_opacity(), None, "a session opens without animating");

    host.status = SessionStatus::Running;
    host.session.busy = true;
    host.run_id = Some("run".into());
    push_block(
        &mut host,
        json!({ "role": "user", "id": "u1", "text": "Check the output",
                "startedAt": 3, "turn": { "runId": "run", "state": "running" } }),
    );
    push_block(
        &mut host,
        json!({ "role": "assistant", "id": "a1", "text": "Looking" }),
    );
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    let mut fade = Vec::new();
    for _ in 0..16 {
        minicode_launch::testing::render_frame(cx);
        fade.extend(appear_opacity());
        cx.executor().advance_clock(Duration::from_millis(16));
    }
    let midway = fade
        .iter()
        .filter(|opacity| **opacity > 0.05 && **opacity < 0.95)
        .count();
    assert!(
        midway >= 5,
        "the bubble and reply fade through visible frames: {fade:?}"
    );
    assert!(fade.windows(2).all(|pair| pair[1] >= pair[0]), "{fade:?}");
    assert!(fade.len() < 16, "the fade ends: {fade:?}");

    host.session.blocks.pop();
    push_block(
        &mut host,
        json!({ "role": "assistant", "id": "a1", "text": "Looking at the output now" }),
    );
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    assert_eq!(
        appear_opacity(),
        None,
        "streamed growth does not appear again"
    );

    cx.executor().advance_clock(Duration::from_millis(300));
    push_block(
        &mut host,
        json!({ "role": "system", "id": "n1", "text": "API Error: 529 Overloaded.", "notice": "error" }),
    );
    gpui::frame_stats::take();
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    let notice = appear_opacity();
    assert!(
        cx.debug_bounds("notice-agent:u1-0").is_some(),
        "the notice is drawn"
    );
    assert!(
        notice.is_some_and(|opacity| opacity < 0.5),
        "the notice starts its fade: {notice:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(300));
    host.status = SessionStatus::Idle;
    host.session.busy = false;
    host.run_id = None;
    host.session.blocks.truncate(3);
    push_block(
        &mut host,
        json!({ "role": "user", "id": "u1", "text": "Check the output", "startedAt": 3,
                "turn": { "runId": "run", "state": "failed", "error": "The turn failed" } }),
    );
    push_block(
        &mut host,
        json!({ "role": "assistant", "id": "a1", "text": "Looking at the output now" }),
    );
    push_block(
        &mut host,
        json!({ "role": "system", "id": "n1", "text": "API Error: 529 Overloaded.", "notice": "error" }),
    );
    gpui::frame_stats::take();
    view.update(cx, |view, cx| arrival_event(view, &mut host, cx));
    minicode_launch::testing::render_frame(cx);
    let failure = appear_opacity();
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1").is_some(),
        "the failure card is drawn"
    );
    assert!(
        failure.is_some_and(|opacity| opacity < 0.5),
        "only the failure card starts a fade: {failure:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(300));
    gpui::frame_stats::take();
    minicode_launch::testing::render_frame(cx);
    assert_eq!(appear_opacity(), None);
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(
        appear_opacity(),
        None,
        "an ended appearance requests no frames"
    );
}
