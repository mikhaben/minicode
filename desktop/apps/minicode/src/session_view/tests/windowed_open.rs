use std::sync::Arc;

use minicode_connection::minicode_protocol::history::SessionsHistoryResult;
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionSync, SessionWindow, SnapshotWindow,
};
use serde_json::json;

use super::*;
use crate::settings::flow_tests::{Fixture, until};

#[path = "windowed_open_recovery.rs"]
mod recovery;
#[path = "windowed_open_scrollbar.rs"]
mod scrollbar_and_footer;

fn synthetic_turns(range: std::ops::Range<usize>) -> serde_json::Value {
    let mut blocks = Vec::with_capacity(range.len() * 2);
    for i in range {
        let marker = if i == 5 || i == 45 {
            "needle_term"
        } else {
            "ordinary_term"
        };
        blocks.push(json!({
            "role": "user",
            "id": format!("u{i}"),
            "text": format!("Prompt {i}"),
            "turn": { "runId": format!("r{i}"), "state": "settled" }
        }));
        blocks.push(json!({
            "role": "assistant",
            "id": format!("a{i}"),
            "text": format!("Reply {i} mentioning {marker} with **markdown** and `code_{i}`.")
        }));
    }
    json!(blocks)
}

fn synthetic_blocks(range: std::ops::Range<usize>) -> Vec<Arc<Block>> {
    serde_json::from_value::<Vec<Block>>(synthetic_turns(range))
        .expect("synthetic blocks")
        .into_iter()
        .map(Arc::new)
        .collect()
}

fn windowed_snapshot(
    blocks: serde_json::Value,
    has_older: bool,
) -> Result<Step<SessionTopic>, CommandError> {
    let parsed: Vec<Arc<Block>> = serde_json::from_value::<Vec<Block>>(blocks)
        .expect("synthetic blocks")
        .into_iter()
        .map(Arc::new)
        .collect();
    let first_block_id = parsed.first().map(|block| block.id().to_owned());
    let mut host: HostSession = serde_json::from_value(json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 1,
        "status": "idle",
        "createdAt": 0,
        "updatedAt": 0,
        "session": {
            "id": "s-1",
            "harness": "claude",
            "model": "",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Windowed test",
            "cwd": "/work/atlas",
            "blocks": []
        }
    }))
    .expect("synthetic host session");
    host.session.blocks = parsed;
    Ok(Step::Snapshot {
        data: SessionSync::Snapshot {
            value: host,
            window: Some(SnapshotWindow {
                first_block_id,
                has_older,
            }),
        },
        cursor: "c1".into(),
    })
}

fn tail_window_step(
    full: &HostSession,
    tail_blocks: usize,
    cursor: &str,
) -> (Result<Step<SessionTopic>, CommandError>, String) {
    let tail_start = full.session.blocks.len() - tail_blocks;
    let mut windowed = full.clone();
    windowed.session.blocks = full.session.blocks[tail_start..].to_vec();
    let first_block_id = windowed.session.blocks[0].id().to_owned();
    let step = Ok(Step::Snapshot {
        data: SessionSync::Snapshot {
            value: windowed,
            window: Some(SnapshotWindow {
                first_block_id: Some(first_block_id.clone()),
                has_older: true,
            }),
        },
        cursor: cursor.into(),
    });
    (step, first_block_id)
}

fn wait_for_blocks(
    cx: &mut gpui::TestAppContext,
    view: &Entity<SessionView>,
    expected: usize,
    label: &str,
) {
    until(cx, label, |cx| {
        view.read(cx)
            .live
            .value()
            .is_some_and(|host| host.session.blocks.len() == expected)
    });
}

fn session_sub_frames(fixture: &Fixture, session_id: &str) -> Vec<serde_json::Value> {
    fixture
        .sent
        .frames
        .lock()
        .expect("sent wire frames")
        .iter()
        .map(|frame| serde_json::from_str::<serde_json::Value>(frame).expect("wire JSON"))
        .filter(|frame| {
            frame["t"] == "sub"
                && frame["topic"] == "session"
                && frame["params"]["sessionId"] == session_id
        })
        .collect()
}

