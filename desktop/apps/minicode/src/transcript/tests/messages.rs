use super::*;

fn interjected(text: &str) -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme",
          "turn": { "runId": "r1", "state": "running", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Looking at the theme." },
        { "role": "system", "id": "i1", "text": text,
          "interjection": { "customType": "advisor", "severity": "concern" } }
    ]))
}

#[gpui::test]
fn a_live_interjection_is_a_divider_that_offers_more_only_when_its_note_runs_past_two_lines(
    cx: &mut TestAppContext,
) {
    let long = "The palette change also touches the charts. ".repeat(40);
    let (_, cx) = mount(&interjected(&long), cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let divider = cx.debug_bounds("interjection-i1").expect("the divider");
    let reply = cx.debug_bounds("reply-a1").expect("the reply before it");
    assert!(reply.bottom() <= divider.top());
    let more = cx
        .debug_bounds("interjection-i1-more")
        .expect("a long note offers more");
    cx.simulate_click(more.center(), Modifiers::none());
    let opened = cx.debug_bounds("interjection-i1").expect("the divider");
    assert!(
        opened.size.height > divider.size.height,
        "{opened:?} shows the whole note, past {divider:?}"
    );
}

#[gpui::test]
fn a_short_interjection_has_nothing_more_to_offer(cx: &mut TestAppContext) {
    let (_, cx) = mount(&interjected("Check the charts."), cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("interjection-i1").is_some());
    assert!(cx.debug_bounds("interjection-i1-more").is_none());
}

#[gpui::test]
fn a_long_message_shows_four_lines_until_asked_for_more_and_a_short_one_offers_none(
    cx: &mut TestAppContext,
) {
    let long = "Make the theme follow the system appearance, please. ".repeat(30);
    let asked = session(json!([
        { "role": "user", "id": "u1", "text": long, "startedAt": 1_700_000_000_000_i64 },
        { "role": "assistant", "id": "a1", "text": "Done." },
        { "role": "user", "id": "u2", "text": "Thanks" },
    ]));
    let (_, cx) = mount(&asked, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("user:u2-more").is_none(),
        "a short message has no more"
    );
    let clamped = cx.debug_bounds("bubble-user:u1").expect("the long message");
    let more = cx
        .debug_bounds("user:u1-more")
        .expect("a long message offers more");
    assert!(
        more.top() >= clamped.bottom(),
        "Show more sits under the bubble, not inside it: {more:?} {clamped:?}"
    );
    let copy = cx.debug_bounds("user:u1-copy").expect("its copy button");
    assert!(
        more.right() <= copy.left(),
        "Show more precedes Copy without overlap"
    );
    assert!(
        (more.center().y - copy.center().y).abs() < px(1.),
        "Show more shares the actions band: {more:?} {copy:?}"
    );
    assert_eq!(
        more.size.height, copy.size.height,
        "Show more is as tall as the icon buttons beside it"
    );
    cx.simulate_click(more.center(), Modifiers::none());
    let opened = cx.debug_bounds("bubble-user:u1").expect("the long message");
    assert!(
        opened.size.height > clamped.size.height,
        "{opened:?} shows all of it, past {clamped:?}"
    );
}

#[gpui::test]
fn another_sessions_long_message_ends_its_left_aligned_actions_with_show_more(
    cx: &mut TestAppContext,
) {
    let long = "Role: implementer. Fix the native gate before delivery. ".repeat(20);
    let asked = session(json!([
        { "role": "user", "id": "u1", "text": long, "startedAt": NINE_AM_UTC,
          "actor": { "kind": "agent", "sessionId": "parent1" } },
        { "role": "assistant", "id": "a1", "text": "On it." },
    ]));
    let (_, cx) = mount(&asked, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bubble = cx
        .debug_bounds("bubble-user:u1")
        .expect("the parent's message");
    let row = cx.debug_bounds("user:u1-actions").expect("its actions row");
    let more = cx
        .debug_bounds("user:u1-more")
        .expect("a long message offers more");
    let time = cx.debug_bounds("user:u1-time").expect("its time");
    assert_eq!(row.left(), bubble.left(), "the actions stay left-aligned");
    assert!(
        time.right() <= more.left(),
        "Show more sits at the row's inner end, as a person's message keeps it: {time:?} {more:?}"
    );
}

#[gpui::test]
fn show_more_and_less_share_a_non_overlapping_actions_row_at_narrow_widths(
    app: &mut TestAppContext,
) {
    for width in [240., 360., 800.] {
        let asked = session(json!([
            {"role":"user", "id":"u1", "text":"Please keep the picture and update the theme. ".repeat(8),
             "startedAt":NINE_AM_UTC, "attachments":[
                {"name":"image.png", "mimeType":"image/png", "kind":"image", "size":2}
             ]},
            {"role":"assistant", "id":"a1", "text":"Reply"}
        ]));
        let (_, cx) = mount(&asked, app);
        cx.simulate_resize(size(px(width), px(640.)));
        cx.run_until_parked();
        for label in [SHOW_MORE, SHOW_LESS] {
            let bubble = cx
                .debug_bounds("bubble-user:u1")
                .expect("the narrow bubble");
            let row = cx.debug_bounds("user:u1-actions").expect("the actions row");
            let controls = [
                "user:u1-more",
                "user:u1-copy",
                "user:u1-note",
                "user:u1-time",
            ]
            .map(|selector| cx.debug_bounds(selector).expect("an action"));
            for pair in controls.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].left(),
                    "{label} controls overlap at {width}: {pair:?}"
                );
                assert!(
                    (pair[0].center().y - pair[1].center().y).abs() < px(1.),
                    "{label} controls must share one row at {width}: {pair:?}"
                );
            }
            assert_eq!(row.right(), bubble.right(), "actions stay right-aligned");
            assert!(
                row.top() >= bubble.bottom(),
                "actions stay below the bubble"
            );
            if width == 240. {
                assert!(
                    row.left() < bubble.left(),
                    "a wide row extends left of the narrow bubble"
                );
            }
            let reply = cx.debug_bounds("reply-a1").expect("the following reply");
            assert_eq!(
                reply.top() - row.bottom(),
                px(ROW_PAD_BOTTOM + USER_PAD_TOP),
                "Show more preserves the message gap"
            );
            cx.simulate_click(controls[0].center(), Modifiers::none());
            cx.run_until_parked();
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn worked_for_paints_with_the_same_ink_as_the_footer_time() {
    use gpui::{PlatformTextSystem, TestDispatcher, frame_stats};
    use gpui_apple::AppleTextSystem;
    use std::{borrow::Cow, sync::Arc};

    let text = AppleTextSystem::new();
    text.add_fonts(vec![Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("Inter test font");
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
    let seen = Rc::new(RefCell::new(Vec::new()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let seen = seen.clone();
        move |scene, _, scale, _, _| {
            *seen.borrow_mut() = scene
                .monochrome_sprites
                .iter()
                .map(|sprite| (sprite.bounds.map(|v| px(v.0 / scale)), sprite.color))
                .chain(
                    scene
                        .subpixel_sprites
                        .iter()
                        .map(|sprite| (sprite.bounds.map(|v| px(v.0 / scale)), sprite.color)),
                )
                .collect::<Vec<_>>();
        }
    });
    let mut transcript = Transcript::default();
    transcript.set_open_history(Rc::new(|_, _, _, _| {}));
    transcript.sync(&settled_turn("settled", json!({})));
    let (host, cx) = mount_host(transcript, &mut app);
    for open in [false, true] {
        if open {
            host.update(cx, |host, cx| {
                let focus = minicode_ui::focus::ButtonFocus::new(cx);
                host.transcript.toggle_history("agent:u1", focus);
                cx.notify();
            });
            cx.run_until_parked();
        }
        let mut colors = |selector| {
            let bounds = cx.debug_bounds(selector).expect("footer control");
            seen.borrow()
                .iter()
                .filter(|(glyph, _)| bounds.contains(&glyph.center()))
                .map(|(_, color)| *color)
                .collect::<Vec<_>>()
        };
        let time = colors("turn-time-agent:u1");
        let worked = colors("worked-for-agent:u1");
        assert!(
            !time.is_empty() && !worked.is_empty(),
            "both labels must paint real glyphs"
        );
        assert!(
            worked.iter().all(|ink| *ink == time[0]),
            "Worked for must match the time, history open={open}: {worked:?} versus {time:?}"
        );
    }
    frame_stats::stop_observing_draws();
}

#[gpui::test]
fn user_actions_leave_the_same_gap_as_a_reply_footer(app: &mut TestAppContext) {
    let asked = session(json!([
        {"role":"user", "id":"u1", "text":"First", "durationMs":65000, "startedAt":NINE_AM_UTC, "turn":{"runId":"r1", "state":"settled", "dispatchedAt":NINE_AM_UTC}},
        {"role":"assistant", "id":"a1", "text":"Reply"},
        {"role":"user", "id":"u2", "text":"Next", "durationMs":65000, "startedAt":NINE_AM_UTC, "turn":{"runId":"r2", "state":"settled", "dispatchedAt":NINE_AM_UTC}},
        {"role":"assistant", "id":"a2", "text":"Another reply"}
    ]));
    let (_, cx) = mount(&asked, app);
    let actions = cx.debug_bounds("user:u1-actions").expect("user actions");
    let reply = cx.debug_bounds("reply-a1").expect("next reply");
    let foot = cx.debug_bounds("turn-foot-agent:u1").expect("reply footer");
    let bubble = cx.debug_bounds("bubble-user:u2").expect("next bubble");
    let user_gap = reply.top() - actions.bottom();
    let reply_gap = bubble.top() - foot.bottom();
    assert!(reply_gap > px(0.));
    assert_eq!(
        user_gap, reply_gap,
        "user actions and reply footers need equal breathing room"
    );
}

#[gpui::test]
fn attachment_only_messages_offer_copy(app: &mut TestAppContext) {
    for attachments in [
        json!([{"name":"photo.png", "mimeType":"image/png", "kind":"image", "size":2}]),
        json!([{"name":"kept.txt", "mimeType":"text/plain", "kind":"file", "size":2}]),
        json!([
            {"name":"photo.png", "mimeType":"image/png", "kind":"image", "size":2},
            {"name":"kept.txt", "mimeType":"text/plain", "kind":"file", "size":2}
        ]),
    ] {
        let asked = session(json!([
            {"role":"user", "id":"u1", "text":"", "attachments":attachments}
        ]));
        let (seen, cx) = mount(&asked, app);
        let copy = cx
            .debug_bounds("user:u1-copy")
            .expect("attachments offer Copy");
        cx.simulate_click(copy.center(), Modifiers::none());
        assert_eq!(
            *seen.turn_copies.borrow(),
            vec![("user:u1".into(), "".into())]
        );
    }
}

#[gpui::test]
fn a_messages_copy_button_copies_what_the_user_wrote(cx: &mut TestAppContext) {
    let asked = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "startedAt": 1_700_000_000_000_i64 },
    ]));
    let (seen, cx) = mount(&asked, cx);
    let bubble = cx.debug_bounds("bubble-user:u1").expect("the message");
    let copy = cx.debug_bounds("user:u1-copy").expect("its copy button");
    assert!(bubble.bottom() <= copy.top(), "under the bubble");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(
        *seen.turn_copies.borrow(),
        vec![("user:u1".to_owned(), "Fix the theme".to_owned())]
    );
}

