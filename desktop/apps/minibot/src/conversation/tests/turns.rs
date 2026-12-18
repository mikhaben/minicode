use super::*;

fn compacted_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "c1", "text": "/compact", "compaction": {"origin": "user"},
                    "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "assistant", "id": "a1", "text": "Summary one."},
                {"role": "user", "id": "c2", "text": "/compact", "compaction": {"origin": "user"},
                    "turn": {"runId": "run-2", "state": "settled"}},
                {"role": "assistant", "id": "a2", "text": "Summary two."},
                {"role": "user", "id": "c3", "text": "/compact",
                    "compaction": {"origin": "automatic"},
                    "turn": {"runId": "run-3", "state": "running"}},
            ],
        },
    }))
    .expect("a compacted host session")
}

#[gpui::test]
fn each_compaction_turn_draws_its_line_once_under_its_own_key(cx: &mut gpui::TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| live.home = Some(compacted_session()));
    let built = live.read_with(cx, |live, _| items(live, &None, None, None, None));
    let notes: Vec<String> = built
        .items
        .iter()
        .filter_map(|item| match item {
            Item::TurnNote { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(notes, ["Conversation compacted", "Conversation compacted"]);
    let folds = Folds::default();
    let keys: Vec<RowKey> = built
        .items
        .iter()
        .map(|item| row(item, &folds).key)
        .collect();
    for (index, key) in keys.iter().enumerate() {
        assert!(!keys[..index].contains(key), "{key:?} repeats in {keys:?}");
    }
}

#[gpui::test]
fn a_settled_turn_folds_its_work_above_its_reply_with_the_turns_tight_gap(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| live.home = Some(worked_session()));
    let built = live.read_with(cx, |live, _| items(live, &None, None, None, None));
    let kinds: Vec<String> = built
        .items
        .iter()
        .map(|item| match item {
            Item::Top => "top".to_owned(),
            Item::Bottom => "bottom".to_owned(),
            Item::Block(block, _) => block.id().to_owned(),
            Item::Batch(batch) => format!("batch:{}", batch.steps.len()),
            Item::Reply { id, .. } => id.clone(),
            Item::Foot(foot) => format!("foot:{}", foot.turn),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        ["top", "u1", "foot:user:u1", "batch:1", "b1", "bottom"]
    );
    assert_eq!(built.tight, [false, true, false, true, false, false]);
}

fn frames_after_settling(cx: &mut gpui::VisualTestContext) -> usize {
    let mut delivered = 0;
    while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
        cx.run_until_parked();
        delivered += 1;
        assert!(delivered < 8, "the feed keeps asking for frames");
    }
    cx.executor().advance_clock(minicode_ui::motion::TICK * 30);
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx))
}

#[gpui::test]
fn a_settled_feed_requests_no_frame(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, worked_session());
    assert_eq!(frames_after_settling(cx), 0);
    assert!(!cx.update(|_, cx| minicode_ui::motion::running(cx)));
}

#[gpui::test]
fn a_capture_draws_the_working_turns_dots_at_rest(cx: &mut gpui::TestAppContext) {
    cx.update(minicode_ui::screenshot::enter_capture_mode);
    let (_, cx) = drawn(cx, working_session());
    let still = live_dots(cx);
    assert_eq!(still.len(), 3);
    assert_eq!(
        still.iter().collect::<std::collections::HashSet<_>>().len(),
        1,
        "every dot rests at full opacity on the line: {still:?}"
    );
    assert_eq!(frames_after_settling(cx), 0);
}

fn reading_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 2, "status": "running",
        "createdAt": 1, "updatedAt": 4,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u1", "text": "list it",
                    "turn": {"runId": "run-1", "state": "running"}},
                {"role": "tool", "id": "t1", "title": "ls -la", "kind": "execute",
                    "status": "completed"},
                {"role": "tool", "id": "t2", "title": "Read notes.md", "kind": "read",
                    "status": "in_progress"},
            ],
        },
    }))
    .expect("a session reading next")
}

fn live_turn(live: &Entity<Live>, cx: &mut gpui::VisualTestContext) -> String {
    live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .find_map(|item| match item {
                Item::Live { turn, .. } => Some(turn.clone()),
                _ => None,
            })
    })
    .expect("a live turn")
}

fn ticker_rows(cx: &mut gpui::VisualTestContext, turn: &str) -> (bool, bool) {
    let previous: &'static str = format!("ticker-previous-{turn}").leak();
    let current: &'static str = format!("ticker-current-{turn}").leak();
    (
        cx.debug_bounds(previous).is_some(),
        cx.debug_bounds(current).is_some(),
    )
}

fn label_after_retitle(
    cx: &mut gpui::TestAppContext,
) -> (Entity<Live>, &mut gpui::VisualTestContext) {
    let (live, cx) = drawn(cx, working_session());
    cx.executor()
        .advance_clock(Duration::from_millis(WORK_HOLD_MS as u64));
    cx.run_until_parked();
    live.update(cx, |live, cx| {
        live.home = Some(reading_session());
        cx.notify();
    });
    cx.run_until_parked();
    (live, cx)
}