fn connect_rich(cx: &mut gpui::TestAppContext) -> (Fixture, Entity<SessionView>) {
    let fixture = Fixture::with_scenario(cx, "demo");
    let view = cx.new(|cx| {
        let composer = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        SessionView::new(
            DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            composer,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "session-rich snapshot", |cx| {
        view.read(cx).live.value().is_some()
    });
    (fixture, view)
}

#[gpui::test]
fn opening_a_session_requests_a_bounded_initial_window_and_skips_history_for_small_chats(
    cx: &mut gpui::TestAppContext,
) {
    let Some(SessionWindow { turns }) = SessionView::initial_window() else {
        panic!("SessionView::initial_window must request a bounded initial window");
    };
    assert!(
        (1..=32).contains(&turns),
        "initial window turns {turns} should cover the viewport while bounding long sessions"
    );
    let (fixture, _view) = connect_rich(cx);
    let subs = session_sub_frames(&fixture, "session-rich");
    assert!(
        !subs.is_empty(),
        "opening a session subscribes to the session topic"
    );
    assert_eq!(subs[0]["params"]["view"], "chat");
    assert_eq!(subs[0]["params"]["window"]["turns"], turns);
    cx.run_until_parked();
    assert!(
        fixture.calls("sessions.history").is_empty(),
        "a small or unwindowed snapshot must not request sessions.history"
    );
}

#[gpui::test]
fn windowed_open_hydrates_older_history_over_sessions_history_without_duplicates(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, view) = connect_rich(cx);
    let full = view
        .read_with(cx, |view, _| view.live.value().cloned())
        .expect("full session");
    assert!(
        full.session.blocks.len() >= 4,
        "demo session-rich needs at least 4 blocks for windowed hydration"
    );
    let full_ids: Vec<String> = full
        .session
        .blocks
        .iter()
        .map(|block| block.id().to_owned())
        .collect();
    let full_prompt_count = prompt_blocks(&full.session.blocks).len();
    let (step, first_block_id) = tail_window_step(&full, 2, "window-c1");

    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    assert_eq!(
        view.read_with(cx, |view, _| view
            .live
            .value()
            .expect("windowed snapshot")
            .session
            .blocks
            .len()),
        2,
        "latest messages render immediately before older pages arrive"
    );

    wait_for_blocks(
        cx,
        &view,
        full_ids.len(),
        "older history hydrated via sessions.history",
    );

    let history_calls = fixture.calls("sessions.history");
    assert!(
        !history_calls.is_empty(),
        "windowed open with has_older=true calls sessions.history"
    );
    assert_eq!(history_calls[0]["params"]["sessionId"], "session-rich");
    assert_eq!(history_calls[0]["params"]["before"], first_block_id);
    assert_eq!(history_calls[0]["params"]["view"], "chat");

    view.read_with(cx, |view, _| {
        let hydrated_ids: Vec<String> = view
            .live
            .value()
            .expect("hydrated session")
            .session
            .blocks
            .iter()
            .map(|block| block.id().to_owned())
            .collect();
        assert_eq!(hydrated_ids, full_ids);
        assert_eq!(view.prompts.len(), full_prompt_count);
    });
}

#[gpui::test]
fn prepending_older_history_preserves_top_of_window_scroll_and_defers_older_markdown(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
    });
    settle(session.cx);

    let initial_rows = session
        .view
        .read_with(session.cx, |view, _| view.transcript().feed().rows().len());
    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    settle(session.cx);

    let older_blocks = synthetic_blocks(0..40);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: older_blocks,
                before: None,
            },
            cx,
        );
    });
    let stats = gpui::frame_stats::take();
    let docs_parsed = stats
        .counters
        .iter()
        .find(|(name, _)| *name == "documents parsed")
        .map_or(0, |(_, count)| *count);

    session.view.read_with(session.cx, |view, _| {
        let added_rows = view.transcript().feed().rows().len() - initial_rows;
        assert!(added_rows > 0, "older history added rows above the window");
        assert!(
            !view.transcript().feed().is_following(),
            "scrolling away from tail stays paused across prepend"
        );
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix, added_rows,
            "reading at item_ix=0 must stay anchored on the same row after older rows prepend"
        );
        assert_eq!(top.offset_in_item, px(0.));
        assert_eq!(
            docs_parsed, 0,
            "prepending older turns must defer assistant markdown parsing off the main thread"
        );
    });
}