#[gpui::test]
fn only_the_last_turn_a_rewinding_harness_can_drop_offers_edit_and_editing_outlines_it(
    app: &mut TestAppContext,
) {
    let blocks = json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "Now the rail", "turn": { "runId": "r2", "state": "settled" } },
        { "role": "assistant", "id": "a2", "text": "Done." },
    ]);
    let mut on_claude = Transcript::default();
    on_claude.sync(&session(blocks.clone()));
    let (_, cx) = mount_host(on_claude, app);
    assert!(
        cx.debug_bounds("user:u2-edit").is_none(),
        "claude cannot drop a turn"
    );
    let mut on_pi = session(blocks);
    on_pi.session.harness = "pi".parse().expect("a harness");
    let mut transcript = Transcript::default();
    transcript.sync(&on_pi);
    let (host, cx) = mount_host(transcript, app);
    assert!(cx.debug_bounds("user:u1-edit").is_none(), "an earlier turn");
    assert!(cx.debug_bounds("bubble-user:u2-editing").is_none());
    let edit = cx
        .debug_bounds("user:u2-edit")
        .expect("the last turn offers edit");
    cx.simulate_click(edit.center(), Modifiers::none());
    assert!(host.read_with(cx, |host, _| host.editing));
    let bubble = cx.debug_bounds("bubble-user:u2").expect("the message");
    let outline = cx
        .debug_bounds("bubble-user:u2-editing")
        .expect("the edited message is outlined");
    assert!(outline.contains(&bubble.origin) && outline.size.width > bubble.size.width);
}