#[gpui::test]
fn a_new_live_label_slides_the_old_one_out(cx: &mut gpui::TestAppContext) {
    let (live, cx) = label_after_retitle(cx);
    let turn = live_turn(&live, cx);
    let labels = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .find_map(|item| match item {
                Item::Live { view, .. } => Some(view.work.clone()),
                _ => None,
            })
    });
    assert_eq!(
        ticker_rows(cx, &turn),
        (true, true),
        "both labels show while it slides: {labels:?}"
    );
    cx.executor()
        .advance_clock(Duration::from_millis(WORK_TICK_MS as u64 + 20));
    cx.run_until_parked();
    assert_eq!(
        ticker_rows(cx, &turn),
        (false, true),
        "the old label has gone"
    );
}

#[gpui::test]
fn under_reduced_motion_a_new_live_label_replaces_the_old_at_once(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (live, cx) = label_after_retitle(cx);
    let turn = live_turn(&live, cx);
    assert_eq!(ticker_rows(cx, &turn), (false, true));
}

#[gpui::test]
fn clicking_a_batch_opens_its_steps(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn(cx, worked_session());
    let id = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .find_map(|item| match item {
                Item::Batch(batch) => Some(batch.id.clone()),
                _ => None,
            })
    });
    let batch: &'static str = format!("batch-{}", id.expect("a batch")).leak();
    assert!(cx.debug_bounds("step-t1").is_none());
    click(cx, batch);
    assert!(cx.debug_bounds("step-t1").is_some(), "the batch opened");
    click(cx, batch);
    assert!(
        cx.debug_bounds("step-t1").is_none(),
        "the batch folded again"
    );
}

#[gpui::test]
fn control_audit_the_running_agent_peek_and_read_step_expand_and_fold(
    cx: &mut gpui::TestAppContext,
) {
    let mut session = serde_json::to_value(working_session()).expect("synthetic session");
    let tool = &mut session["session"]["blocks"][1];
    tool["title"] = "Read refresh.ts".into();
    tool["kind"] = "read".into();
    tool["detail"] = "Synthetic file content".into();
    session["session"]["blocks"]
        .as_array_mut()
        .expect("blocks")
        .pop();
    let (live, cx) = drawn(cx, serde_json::from_value(session).expect("synthetic read"));
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.update(|window, cx| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("conversation")
            .update(cx, |conversation, cx| {
                conversation.reveal_capture_prompt("u1", cx)
            });
    });
    cx.run_until_parked();
    let turn = live_turn(&live, cx);
    let peek = Box::leak(format!("peek-{turn}").into_boxed_str());
    assert!(cx.debug_bounds("step-t1").is_none());
    click(cx, peek);
    assert!(cx.debug_bounds("step-t1").is_some());
    let expanded = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window
                .root::<Conversation>()
                .flatten()
                .expect("conversation")
                .read(cx)
                .folds
                .is_open(&crate::activity::Fold::Step("t1".into()))
        })
    };
    assert!(!expanded(cx));
    click(cx, "step-t1");
    assert!(expanded(cx));
    click(cx, "step-t1");
    assert!(!expanded(cx));
    click(cx, peek);
    assert!(cx.debug_bounds("step-t1").is_none());
}

#[gpui::test]
fn a_steered_turn_shows_its_request_once_after_its_last_segment(cx: &mut gpui::TestAppContext) {
    let steer = serde_json::json!({"role": "user", "id": "st", "text": "steer"});
    assert_eq!(
        tail(cx, Some(session(steer, None)), None),
        ["bottom", "request", "foot:user:st", "st"]
    );
}

#[gpui::test]
fn the_last_turn_without_a_waiting_approval_asks_its_pending_question(
    cx: &mut gpui::TestAppContext,
) {
    let reply = serde_json::json!({"role": "assistant", "id": "b1", "text": "Which one?"});
    let (_, requests) = shown(cx, session(reply.clone(), None));
    let last = requests.last().expect("a request");
    assert!(
        matches!(&last.request, TurnRequest::Question { question, .. } if question.request_id.0 == "q")
    );
    assert_eq!(request_title(&last.request), QUESTION);
    let (_, titled) = shown(cx, session(reply, Some("Pick a branch")));
    assert_eq!(
        request_title(&titled.last().expect("a request").request),
        "Pick a branch"
    );
}

