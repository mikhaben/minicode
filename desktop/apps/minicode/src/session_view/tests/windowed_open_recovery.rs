use minicode_connection::minicode_protocol::sessions::HostSession;

use super::*;

fn turns_with_needles(
    range: std::ops::Range<usize>,
    needles: &[usize],
    omit: &[usize],
) -> serde_json::Value {
    let mut blocks = Vec::with_capacity(range.len() * 2);
    for i in range {
        if omit.contains(&i) {
            continue;
        }
        let marker = if needles.contains(&i) {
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

fn blocks_from(value: serde_json::Value) -> Vec<Arc<Block>> {
    serde_json::from_value::<Vec<Block>>(value)
        .expect("synthetic blocks")
        .into_iter()
        .map(Arc::new)
        .collect()
}

fn host_with_blocks(blocks: serde_json::Value) -> HostSession {
    let parsed = blocks_from(blocks);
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
            "title": "Windowed recovery test",
            "cwd": "/work/atlas",
            "blocks": []
        }
    }))
    .expect("synthetic host");
    host.session.blocks = parsed;
    host
}

#[gpui::test]
fn superseding_loaded_reveal_clears_earlier_pending_unloaded_reveal(cx: &mut gpui::TestAppContext) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.reveal_block("u5", cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), Some("u5"));
    });

    session.view.update(session.cx, |view, cx| {
        view.reveal_block("u50", cx);
    });
    settle(session.cx);
    let (rows_before, scroll_before, u50_before) = session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            None,
            "a successful superseding reveal must clear the earlier pending target"
        );
        (
            view.transcript().feed().rows().len(),
            view.transcript().feed().state().logical_scroll_top(),
            view.transcript()
                .row_of_block("u50")
                .expect("u50 is in the initial window"),
        )
    });

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..40),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before;
        assert!(added > 0);
        assert_eq!(view.transcript().pending_reveal(), None);
        let u5_row = view
            .transcript()
            .row_of_block("u5")
            .expect("u5 hydrated with older history");
        let u50_row = view
            .transcript()
            .row_of_block("u50")
            .expect("u50 remains loaded");
        assert_eq!(u50_row, u50_before + added);
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix,
            scroll_before.item_ix + added,
            "arriving older page for superseded u5 must not jump away from u50 (u5_row={u5_row})"
        );
    });
}

#[gpui::test]
fn explicit_navigation_away_cancels_pending_unloaded_reveal(cx: &mut gpui::TestAppContext) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
        view.reveal_block("u5", cx);
    });
    settle(session.cx);
    session.view.update(session.cx, |view, cx| {
        view.scrolled(cx);
    });
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            None,
            "explicit user scrolling must cancel a pending unloaded reveal"
        );
    });

    session.view.update_in(session.cx, |view, window, cx| {
        view.reveal_block("u5", cx);
        view.jump_to_prompt("u55", window, cx);
    });
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            None,
            "jumping to a prompt must cancel a pending unloaded reveal"
        );
    });

    session.view.update_in(session.cx, |view, window, cx| {
        view.reveal_block("u5", cx);
        view.jump_to_latest(window, cx);
    });
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            None,
            "jumping to latest must cancel a pending unloaded reveal"
        );
    });

    session.view.update_in(session.cx, |view, window, cx| {
        view.reveal_block("u5", cx);
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
    });
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.transcript().pending_reveal(),
            None,
            "searching with Find must cancel a pending unloaded reveal"
        );
    });

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..40),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), None);
        assert_eq!(view.find.shown.as_deref(), Some("a45"));
    });
}

#[gpui::test]
fn cached_remote_reveal_survives_replacement_tail_snapshot_until_older_page_arrives(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.seed(host_with_blocks(synthetic_turns(0..60)), cx);
        view.reveal_block("u12", cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), None);
        assert!(!view.transcript().feed().is_following());
    });

    session.view.update(session.cx, |view, cx| {
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: synthetic_blocks(0..40),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let u12_row = view
            .transcript()
            .row_of_block("u12")
            .expect("u12 is hydrated");
        let top = view.transcript().feed().state().logical_scroll_top();
        assert!(!view.transcript().feed().is_following());
        assert!(
            top.item_ix <= u12_row && u12_row <= top.item_ix + 12,
            "viewport should restore to u12 (row {u12_row}), got scroll top {:?}",
            top
        );
    });

    session.view.update(session.cx, |view, cx| {
        view.seed(host_with_blocks(synthetic_turns(0..60)), cx);
        view.reveal_block("u12", cx);
        view.step(windowed_snapshot(synthetic_turns(40..60), true), cx);
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &[], &[12])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.transcript().pending_reveal(), None);
        assert!(view.transcript().row_of_block("u12").is_none());
    });
}