#[gpui::test]
fn a_draft_sends_or_removes_itself_and_leaves_edit_to_the_last_sent_turn(cx: &mut TestAppContext) {
    let mut drafted = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "d1", "text": "Then the rail", "draft": true },
    ]));
    drafted.session.harness = "pi".parse().expect("a harness");
    let mut transcript = Transcript::default();
    transcript.sync(&drafted);
    let (host, cx) = mount_host(transcript, cx);
    assert!(
        cx.debug_bounds("user:d1-edit").is_none(),
        "a draft was never sent"
    );
    assert!(
        cx.debug_bounds("user:u1-edit").is_some(),
        "the last sent turn"
    );
    let bubble = cx.debug_bounds("bubble-user:d1").expect("the draft");
    for (selector, kind) in [
        ("user:d1-remove-draft", "remove"),
        ("user:d1-send-draft", "send"),
    ] {
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("the draft's {kind}"));
        assert!(bubble.contains(&at.center()), "{kind} sits in the draft");
        cx.simulate_click(at.center(), Modifiers::none());
        let last = host.read_with(cx, |host, _| host.drafts.last().cloned());
        assert_eq!(last, Some((kind, "d1".to_owned())));
    }
}

#[gpui::test]
fn a_message_saves_as_a_note_under_its_block_and_a_carried_note_shows_in_its_bubble(
    cx: &mut TestAppContext,
) {
    let asked = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme" },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "Use this",
          "noteCard": { "id": "n9", "slug": "theme", "title": "Theme plan" } },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&asked);
    let (host, cx) = mount_host(transcript, cx);
    let save = cx.debug_bounds("user:u1-note").expect("its note button");
    cx.simulate_click(save.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.notes.clone()),
        vec![("u1".to_owned(), "Fix the theme".to_owned())]
    );
    let bubble = cx.debug_bounds("bubble-user:u2").expect("the message");
    let card = cx.debug_bounds("note-card-n9").expect("its note card");
    assert!(bubble.contains(&card.origin) && bubble.contains(&card.bottom_right()));
}