#[gpui::test]
fn a_streaming_reply_grows_one_markdown_document(cx: &mut gpui::TestAppContext) {
    let reply = |text: &str| serde_json::json!({"role": "assistant", "id": "b1", "text": text});
    let (live, cx) = drawn(cx, session(reply("# Plan"), None));
    let conversation = cx.update(|window, _| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("the conversation view")
            .clone()
    });
    let blocks = |cx: &mut gpui::VisualTestContext| {
        conversation.read_with(cx, |conversation, _| {
            let document = &conversation.documents["b1"];
            (document.text().to_owned(), document.blocks().len())
        })
    };
    assert_eq!(blocks(cx), ("# Plan".to_owned(), 1));
    live.update(cx, |live, cx| {
        live.home = Some(session(reply("# Plan\n\nStep one is done."), None));
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(blocks(cx), ("# Plan\n\nStep one is done.".to_owned(), 2));
}

#[gpui::test]
fn replies_redraw_in_the_new_theme_when_the_appearance_changes(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, compacted_session());
    let ink = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window
                .root::<Conversation>()
                .flatten()
                .expect("the conversation is the root")
                .read(cx)
                .markdown
                .ink
        })
    };
    let night = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
    let day = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Day);
    assert_eq!(
        RequestLook::minibot(&night),
        RequestLook::minibot(&day),
        "the request card is the same green in both themes, so it cannot tell a theme change"
    );
    assert_eq!(ink(cx), night.ink);
    cx.update(|window, cx| {
        crate::app::apply_theme(minicode_theme::MiniMode::Day, cx);
        window.refresh();
    });
    cx.run_until_parked();
    assert_eq!(ink(cx), day.ink, "replies follow Day");
}

fn historical_worked_session() -> HostSession {
    let mut value = worked_session();
    let tail = std::mem::take(&mut value.session.blocks);
    value.session.blocks = (0..20).flat_map(|index| {
        serde_json::from_value::<Vec<Arc<Block>>>(serde_json::json!([
            {"id":format!("user-{index}"), "role":"user", "text":"Ask",
                "turn":{"runId":format!("run-{index}"), "state":"settled"}},
            {"id":format!("tool-{index}"), "role":"tool", "title":"Read file", "kind":"read", "status":"completed"},
            {"id":format!("reply-{index}"), "role":"assistant", "text":format!("Answer {index}")}
        ])).expect("settled historical turn")
    }).collect();
    value.session.blocks.extend(tail);
    value
}

#[gpui::test]
fn a_streaming_reply_reuses_historical_activity_and_publishes_its_request_in_the_same_update(
    cx: &mut gpui::TestAppContext,
) {
    let (live, cx) = drawn(cx, historical_worked_session());
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    live.update(cx, |live, cx| {
        let host = live.home.as_mut().expect("synthetic home session");
        host.revision += 1;
        let end = host.session.blocks.len();
        host.session.blocks[end - 2] = Arc::new(
            serde_json::from_value(serde_json::json!({
                "id":"t1", "role":"approval", "text":"Allow?", "requestId":"approve-tail"
            }))
            .expect("synthetic pending approval"),
        );
        host.session.blocks[end - 1] = Arc::new(
            serde_json::from_value(serde_json::json!({
                "id":"b1", "role":"assistant", "text":"Empty. More text.", "streaming":true
            }))
            .expect("synthetic streamed reply"),
        );
        cx.notify();
    });
    cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("drawn conversation");
        let conversation = conversation.read(cx);
        assert_eq!(conversation.documents["b1"].text(), "Empty. More text.");
        for index in 0..20 {
            assert_eq!(
                conversation.documents[&format!("reply-{index}")].text(),
                format!("Answer {index}")
            );
        }
        assert!(conversation.items.iter().any(|item|
            matches!(item, Item::Request(shown) if request_id(&shown.request) == "approve-tail")));
    });
    let prepared = stats
        .counters
        .iter()
        .find(|(name, _)| *name == "activity preparations")
        .map_or(0, |(_, count)| *count);
    assert_eq!(
        prepared, 1,
        "only the changed turn needs activity preparation"
    );
}

#[gpui::test]
fn a_reply_append_does_not_serialize_historical_row_payloads(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn(cx, historical_worked_session());
    let scopes = cx.update(|window, cx| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("drawn conversation")
            .read(cx)
            .selection_scopes
            .clone()
    });
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    live.update(cx, |live, cx| {
        let host = live.home.as_mut().expect("synthetic home session");
        host.revision += 1;
        let Block::Assistant(reply) =
            Arc::make_mut(host.session.blocks.last_mut().expect("last reply"))
        else {
            panic!("a reply")
        };
        reply.text.push_str(" More text.");
        cx.notify();
    });
    cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("drawn conversation");
        assert_eq!(
            conversation.read(cx).documents["b1"].text(),
            "Empty. More text."
        );
        assert!(
            Rc::ptr_eq(&scopes, &conversation.read(cx).selection_scopes),
            "appended text keeps the same cross-row selection order without reconstructing it"
        );
    });
    assert_eq!(
        stats
            .counters
            .iter()
            .find(|(name, _)| *name == "row debug signatures")
            .map_or(0, |(_, count)| *count),
        0
    );
}

#[gpui::test]
fn a_fold_only_invalidates_the_batch_it_controls(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, historical_worked_session());
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("drawn conversation");
        conversation.update(cx, |conversation, cx| {
            let before = conversation.feed.rows().to_vec();
            conversation
                .folds
                .toggle(crate::activity::Fold::Batch("tool-0".into()));
            conversation.follow(cx);
            let changed: Vec<_> = before
                .iter()
                .zip(conversation.feed.rows())
                .filter(|(before, after)| before.signature != after.signature)
                .map(|(_, row)| row.key.clone())
                .collect();
            assert_eq!(changed, [RowKey::Batch("tool-0".into())]);
        });
    });
}
