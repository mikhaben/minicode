use gpui::{TestAppContext, point};

use super::super::narrow::tests::{listed, open};
use super::*;

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| id.to_string()).collect()
}

#[test]
fn a_menu_acts_on_the_selection_in_list_order_only_when_its_row_is_part_of_it() {
    let ordered = ids(&["a", "b", "c"]);
    let selected = HashSet::from(["c".to_string(), "a".to_string()]);
    assert_eq!(action_ids("c", &selected, &ordered), ["a", "c"]);
    assert_eq!(action_ids("b", &selected, &ordered), ["b"]);
    assert_eq!(
        action_ids("a", &HashSet::from(["a".to_string()]), &ordered),
        ["a"]
    );
}

#[test]
fn only_the_machines_session_working_refusal_asks_to_stop() {
    let refusal = |reason: Option<&str>| {
        CommandError::Server(
            serde_json::from_value(serde_json::json!({
                "code": "conflict", "reason": reason, "message": "busy",
                "retryable": false, "uncertain": false
            }))
            .expect("a wire error"),
        )
    };
    assert!(working(&refusal(Some(SESSION_WORKING))));
    assert!(!working(&refusal(Some("other"))));
    assert!(!working(&refusal(None)));
}

#[test]
fn working_confirmation_counts_the_sessions_running_agents() {
    assert_eq!(working_question(0), "It's still working.");
    assert_eq!(
        working_question(2),
        "It's still working, and 2 agents are running."
    );
}

#[gpui::test]
fn one_selected_busy_session_refuses_archive_and_delete_without_a_stop_option(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{SessionStatus, SessionsListEvent};
    let (workspace, cx, _data) = open(cx);
    for state in 0..3 {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.clear_picks();
            let mut row = workspace
                .summary_of("Plan the trip")
                .expect("listed session");
            row.status = if state == 0 {
                SessionStatus::Running
            } else {
                SessionStatus::Idle
            };
            row.running_subagents = Some(if state == 1 { 1 } else { 0 });
            row.needs_input = state == 2;
            workspace
                .sessions
                .apply_event(
                    "p",
                    SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("synthetic update");
            workspace.select_card(
                "Plan the trip",
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                },
                window,
                cx,
            );
        });
        for bulk in [Bulk::Archive, Bulk::Delete] {
            workspace.update_in(cx, |workspace, window, cx| {
                let ids = vec!["Plan the trip".into()];
                match bulk {
                    Bulk::Archive => {
                        workspace.archive_sessions_confirmed(ids, true, true, window, cx)
                    }
                    Bulk::Delete => workspace.delete_sessions_confirmed(ids, true, window, cx),
                }
                .detach();
            });
            cx.run_until_parked();
            assert_eq!(cx.pending_prompt(), Some(bulk_refusal(bulk, 1, 1)));
            cx.simulate_prompt_answer(UNDERSTOOD);
            cx.run_until_parked();
            assert!(!cx.has_pending_prompt());
            assert!(!workspace.read_with(cx, |workspace, _| {
                workspace
                    .summary_of("Plan the trip")
                    .expect("kept session")
                    .archived
            }));
        }
    }
}

#[gpui::test]
fn one_selected_idle_session_confirms_archive_and_delete_and_cancel_keeps_it(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    for bulk in [Bulk::Archive, Bulk::Delete] {
        workspace.update_in(cx, |workspace, window, cx| {
            let ids = vec!["Plan the trip".into()];
            match bulk {
                Bulk::Archive => workspace.archive_sessions_confirmed(ids, true, true, window, cx),
                Bulk::Delete => workspace.delete_sessions_confirmed(ids, true, window, cx),
            }
            .detach();
        });
        cx.run_until_parked();
        let (title, _) = cx.pending_prompt().expect("selection confirmation");
        assert_eq!(
            title,
            match bulk {
                Bulk::Archive => "Archive this session?",
                Bulk::Delete => "Delete this session?",
            }
        );
        cx.simulate_prompt_answer(KEEP);
        cx.run_until_parked();
        assert!(!workspace.read_with(cx, |workspace, _| {
            workspace
                .summary_of("Plan the trip")
                .expect("kept session")
                .archived
        }));
    }
}

#[gpui::test]
fn working_archive_and_delete_ask_before_touching_a_session(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{SessionStatus, SessionsListEvent};
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, _| {
        let mut row = workspace
            .summary_of("Plan the trip")
            .expect("listed session");
        row.status = SessionStatus::Running;
        workspace
            .sessions
            .apply_event(
                "p",
                SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic update");
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.archive_sessions(vec!["Plan the trip".into()], true, window, cx);
    });
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.delete_sessions(vec!["Plan the trip".into()], window, cx);
    });
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!workspace.read_with(cx, |workspace, _| {
        workspace
            .summary_of("Plan the trip")
            .expect("kept session")
            .archived
    }));
}