#[gpui::test]
fn find_and_composer_draft_stay_stable_when_older_history_prepends(cx: &mut gpui::TestAppContext) {
    let session = opened(cx);
    session.view.update_in(session.cx, |view, window, cx| {
        view.step(windowed_snapshot(synthetic_turns(30..50), true), cx);
        view.composer.update(cx, |composer, cx| {
            composer.set_text("keep my unsent draft", cx);
        });
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.matches, vec!["a45".to_owned()]);
        assert_eq!(view.find.shown.as_deref(), Some("a45"));
        assert_eq!(view.find.active, 0);
    });

    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(0..50), false), cx);
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, cx| {
        assert_eq!(
            view.draft(cx).map(|draft| draft.text),
            Some("keep my unsent draft".to_owned())
        );
        assert_eq!(
            view.find.matches,
            vec!["a5".to_owned(), "a45".to_owned()],
            "find matches include newly hydrated older blocks"
        );
        assert_eq!(
            view.find.shown.as_deref(),
            Some("a45"),
            "find must not jump away from the currently shown match when older matches prepend"
        );
        assert_eq!(
            view.find.active, 1,
            "find active index tracks the shown match after older matches prepend"
        );
        assert_eq!(view.prompts.len(), 50);
    });
}

#[gpui::test]
fn pending_reveal_block_resolves_across_multiple_pages_and_stays_pinned_when_older_pages_arrive(
    cx: &mut gpui::TestAppContext,
) {
    let target = opened(cx);
    target.view.update(target.cx, |view, cx| {
        view.reveal_block("u12", cx);
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
    });
    settle(target.cx);
    target.view.read_with(target.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), Some("u12"));
    });

    target.view.update(target.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(20..40),
                before: Some("u20".into()),
            },
            cx,
        );
    });
    settle(target.cx);
    target.view.read_with(target.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            Some("u12"),
            "pending reveal survives intermediate pages that do not contain the target block"
        );
    });

    target.view.update(target.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(10..20),
                before: Some("u10".into()),
            },
            cx,
        );
    });
    settle(target.cx);
    let (revealed_row, rows_before_oldest, scroll_before_oldest) =
        target.view.read_with(target.cx, |view, _| {
            assert_eq!(view.transcript().pending_reveal(), None);
            assert!(!view.transcript().feed().is_following());
            let row = view
                .transcript()
                .row_of_block("u12")
                .expect("u12 is present after its page arrives");
            (
                row,
                view.transcript().feed().rows().len(),
                view.transcript().feed().state().logical_scroll_top(),
            )
        });

    target.view.update(target.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..10),
                before: None,
            },
            cx,
        );
    });
    settle(target.cx);
    target.view.read_with(target.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before_oldest;
        assert!(added > 0);
        assert_eq!(
            view.transcript().row_of_block("u12"),
            Some(revealed_row + added)
        );
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix,
            scroll_before_oldest.item_ix + added,
            "even-older pages must not shift the viewport off a revealed older block"
        );
    });
}