#[gpui::test]
fn another_sessions_message_sits_left_under_its_sender_who_opens_when_listed(
    cx: &mut TestAppContext,
) {
    let mut asked = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "The rail is done", "turn": { "runId": "r2", "state": "settled" },
          "actor": { "kind": "agent", "sessionId": "child1" } },
        { "role": "assistant", "id": "a2", "text": "Thanks." },
        { "role": "user", "id": "u3", "text": "Me too", "turn": { "runId": "r3", "state": "settled" },
          "actor": { "kind": "agent", "sessionId": "gone" } },
        { "role": "assistant", "id": "a3", "text": "Noted." },
    ]));
    asked.session.harness = "pi".parse().expect("a harness");
    let mut transcript = Transcript::default();
    transcript.sync(&asked);
    transcript.set_senders(HashMap::from([(
        "child1".to_owned(),
        AgentSender {
            title: "Rail".to_owned(),
            harness: "claude".parse().expect("a harness"),
            row_id: "child1-row".to_owned(),
            running: false,
        },
    )]));
    let (host, cx) = mount_host(transcript, cx);
    let mine = cx
        .debug_bounds("bubble-user:u1")
        .expect("the user's message");
    let theirs = cx
        .debug_bounds("bubble-user:u2")
        .expect("the agent's message");
    let sender = cx.debug_bounds("user:u2-sender").expect("its sender");
    assert!(
        theirs.left() < mine.left(),
        "{theirs:?} sits left of {mine:?}"
    );
    assert!(sender.bottom() <= theirs.top() && sender.left() == theirs.left());
    assert!(
        cx.debug_bounds("user:u3-edit").is_none(),
        "nobody here typed it"
    );
    cx.simulate_click(sender.center(), Modifiers::none());
    let unknown = cx
        .debug_bounds("user:u3-sender")
        .expect("an unlisted sender");
    cx.simulate_click(unknown.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.opened.clone()),
        vec!["child1-row".to_owned()]
    );
}

#[gpui::test]
fn a_childs_feed_heads_its_parents_messages_with_the_parents_title_alone(cx: &mut TestAppContext) {
    let mut asked = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "turn": { "runId": "r1", "state": "settled" },
          "actor": { "kind": "agent", "sessionId": "parent1" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
    ]));
    asked.session.parent_session_id = Some("parent1".to_owned());
    let mut transcript = Transcript::default();
    transcript.sync(&asked);
    transcript.set_senders(HashMap::from([(
        "parent1".to_owned(),
        AgentSender {
            title: "claude \u{b7} Minicode Fixes".to_owned(),
            harness: "claude".parse().expect("a harness"),
            row_id: "parent1-row".to_owned(),
            running: true,
        },
    )]));
    let (_, cx) = mount_host(transcript, cx);
    let sender = cx
        .debug_bounds("user:u1-sender")
        .expect("the parent's header");
    let message = cx
        .debug_bounds("bubble-user:u1")
        .expect("the parent's message");
    assert!(sender.bottom() <= message.top() && sender.left() == message.left());
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let named = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .into_iter()
            .any(|control| control.name == "Message from Minicode Fixes")
    });
    assert!(
        named,
        "the header names the parent without its harness prefix"
    );
}