#[gpui::test]
fn replacement_tail_snapshot_preserves_hydrated_scroll_anchor_and_non_first_find_match(
    cx: &mut gpui::TestAppContext,
) {
    let needles = [5, 15, 45];
    let session = opened(cx);
    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    let u15_row = session.view.read_with(session.cx, |view, _| {
        view.transcript().row_of_block("u15").expect("u15 hydrated")
    });
    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: u15_row,
            offset_in_item: px(14.),
        });
        cx.notify();
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
    });
    settle(session.cx);
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let restored_row = view
            .transcript()
            .row_of_block("u15")
            .expect("u15 re-hydrated");
        let top = view.transcript().feed().state().logical_scroll_top();
        assert!(!view.transcript().feed().is_following());
        assert_eq!(
            top.item_ix, restored_row,
            "reader's hydrated scroll block must restore after replacement tail snapshot"
        );
        assert_eq!(top.offset_in_item, px(14.));
    });

    session.view.update_in(session.cx, |view, window, cx| {
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
        view.find_step(1, cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.find.matches,
            vec!["a5".to_owned(), "a15".to_owned(), "a45".to_owned()]
        );
        assert_eq!(view.find.shown.as_deref(), Some("a15"));
        assert_eq!(view.find.active, 1);
    });

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.find.shown.as_deref(),
            Some("a15"),
            "replacement tail snapshot must not overwrite active Find selection with a tail match while older pages are loading"
        );
    });

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(10..40, &needles, &[])),
                before: Some("u10".into()),
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.shown.as_deref(), Some("a15"));
        assert_eq!(view.find.active, 0);
    });

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..10, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.find.matches,
            vec!["a5".to_owned(), "a15".to_owned(), "a45".to_owned()]
        );
        assert_eq!(view.find.shown.as_deref(), Some("a15"));
        assert_eq!(view.find.active, 1);
    });

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[15])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.find.matches,
            vec!["a5".to_owned(), "a45".to_owned()],
            "removed Find target falls back cleanly once hydration finishes"
        );
        assert_eq!(view.find.shown.as_deref(), Some("a5"));
        assert_eq!(view.find.active, 0);
    });
}

#[gpui::test]
fn hydrating_older_spawning_tool_enables_waiting_native_agent_head_link_without_extra_event(
    cx: &mut gpui::TestAppContext,
) {
    let session = opened(cx);
    let mut tail = host_with_blocks(synthetic_turns(20..30));
    tail.session.native_agents = serde_json::from_value(json!([{
        "id": "native-1",
        "name": "Reviewer",
        "sourceCallIds": ["call-old-1"],
        "profile": "direct_conversation",
        "availability": "addressable",
        "execution": {
            "id": "exec-1",
            "state": "waiting"
        },
        "interactions": [{
            "requestId": "req-1",
            "kind": "question",
            "title": "Continue?",
            "executionId": "exec-1"
        }]
    }]))
    .expect("waiting native agent");
    let first_block_id = tail.session.blocks[0].id().to_owned();

    session.view.update(session.cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: SessionSync::Snapshot {
                    value: tail,
                    window: Some(SnapshotWindow {
                        first_block_id: Some(first_block_id),
                        has_older: true,
                    }),
                },
                cursor: "native-c1".into(),
            }),
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let head = view.transcript().head_agents();
        assert_eq!(head.len(), 1);
        assert_eq!(head[0].name, "Reviewer");
        assert!(
            head[0].target.is_none(),
            "before older spawning tool hydrates, head target is disabled"
        );
    });

    let mut older_json = serde_json::from_value::<Vec<serde_json::Value>>(synthetic_turns(0..20))
        .expect("older turns");
    older_json.insert(
        10,
        json!({
            "role": "tool",
            "id": "tool-old-1",
            "callId": "call-old-1",
            "title": "Spawn Reviewer",
            "kind": "agent",
            "status": "running",
            "agentRun": {
                "name": "Reviewer",
                "steps": []
            }
        }),
    );
    let older_blocks = blocks_from(serde_json::Value::Array(older_json));

    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: older_blocks,
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let head = view.transcript().head_agents();
        assert_eq!(head.len(), 1);
        assert_eq!(
            head[0].target,
            Some(crate::transcript::AgentTarget::Subagent(
                crate::subagent_tab::OpenSubagent {
                    block_id: "tool-old-1".into(),
                    agent_id: Some("native-1".into()),
                    title: "Reviewer".into(),
                }
            )),
            "hydrating the older spawning tool must resync the head agent target without waiting for another event"
        );
    });
}