#[gpui::test]
fn transient_history_error_pauses_and_resumes_while_anchor_gone_and_refusals_fall_back(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, view) = connect_rich(cx);
    let full = view
        .read_with(cx, |view, _| view.live.value().cloned())
        .expect("full session");

    fixture.faults().send(json!({
        "action": "fail",
        "method": "sessions.history",
        "times": 1,
        "error": crate::support::mock_fault::wire_error("unavailable", "transient history pause")
    }));
    let (step, _) = tail_window_step(&full, 2, "window-transient-1");
    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    until(cx, "transient history failure enters retry wait", |cx| {
        fixture.calls("sessions.history").len() == 1 && view.read(cx).history_waiting_retry()
    });
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("sessions.history").len(),
        1,
        "transient failure waits before retrying without hot-spinning"
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.reading().clone()),
        Reading::Loaded
    );

    view.update(cx, |view, cx| {
        view.read_again(cx);
    });
    wait_for_blocks(
        cx,
        &view,
        full.session.blocks.len(),
        "hydration resumes and completes after read_again",
    );

    let subs_before = session_sub_frames(&fixture, "session-rich").len();
    fixture.faults().send(json!({
        "action": "fail",
        "method": "sessions.history",
        "times": 2,
        "error": {
            "code": "not_found",
            "reason": "history_anchor_gone",
            "message": "anchor removed",
            "retryable": false,
            "uncertain": false
        }
    }));
    let (step, _) = tail_window_step(&full, 2, "window-anchor-1");
    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    until(
        cx,
        "first history_anchor_gone reopens windowed subscription",
        |_| session_sub_frames(&fixture, "session-rich").len() > subs_before,
    );
    let after_first_reopen = session_sub_frames(&fixture, "session-rich");
    assert!(
        after_first_reopen.last().expect("reopened sub")["params"]["window"].is_object(),
        "first history_anchor_gone reopens with a bounded window"
    );
    wait_for_blocks(
        cx,
        &view,
        full.session.blocks.len(),
        "reopened subscription delivers its snapshot",
    );

    let subs_before_second = after_first_reopen.len();
    let (step, _) = tail_window_step(&full, 2, "window-anchor-2");
    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    until(
        cx,
        "repeated history_anchor_gone falls back to full unwindowed subscription",
        |_| session_sub_frames(&fixture, "session-rich").len() > subs_before_second,
    );
    let after_fallback = session_sub_frames(&fixture, "session-rich");
    assert!(
        after_fallback.last().expect("fallback sub")["params"]["window"].is_null(),
        "repeated history_anchor_gone must fall back to a full unwindowed subscription"
    );
    wait_for_blocks(
        cx,
        &view,
        full.session.blocks.len(),
        "full history restored after anchor fallback",
    );

    let subs_before_unsupported = session_sub_frames(&fixture, "session-rich").len();
    fixture.faults().send(json!({
        "action": "fail",
        "method": "sessions.history",
        "times": 1,
        "error": {
            "code": "unsupported",
            "message": "history paging unsupported",
            "retryable": false,
            "uncertain": false
        }
    }));
    let (step, _) = tail_window_step(&full, 2, "window-unsupported-1");
    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    until(
        cx,
        "unsupported sessions.history falls back to full unwindowed subscription",
        |_| session_sub_frames(&fixture, "session-rich").len() > subs_before_unsupported,
    );
    let subs_after_unsupported = session_sub_frames(&fixture, "session-rich");
    assert!(
        subs_after_unsupported.last().expect("unsupported fallback")["params"]["window"].is_null(),
        "terminal sessions.history refusal must fall back to a full unwindowed subscription"
    );
    wait_for_blocks(
        cx,
        &view,
        full.session.blocks.len(),
        "full history restored after unsupported fallback",
    );
}