#[gpui::test]
fn a_handed_off_message_says_where_it_came_from_and_a_wake_has_no_feed_line(
    cx: &mut TestAppContext,
) {
    let handed = session(json!([
        { "role": "user", "id": "u1", "text": "Carry on",
          "handoff": { "from": "codex", "model": "gpt-5", "messages": 12, "omitted": 3 } },
        { "role": "assistant", "id": "a1", "text": "Carrying on." },
        { "role": "user", "id": "u2", "text": "", "wake": { "reason": "background", "summary": "Tests passed" },
          "turn": { "runId": "r2", "state": "settled", "dispatchedAt": 2 } },
        { "role": "assistant", "id": "a2", "text": "All green." },
    ]));
    let (_, cx) = mount(&handed, cx);
    let handoff = cx
        .debug_bounds("handoff-user:u1")
        .expect("the handoff line");
    let bubble = cx.debug_bounds("bubble-user:u1").expect("the message");
    assert!(
        handoff.bottom() <= bubble.top(),
        "above the message it carried"
    );
    assert!(cx.debug_bounds("wake-agent:u2").is_none());
    assert!(
        cx.debug_bounds("bubble-user:u2").is_none(),
        "nobody typed a wake"
    );
}

#[gpui::test]
fn a_wake_heading_opens_its_history_above_the_reply(cx: &mut TestAppContext) {
    for wake in [
        json!({ "reason": "background", "summary": "Tests passed" }),
        json!({ "reason": "fallback" }),
        json!({ "reason": "harness" }),
    ] {
        let woken = session(json!([
            { "role": "user", "id": "u1", "text": "", "wake": wake,
              "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
            { "role": "assistant", "id": "a1", "text": "All green." },
            { "role": "assistant", "id": "a2", "text": "Ready." }
        ]));
        let (_, cx) = mount_history(&woken, cx);
        let heading = cx
            .debug_bounds("wake-agent:u1")
            .expect("the wake heads its history");
        let reply = cx.debug_bounds("reply-a1").expect("the woken reply");
        assert!(
            heading.bottom() <= reply.top(),
            "the reason precedes the history"
        );
    }
}

#[gpui::test]
fn a_run_that_died_opens_itself_onto_the_reason(cx: &mut TestAppContext) {
    let died = delegated(
        "failed",
        json!({ "name": "Review the auth flow", "steps": [] }),
        Some("The provider refused the request."),
    );
    let (_, cx) = mount_history(&died, cx);
    assert!(
        cx.debug_bounds("subagent-g1-trail").is_some(),
        "the reason is not behind a click"
    );
}

#[gpui::test]
fn a_run_with_nothing_to_show_yet_does_not_open(cx: &mut TestAppContext) {
    let starting = delegated(
        "in_progress",
        json!({ "name": "Review", "steps": [] }),
        None,
    );
    let (_, cx) = mount_history(&starting, cx);
    let line = cx.debug_bounds("subagent-g1").expect("the run's line");
    cx.simulate_click(line.center(), Modifiers::none());
    assert!(cx.debug_bounds("subagent-g1-trail").is_none());
}

#[gpui::test]
fn a_turn_stopped_before_sending_has_no_work_line(cx: &mut TestAppContext) {
    let unsent = session(json!([
        { "role": "user", "id": "u1", "text": "Go", "durationMs": 700,
          "turn": { "runId": "r1", "state": "stopped" } }
    ]));
    let (_, cx) = mount(&unsent, cx);
    assert!(cx.debug_bounds(END_LINE).is_some());
    assert!(cx.debug_bounds("work-fold-agent:u1").is_none());
}

#[gpui::test]
fn the_foots_copy_button_copies_the_turns_text(cx: &mut TestAppContext) {
    let (seen, cx) = mount(&settled_turn("settled", json!({})), cx);
    let reply = cx.debug_bounds("reply-a1").expect("the reply is drawn");
    let foot = cx
        .debug_bounds("turn-foot-agent:u1")
        .expect("the foot is drawn");
    assert!(reply.bottom() <= foot.top(), "{reply:?} above {foot:?}");
    let copy = cx
        .debug_bounds("turn-copy-agent:u1")
        .expect("the copy button is drawn");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(
        *seen.turn_copies.borrow(),
        vec![("agent:u1".to_owned(), "The build passed.".to_owned())]
    );
}

#[gpui::test]
fn the_foots_note_button_beside_copy_saves_the_reply_under_its_last_block(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&settled_turn("settled", json!({})));
    let (host, cx) = mount_host(transcript, cx);
    let copy = cx
        .debug_bounds("turn-copy-agent:u1")
        .expect("the copy button is drawn");
    let note = cx
        .debug_bounds("turn-note-agent:u1")
        .expect("the note button is drawn");
    assert!(
        copy.right() <= note.left() && (copy.center().y - note.center().y).abs() < px(1.),
        "{note:?} follows {copy:?} on its line"
    );
    cx.simulate_click(note.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.notes.clone()),
        vec![("a1".to_owned(), "The build passed.".to_owned())]
    );
}