#[gpui::test]
fn archiving_a_scheduled_to_resume_session_confirms_and_cancel_keeps_it(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::SessionsListEvent;
    let (workspace, cx, _data) = open(cx);
    let resets_at = crate::usage_limit::unix_ms() + 3_600_000;
    workspace.update(cx, |workspace, _| {
        let mut row = workspace
            .summary_of("Plan the trip")
            .expect("listed session");
        row.scheduled_resume_at = Some(resets_at);
        workspace
            .sessions
            .apply_event(
                "p",
                SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic update");
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.archive_sessions(vec!["Plan the trip".into()], true, window, cx);
    });
    cx.run_until_parked();
    let (title, detail) = cx
        .pending_prompt()
        .expect("archiving a scheduled session must confirm");
    assert!(
        title.to_lowercase().contains("scheduled"),
        "prompt title should name the scheduled state: {title}"
    );
    assert!(
        detail.to_lowercase().contains("resume"),
        "prompt detail should explain the resume consequence: {detail}"
    );
    cx.simulate_prompt_answer(KEEP);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        let row = workspace.summary_of("Plan the trip").expect("kept session");
        assert!(!row.archived);
        assert_eq!(row.scheduled_resume_at, Some(resets_at));
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .archive_sessions_confirmed(vec!["Plan the trip".into()], true, true, window, cx)
            .detach();
    });
    cx.run_until_parked();
    let (_, bulk_detail) = cx
        .pending_prompt()
        .expect("bulk archive of a scheduled session must confirm");
    assert!(
        bulk_detail.to_lowercase().contains("resume"),
        "bulk prompt detail should explain the resume consequence: {bulk_detail}"
    );
    cx.simulate_prompt_answer(KEEP);
    cx.run_until_parked();

    let machine = super::super::tests::unconnected_machine(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.machine = Some(machine);
        workspace.open_id("Plan the trip", window, cx);
        workspace.machine = None;
        workspace.archive_focused_session(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.pending_prompt().map(|(title, _)| title),
        Some(SCHEDULED_ARCHIVE_TITLE.to_owned()),
        "keyboard archive shortcut must also confirm for scheduled sessions"
    );
    cx.simulate_prompt_answer(KEEP);
    cx.run_until_parked();

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.archive_sessions(vec!["Weekly sync".into()], true, window, cx);
    });
    cx.run_until_parked();
    assert!(
        !cx.has_pending_prompt(),
        "idle rows keep direct archive without confirmation"
    );
}

#[gpui::test]
fn deleting_one_remote_conversation_asks_first_as_react_does(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    let remote = crate::scope::Scope {
        env: Some("studio".into()),
    }
    .id("s1");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.delete_sessions(vec![remote], window, cx)
    });
    cx.run_until_parked();
    assert!(cx.has_pending_prompt(), "a remote delete cannot be undone");
    cx.simulate_prompt_answer("No");
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.delete_sessions(vec!["Plan the trip".into()], window, cx)
    });
    cx.run_until_parked();
    assert!(
        !cx.has_pending_prompt(),
        "a single local delete goes straight to its unsaved-file check"
    );
}

#[gpui::test]
fn command_and_shift_clicks_select_and_a_right_click_on_an_unselected_row_takes_it_alone(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    assert_eq!(listed(&workspace, cx), ["Plan the trip", "Weekly sync"]);
    let command = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.select_card("Plan the trip", command, window, cx);
            assert_eq!(workspace.selection_title().as_deref(), Some("1 selected"));
            assert_eq!(
                workspace
                    .selection_buttons(cx)
                    .expect("selection actions")
                    .len(),
                2
            );
            workspace.select_card("Weekly sync", command, window, cx);
        })
    });
    let picked = workspace.read_with(cx, |workspace, _| workspace.picks.selected.clone());
    assert_eq!(picked.len(), 2);
    workspace.update(cx, |workspace, cx| {
        workspace.open_session_menu("Weekly sync", point(px(10.), px(10.)), cx);
        assert_eq!(workspace.menu_ids(), ["Plan the trip", "Weekly sync"]);
        workspace.close_session_menu(cx);
        assert_eq!(workspace.picks.selected.len(), 2);
    });
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.select_card("Weekly sync", command, window, cx);
            workspace.select_card("Plan the trip", shift, window, cx);
        })
    });
    let picked = workspace.read_with(cx, |workspace, _| workspace.picks.selected.clone());
    assert_eq!(
        picked,
        HashSet::from(["Plan the trip".to_string(), "Weekly sync".to_string()])
    );
    workspace.update(cx, |workspace, cx| {
        workspace.picks.selected.clear();
        workspace.open_session_menu("Weekly sync", point(px(10.), px(10.)), cx);
        assert_eq!(workspace.menu_ids(), ["Weekly sync"]);
        assert!(workspace.selection_title().is_none());
        assert!(workspace.selection_buttons(cx).is_none());
        workspace.open_session_menu("Weekly sync", point(px(10.), px(10.)), cx);
        assert!(workspace.selection_title().is_none());
        assert!(workspace.selection_buttons(cx).is_none());
        assert!(workspace.session_menu(cx).is_some());
        workspace.close_session_menu(cx);
        assert!(workspace.picks.selected.is_empty());
        assert!(workspace.picks.menu.is_none());
    });
}

#[gpui::test]
fn every_session_menu_row_has_an_icon(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.open_session_menu("Weekly sync", point(px(10.), px(10.)), cx)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let rows: Vec<usize> = (0..24)
        .filter(|index| {
            let row = format!("session-menu-Weekly sync-item-{index}");
            cx.debug_bounds(Box::leak(row.into_boxed_str())).is_some()
        })
        .collect();
    assert!(rows.len() >= 6, "the menu is drawn: {rows:?}");
    for index in rows {
        let icon = format!("session-menu-Weekly sync-item-{index}-icon");
        assert!(
            cx.debug_bounds(Box::leak(icon.into_boxed_str())).is_some(),
            "row {index} has an icon"
        );
    }
}