#[gpui::test]
fn explicit_scroll_jump_or_reveal_while_find_open_prevents_restored_find_from_yanking_back(
    cx: &mut gpui::TestAppContext,
) {
    let needles = [5, 15, 45];
    let session = opened(cx);
    let seed_and_select_a15 = |session: &mut Opened| {
        session.view.update_in(session.cx, |view, window, cx| {
            view.step(
                windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
                cx,
            );
            view.apply_history_page(
                SessionsHistoryResult {
                    blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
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
    };

    let mut session = session;
    seed_and_select_a15(&mut session);
    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.matches, vec!["a45".to_owned()]);
        assert!(
            view.find.active < view.find.matches.len(),
            "active index {} must clamp safely within temporary matches len {}",
            view.find.active,
            view.find.matches.len()
        );
    });

    session.view.update(session.cx, |view, cx| {
        view.reveal_block("u50", cx);
    });
    settle(session.cx);
    let (rows_before, scroll_before) = session.view.read_with(session.cx, |view, _| {
        (
            view.transcript().feed().rows().len(),
            view.transcript().feed().state().logical_scroll_top(),
        )
    });
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before;
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix,
            scroll_before.item_ix + added,
            "newer reveal_block(u50) while Find target a15 is absent must not be yanked back to a15"
        );
    });

    seed_and_select_a15(&mut session);
    session.view.update_in(session.cx, |view, window, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.jump_to_latest(window, cx);
    });
    settle(session.cx);
    session.view.update(session.cx, |view, cx| {
        view.transcript().feed().jump_to_end();
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert!(
            view.transcript().feed().is_following(),
            "jump_to_latest while Find target a15 is absent must not be yanked back to a15"
        );
    });

    seed_and_select_a15(&mut session);
    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
    });
    settle(session.cx);
    let u52_row = session.view.read_with(session.cx, |view, _| {
        view.transcript().row_of_block("u52").expect("u52 in tail")
    });
    let rows_before_scroll = session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: u52_row,
            offset_in_item: px(9.),
        });
        view.scrolled(cx);
        view.transcript().feed().rows().len()
    });
    settle(session.cx);
    session.view.update(session.cx, |view, cx| {
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        let added = view.transcript().feed().rows().len() - rows_before_scroll;
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix,
            u52_row + added,
            "manual scroll while Find target a15 is absent must not be yanked back to a15"
        );
        assert_eq!(top.offset_in_item, px(9.));
    });
}

#[gpui::test]
fn manual_scroll_while_find_open_is_honored_across_replacement_snapshot_and_hydration(
    cx: &mut gpui::TestAppContext,
) {
    let needles = [5, 15, 45];
    let session = opened(cx);
    session.view.update_in(session.cx, |view, window, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
        view.find_step(2, cx);
    });
    settle(session.cx);

    let u15_row = session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.shown.as_deref(), Some("a45"));
        view.transcript().row_of_block("u15").expect("u15 loaded")
    });
    session.view.update(session.cx, |view, cx| {
        let state = view.transcript().feed().state();
        state.pause_following_tail();
        state.scroll_to(gpui::ListOffset {
            item_ix: u15_row,
            offset_in_item: px(11.),
        });
        view.scrolled(cx);
    });
    settle(session.cx);

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
    });
    settle(session.cx);

    session.view.read_with(session.cx, |view, _| {
        let restored = view.transcript().row_of_block("u15").expect("u15 restored");
        let top = view.transcript().feed().state().logical_scroll_top();
        assert_eq!(
            top.item_ix, restored,
            "manual scroll position while Find is open must survive replacement snapshot instead of jumping back to a45"
        );
        assert_eq!(top.offset_in_item, px(11.));
    });

    session.view.update(session.cx, |view, cx| {
        view.find_step(1, cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(
            view.find.shown.as_deref(),
            Some("a5"),
            "explicit Find stepping regains navigation control after manual scroll"
        );
    });
}

#[gpui::test]
fn non_first_find_active_index_clamps_safely_when_temporary_matches_shrink(
    cx: &mut gpui::TestAppContext,
) {
    let needles = [5, 15, 25, 45, 55];
    let session = opened(cx);
    session.view.update_in(session.cx, |view, window, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
        view.apply_history_page(
            SessionsHistoryResult {
                blocks: blocks_from(turns_with_needles(0..40, &needles, &[])),
                before: None,
            },
            cx,
        );
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text("needle_term", cx));
        view.find_changed(cx);
        view.find_step(2, cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.shown.as_deref(), Some("a25"));
        assert_eq!(view.find.active, 2);
    });

    session.view.update(session.cx, |view, cx| {
        view.step(
            windowed_snapshot(turns_with_needles(40..60, &needles, &[]), true),
            cx,
        );
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.matches, vec!["a45".to_owned(), "a55".to_owned()]);
        assert!(
            view.find.active < view.find.matches.len(),
            "non-first active index {} must be clamped within temporary matches len {}",
            view.find.active,
            view.find.matches.len()
        );
    });

    session.view.update(session.cx, |view, cx| {
        view.find_step(1, cx);
    });
    settle(session.cx);
    session.view.read_with(session.cx, |view, _| {
        assert_eq!(view.find.active, 0);
        assert_eq!(view.find.shown.as_deref(), Some("a45"));
    });
}