#[gpui::test]
fn a_notice_between_two_replies_is_drawn_between_them(cx: &mut TestAppContext) {
    let retried = session(json!([
        { "role": "user", "id": "u1", "text": "Build it", "durationMs": 900,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Starting the build." },
        { "role": "system", "id": "e1", "text": "Overloaded, retrying", "notice": "error" },
        { "role": "assistant", "id": "a2", "text": "The build passed." }
    ]));
    let (_, cx) = mount_history(&retried, cx);
    let first = cx
        .debug_bounds("reply-a1")
        .expect("the first reply is drawn");
    let notice = cx
        .debug_bounds("notice-agent:u1-0")
        .expect("the notice is drawn");
    let second = cx
        .debug_bounds("reply-a2")
        .expect("the second reply is drawn");
    assert!(
        first.bottom() <= notice.top() && notice.bottom() <= second.top(),
        "{first:?} {notice:?} {second:?}"
    );
}

fn start_timed_out() -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Read my notes", "durationMs": 30_000,
          "turn": { "runId": "r1", "state": "failed", "error": "The turn failed", "dispatchedAt": 1 } },
        { "role": "system", "id": "e1", "text": "Claude Code did not answer while starting.",
          "notice": "error", "startTimedOut": true }
    ]))
}

#[gpui::test]
fn a_start_timeout_offers_to_resend_the_original_message(cx: &mut TestAppContext) {
    let (seen, cx) = mount(&start_timed_out(), cx);
    assert!(cx.debug_bounds("feed-failure-card-agent:u1").is_some());
    assert!(cx.debug_bounds("notice-agent:u1-0-actions").is_none());
    let resend = cx.debug_bounds("continue-agent:u1").expect("Resend");
    cx.simulate_click(resend.center(), Modifiers::none());
    assert_eq!(*seen.continued.borrow(), [Some("Read my notes".to_owned())]);
}

#[gpui::test]
fn only_the_last_turn_offers_continue_and_a_message_stopped_before_sending_is_resent(
    cx: &mut TestAppContext,
) {
    let silent = |id: &str, text: &str, turn: Value| json!({ "role": "user", "id": id, "text": text, "durationMs": 700, "turn": turn });
    let unsent_last = session(json!([
        silent(
            "u1",
            "First",
            json!({ "runId": "r1", "state": "completed", "dispatchedAt": 1 })
        ),
        { "role": "reasoning", "id": "t1", "text": "Thinking" },
        silent("u2", "Second", json!({ "runId": "r2", "state": "stopped" }))
    ]));
    let (seen, cx) = mount(&unsent_last, cx);
    assert!(cx.debug_bounds("no-reply-agent:u1").is_some());
    assert!(
        cx.debug_bounds("continue-agent:u1").is_none(),
        "an earlier turn is not continued"
    );
    let resend = cx
        .debug_bounds("continue-agent:u2")
        .expect("the last turn offers Resend");
    cx.simulate_click(resend.center(), Modifiers::none());
    assert_eq!(*seen.continued.borrow(), vec![Some("Second".to_owned())]);
}

#[gpui::test]
fn a_last_turn_that_ended_without_a_reply_continues_without_resending(cx: &mut TestAppContext) {
    let ended = session(json!([
        { "role": "user", "id": "u1", "text": "Go", "durationMs": 700,
          "turn": { "runId": "r1", "state": "completed", "dispatchedAt": 1 } },
        { "role": "reasoning", "id": "t1", "text": "Thinking" }
    ]));
    let (seen, cx) = mount(&ended, cx);
    let resume = cx
        .debug_bounds("continue-agent:u1")
        .expect("the last turn offers Continue");
    cx.simulate_click(resume.center(), Modifiers::none());
    assert_eq!(*seen.continued.borrow(), vec![None]);
}

#[test]
fn a_settled_turn_without_a_reply_says_why() {
    let user = |turn: Value| json!({ "role": "user", "id": "u1", "text": "Go", "durationMs": 700, "turn": turn });
    let ended = agent_turns(&session(json!([
        user(json!({ "runId": "r1", "state": "completed", "dispatchedAt": 1 })),
        { "role": "reasoning", "id": "t1", "text": "Thinking" }
    ])));
    assert_eq!(no_reply(&ended[0]), Some(ENDED_WITHOUT_REPLY));
    let unsent = agent_turns(&session(json!([user(
        json!({ "runId": "r1", "state": "stopped" })
    )])));
    assert_eq!(no_reply(&unsent[0]), Some(STOPPED_BEFORE_SENDING));
    let answered = agent_turns(&asked_and_answered("Done."));
    assert_eq!(no_reply(&answered[0]), None);
    let running = agent_turns(&session(json!([user(
        json!({ "runId": "r1", "state": "running", "dispatchedAt": 1 })
    )])));
    assert!(running.iter().all(|turn| no_reply(turn).is_none()));
}

