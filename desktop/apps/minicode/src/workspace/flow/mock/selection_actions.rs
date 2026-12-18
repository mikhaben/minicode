use minicode_app_client::rules::session_list::is_session_busy;
use minicode_ui::locator::start_locating;

use super::composer_bar::click;
use super::journeys::demo_flow;
use super::*;
use crate::workspace::session_menu::{ARCHIVE_SELECTED, ARCHIVE_YES, Bulk, bulk_question};

fn archived_frames(sent: &Sent, ids: &[String]) -> usize {
    let frames = sent.frames.lock().expect("sent frames");
    ids.iter()
        .filter(|id| {
            frames.iter().any(|frame| {
                frame.contains("\"method\":\"sessions.update\"")
                    && frame.contains("\"archived\":true")
                    && frame.contains(&format!("\"{id}\""))
            })
        })
        .count()
}

#[gpui::test]
fn one_selected_session_swaps_the_header_and_archives_only_after_one_yes(cx: &mut TestAppContext) {
    selected_sessions_archive_after_one_yes(cx, 1);
}

#[gpui::test]
fn two_selected_sessions_swap_the_header_and_archive_after_one_yes(cx: &mut TestAppContext) {
    selected_sessions_archive_after_one_yes(cx, 2);
}

fn selected_sessions_archive_after_one_yes(cx: &mut TestAppContext, count: usize) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    let ids = flow.until("two settled sessions are listed", |workspace, _| {
        let settled: Vec<String> = workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                crate::rail::Item::Session(card) => Some(card.id.clone()),
                _ => None,
            })
            .filter(|id| {
                workspace.summary_of(id).is_some_and(|row| {
                    !is_session_busy(&row, false) && !row.needs_input && !row.archived
                })
            })
            .take(2)
            .collect();
        (settled.len() == 2).then_some(settled)
    });
    let title = |flow: &mut Flow| {
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.sessions_title())
    };
    let resting = title(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        for id in ids.iter().take(count) {
            workspace.select_card(
                id,
                gpui::Modifiers {
                    platform: true,
                    ..gpui::Modifiers::default()
                },
                window,
                cx,
            );
        }
    });
    assert_eq!(title(&mut flow), format!("{count} selected"));
    click(&mut flow, ARCHIVE_SELECTED);
    assert_eq!(
        flow.cx.pending_prompt(),
        Some(bulk_question(Bulk::Archive, count))
    );
    let sent = flow.sent.clone();
    assert_eq!(
        archived_frames(&sent, &ids),
        0,
        "nothing moves before the yes"
    );
    flow.cx.simulate_prompt_answer(ARCHIVE_YES);
    flow.until("selected sessions are archived", |_, _| {
        (archived_frames(&sent, &ids[..count]) == count).then_some(())
    });
    assert_eq!(
        archived_frames(&sent, &ids),
        count,
        "unpicked sessions stay"
    );
    assert!(!flow.cx.has_pending_prompt(), "only one confirmation");
    flow.until(
        "the header returns once the archived rows leave",
        |workspace, _| (workspace.sessions_title() == resting).then_some(()),
    );
}