#[gpui::test]
fn healthy_link_transient_history_failure_retries_automatically_and_falls_back_on_repeat(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, view) = connect_rich(cx);
    let full = view
        .read_with(cx, |view, _| view.live.value().cloned())
        .expect("full session");
    let subs_before = session_sub_frames(&fixture, "session-rich").len();
    fixture.faults().send(json!({
        "action": "fail",
        "method": "sessions.history",
        "times": 2,
        "error": crate::support::mock_fault::wire_error("unavailable", "repeated transient failure")
    }));

    let (step, _) = tail_window_step(&full, 2, "window-healthy-transient");
    view.update(cx, |view, cx| {
        view.step(step, cx);
    });
    until(cx, "first history failure schedules a retry", |cx| {
        fixture.calls("sessions.history").len() == 1 && view.read(cx).history_waiting_retry()
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "automatic retry on idle healthy link", |_| {
        fixture.calls("sessions.history").len() == 2
    });
    until(
        cx,
        "second transient failure on healthy link falls back to full subscription",
        |_| session_sub_frames(&fixture, "session-rich").len() > subs_before,
    );
    let subs = session_sub_frames(&fixture, "session-rich");
    assert!(
        subs.last().expect("fallback sub")["params"]["window"].is_null(),
        "repeated transient history failure on healthy link must fall back to full subscription"
    );
    wait_for_blocks(
        cx,
        &view,
        full.session.blocks.len(),
        "full history restored after transient fallback",
    );
}

#[gpui::test]
fn initial_older_history_request_is_deferred_until_next_frame_callback(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::with_scenario(cx, "demo");
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let machine = fixture.machine.clone();
    let (pair, vcx) = cx.add_window_view(move |_, cx| {
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                composer,
                machine,
                Rc::new(Clock::system()),
                cx,
            )
        });
        Pair {
            view,
            overview: cx.new(SessionOverview::new),
            history: cx.new(TurnHistory::new),
        }
    });
    let view = pair.read_with(vcx, |pair, _| pair.view.clone());
    until(vcx, "session-rich loaded", |cx| {
        view.read(cx).live.value().is_some()
    });

    let full = view
        .read_with(vcx, |view, _| view.live.value().cloned())
        .expect("full session");
    let (step, _) = tail_window_step(&full, 2, "window-first-frame");
    view.update(vcx, |view, cx| {
        view.step(step, cx);
    });
    assert!(
        fixture.calls("sessions.history").is_empty(),
        "initial older history request is deferred past the snapshot step until the next-frame callback runs"
    );

    vcx.update(|window, cx| window.simulate_next_frame(cx));
    wait_for_blocks(
        vcx,
        &view,
        full.session.blocks.len(),
        "older history hydrates after the next-frame callback runs",
    );
    assert!(
        !fixture.calls("sessions.history").is_empty(),
        "older history request runs once the next-frame callback fires"
    );
}

#[gpui::test]
fn live_deltas_and_unchanged_preserve_hydrated_older_blocks_without_duplicates(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(20..30), true), cx);
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..20),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    let (base_revision, a29_from) = session.view.read_with(session.cx, |view, _| {
        let host = view.live.value().expect("hydrated host");
        assert_eq!(host.session.blocks.len(), 60);
        assert_eq!(view.prompts.len(), 30);
        let Block::Assistant(a29) = host.session.blocks[59].as_ref() else {
            panic!("a29 should be an assistant block");
        };
        (host.revision, a29.text.encode_utf16().count() as u64)
    });

    let delta_append: SessionSync = serde_json::from_value(json!({
        "kind": "delta",
        "base": base_revision,
        "value": {
            "projectId": "p", "app": "minicode", "revision": base_revision + 1,
            "status": "idle", "createdAt": 0, "updatedAt": 1,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Windowed test", "cwd": "/work/atlas"
            }
        },
        "blocks": [],
        "appends": [{ "blockId": "a29", "from": a29_from, "append": " streamed suffix" }]
    }))
    .expect("sparse append delta");

    session.view.update(session.cx, |view, cx| {
        view.step(
            Ok(Step::Event {
                data: delta_append,
                cursor: "c2".into(),
            }),
            cx,
        );
    });
    settle(session.cx);

    let mut window_ids: Vec<String> = (20..30)
        .flat_map(|i| [format!("u{i}"), format!("a{i}")])
        .collect();
    window_ids.push("u30".into());
    window_ids.push("a30".into());
    let delta_structural: SessionSync = serde_json::from_value(json!({
        "kind": "delta",
        "base": base_revision + 1,
        "value": {
            "projectId": "p", "app": "minicode", "revision": base_revision + 2,
            "status": "idle", "createdAt": 0, "updatedAt": 2,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Windowed test", "cwd": "/work/atlas"
            }
        },
        "blockIds": window_ids,
        "blocks": synthetic_turns(30..31)
    }))
    .expect("structural delta");

    session.view.update(session.cx, |view, cx| {
        view.step(
            Ok(Step::Event {
                data: delta_structural,
                cursor: "c3".into(),
            }),
            cx,
        );
        view.step(
            Ok(Step::Event {
                data: SessionSync::Unchanged {
                    revision: base_revision + 2,
                },
                cursor: "c4".into(),
            }),
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let host = view.live.value().expect("host after deltas");
        let ids: Vec<&str> = host.session.blocks.iter().map(|b| b.id()).collect();
        let expected: Vec<String> = (0..31)
            .flat_map(|i| [format!("u{i}"), format!("a{i}")])
            .collect();
        assert_eq!(ids.len(), expected.len());
        assert_eq!(
            ids,
            expected.iter().map(String::as_str).collect::<Vec<_>>(),
            "structural delta on window must keep all hydrated older blocks in order without duplicates"
        );
        let Block::Assistant(a29) = host.session.blocks[59].as_ref() else {
            panic!("a29 should be an assistant block");
        };
        assert!(
            a29.text.ends_with(" streamed suffix"),
            "sparse streaming append must be preserved across subsequent deltas"
        );
        assert_eq!(view.prompts.len(), 31);
    });
}