#[gpui::test]
fn a_reply_link_opens_the_web_address_or_the_workspace_file_it_names(cx: &mut TestAppContext) {
    let reply = "[the docs](https://example.com/docs) here\n\n[the entry](src/main.rs#L3) here";
    let (seen, cx) = mount(&asked_and_answered(reply), cx);
    let web = cx.debug_bounds("markdown-block-0").expect("the web link");
    cx.simulate_click(
        point(web.left() + px(8.), web.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"));
    assert!(seen.opened.borrow().is_empty(), "a web link opens no file");
    let file = cx.debug_bounds("markdown-block-1").expect("the file link");
    cx.simulate_click(
        point(file.left() + px(8.), file.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(
        *seen.opened.borrow(),
        vec![CodePath {
            path: "/tmp/p1/src/main.rs".into(),
            line: Some(3)
        }],
        "a file link opens that file in Minicode at its line"
    );
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"));
}

#[gpui::test]
fn a_steer_shows_when_it_was_handed_over_though_it_started_no_turn(cx: &mut TestAppContext) {
    let (_, cx) = mount(
        &session(json!([
            { "role": "user", "id": "u1", "text": "Fix the theme", "startedAt": 1_700_000_000_000_i64 },
            { "role": "user", "id": "u2", "text": "Also the icons", "dispatchedAt": 1_700_000_060_000_i64 },
            { "role": "assistant", "id": "a1", "text": "Done." }
        ])),
        cx,
    );
    assert!(
        cx.debug_bounds("user:u1-time").is_some(),
        "the turn's message"
    );
    assert!(
        cx.debug_bounds("user:u2-time").is_some(),
        "a steer has no startedAt, so its handover time shows"
    );
}

fn bubble_fill(cx: &mut VisualTestContext, selector: &'static str) -> Vec<gpui::Hsla> {
    let bubble = cx.debug_bounds(selector).expect("the bubble");
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                let center = quad.bounds.center();
                let width = quad.bounds.size.width.0 / scale;
                bubble.contains(&point(px(center.x.0 / scale), px(center.y.0 / scale)))
                    && (width - f32::from(bubble.size.width)).abs() < 1.
            })
            .filter_map(|quad| quad.background.as_solid())
            .collect()
    })
}

#[gpui::test]
fn a_chosen_accent_tints_the_users_bubble_and_its_draft(cx: &mut TestAppContext) {
    let accented = derive_theme(&minicode_theme::Appearance {
        accent: minicode_theme::ACCENT_PRESETS[1].color,
        ..DEFAULT_APPEARANCE
    });
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme",
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Done." },
        { "role": "user", "id": "u2", "text": "Later", "draft": true }
    ])));
    let (host, cx) = mount_host(transcript, cx);
    let plain = derive_theme(&DEFAULT_APPEARANCE);
    assert!(bubble_fill(cx, "bubble-user:u1").contains(&plain.fill_control));
    host.update(cx, |host, cx| {
        host.user_accent = true;
        host.theme = accented;
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        bubble_fill(cx, "bubble-user:u1").contains(&accented.accent_soft),
        "the sent bubble takes the accent's soft fill"
    );
    assert!(
        bubble_fill(cx, "bubble-user:u2").contains(&accented.accent.opacity(0.08)),
        "the draft takes the accent's faint fill"
    );
}

#[gpui::test]
fn the_current_find_result_unclamps_a_long_message_while_it_is_current(cx: &mut TestAppContext) {
    let long = format!(
        "{}needle",
        "A line of the request that keeps going. ".repeat(30)
    );
    let mut transcript = Transcript::default();
    transcript.sync(&session(
        json!([{ "role": "user", "id": "u1", "text": long }]),
    ));
    let (host, cx) = mount_host(transcript, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let clamped = cx.debug_bounds("bubble-user:u1").expect("the long message");
    assert!(
        cx.debug_bounds("user:u1-more").is_some(),
        "a clamped message offers Show more"
    );
    let finding = |current: Option<&str>| crate::transcript_find::FindPaint {
        query: "needle".into(),
        matched: gpui::transparent_black(),
        current: gpui::transparent_black(),
        current_block: current.map(str::to_owned),
        unclaimed: Rc::new(Cell::new(true)),
    };
    host.update(cx, |host, cx| {
        host.find = Some(finding(Some("u1")));
        cx.notify();
    });
    cx.run_until_parked();
    let found = cx.debug_bounds("bubble-user:u1").expect("the long message");
    assert!(
        found.size.height > clamped.size.height,
        "{found:?} shows the hit"
    );
    assert!(
        cx.debug_bounds("user:u1-more").is_none(),
        "a message Find holds open hides nothing, so it offers no Show more"
    );
    host.update(cx, |host, cx| {
        host.find = Some(finding(None));
        cx.notify();
    });
    cx.run_until_parked();
    let left = cx.debug_bounds("bubble-user:u1").expect("the long message");
    assert_eq!(
        left.size.height, clamped.size.height,
        "the reader's clamp returns"
    );
    assert!(
        cx.debug_bounds("user:u1-more").is_some(),
        "Show more returns with the clamp"
    );
}

#[gpui::test]
fn a_compaction_shows_its_status_line_from_its_metadata(cx: &mut TestAppContext) {
    let compacted = session(json!([
        { "role": "user", "id": "u1", "text": "Fix it", "turn": { "runId": "r0", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "/compact", "compaction": { "origin": "automatic" },
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "user", "id": "u3", "text": "Follow-up" }
    ]));
    let (_, cx) = mount(&compacted, cx);
    assert!(
        cx.debug_bounds("bubble-user:u2").is_none(),
        "a bare compaction draws no message"
    );
    let line = cx
        .debug_bounds("compaction-agent:u2")
        .expect("the compaction draws its line");
    let reply = cx.debug_bounds("reply-a1").expect("the earlier reply");
    let follow_up = cx.debug_bounds("bubble-user:u3").expect("the follow-up");
    assert!(reply.bottom() <= line.top());
    assert!(line.bottom() <= follow_up.top());
    assert!(cx.debug_bounds("compaction-agent:u3").is_none());
}

#[gpui::test]
fn only_the_users_own_failed_compaction_draws_a_failure_card(cx: &mut TestAppContext) {
    let error = "Error running remote compact task: workspace routing discovery timed out";
    let compacted = |origin: &str| {
        session(json!([
            { "role": "user", "id": "u1", "text": "Fix it", "turn": { "runId": "r0", "state": "settled" } },
            { "role": "assistant", "id": "a1", "text": "Fixed." },
            { "role": "user", "id": "u2", "text": "/compact", "compaction": { "origin": origin }, "durationMs": 1000,
              "turn": { "runId": "r1", "state": "failed", "error": error, "dispatchedAt": 1 } },
            { "role": "system", "id": "e1", "text": error, "notice": "error" }
        ]))
    };
    let mut transcript = Transcript::default();
    transcript.sync(&compacted("automatic"));
    let (host, cx) = mount_host(transcript, cx);
    assert!(cx.debug_bounds("compaction-agent:u2").is_some());
    assert!(cx.debug_bounds("feed-failure-card-agent:u2").is_none());
    assert!(
        cx.debug_bounds("notice-agent:u2-0").is_none(),
        "the error does not return as a notice row"
    );
    host.update(cx, |host, cx| {
        host.transcript.sync(&compacted("user"));
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("compaction-agent:u2").is_some());
    assert!(cx.debug_bounds("feed-failure-card-agent:u2").is_some());
}

#[gpui::test]
fn a_failure_card_suppresses_duplicate_or_blank_detail(cx: &mut TestAppContext) {
    let reason = "Minicode didn't continue this Antigravity conversation by itself because it runs on the machine's own Google login, which may have changed. Send a message to continue it.";
    let failed = |error: &str, detail: &str| {
        session(json!([
            { "role": "user", "id": "u1", "text": "Continue from where you left off.", "durationMs": 1000,
              "turn": { "runId": "r1", "state": "failed", "error": error, "dispatchedAt": 1 } },
            { "role": "system", "id": "e1", "text": detail, "notice": "error" }
        ]))
    };
    let mut transcript = Transcript::default();
    transcript.sync(&failed(reason, reason));
    let (host, cx) = mount_host(transcript, cx);
    let render = |host_session: HostSession, cx: &mut VisualTestContext| {
        host.update(cx, |host, cx| {
            host.transcript.sync(&host_session);
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
    };
    assert!(cx.debug_bounds("feed-failure-card-agent:u1").is_some());
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1-detail")
            .is_none(),
        "identical error detail must not repeat the title"
    );
    render(failed(reason, &format!("  {reason}\n")), cx);
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1-detail")
            .is_none(),
        "trimmed duplicate error detail must not repeat the title"
    );
    render(failed(reason, "   \n "), cx);
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1-detail")
            .is_none(),
        "blank error detail must not draw an empty detail line"
    );
    render(failed("The turn failed", "Exit code 2"), cx);
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1-detail")
            .is_some(),
        "distinct error detail stays visible"
    );
}