#[gpui::test]
fn prepending_older_history_keeps_mid_list_scroll_and_tail_follow_and_shifts_pending_inset(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
    });
    settle(session.cx);

    let initial_rows = session
        .view
        .read_with(session.cx, |view, _| view.transcript().feed().rows().len());
    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: 8,
            offset_in_item: px(12.),
        });
        cx.notify();
    });
    settle(session.cx);

    let shifted_inset = session.view.update(session.cx, |view, cx| {
        view.inset = Some((5, px(48.)));
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(20..40),
                before: Some("u20".into()),
            },
            cx,
        );
        view.inset
    });

    session.view.read_with(session.cx, |view, _| {
        let added_rows = view.transcript().feed().rows().len() - initial_rows;
        assert!(added_rows > 0);
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(top.item_ix, 8 + added_rows);
        assert_eq!(top.offset_in_item, px(12.));
        assert_eq!(shifted_inset, Some((5 + added_rows, px(48.))));
    });

    session.view.update(session.cx, |view, cx| {
        view.transcript().feed().jump_to_end();
        cx.notify();
    });
    settle(session.cx);
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..20),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert!(
            view.transcript().feed().is_following(),
            "tail-following stays locked to tail while older history prepends"
        );
        assert_eq!(view.prompts.len(), 60);
    });
}

#[gpui::test]
fn split_turn_history_page_boundaries_defer_older_markdown_and_preserve_scroll(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(20..30), true), cx);
    });
    settle(session.cx);

    let all_older = synthetic_blocks(0..20);
    let split = 19;
    let first_page = all_older[split..].to_vec();
    let second_page = all_older[..split].to_vec();

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: first_page,
                before: Some(all_older[split].id().to_owned()),
            },
            cx,
        );
    });
    settle(session.cx);

    let rows_before = session
        .view
        .read_with(session.cx, |view, _| view.transcript().feed().rows().len());
    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    settle(session.cx);

    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: second_page,
                before: None,
            },
            cx,
        );
    });
    let stats = gpui::frame_stats::take();
    let docs_parsed = stats
        .counters
        .iter()
        .find(|(name, _)| *name == "documents parsed")
        .map_or(0, |(_, count)| *count);

    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before;
        assert!(added > 0);
        assert_eq!(
            docs_parsed, 0,
            "merging a split turn at a page boundary must not parse older markdown on the main thread"
        );
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix, added,
            "scrolling at row 0 across a split-turn page boundary must stay anchored"
        );
        assert_eq!(view.prompts.len(), 30);
    });
}
