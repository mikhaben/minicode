use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};

use minicode_app_client::rules::workspace_tabs::{new_editor_pane, new_file_tab};

use super::journeys::demo_flow;
use super::*;
use crate::workspace::decks::{Decks, new_id};
use crate::workspace::session_menu::{
    Bulk, DISCARD_NO, DISCARD_YES, STOP_AND_ARCHIVE_YES, STOP_AND_DELETE_TITLE,
    STOP_AND_DELETE_YES, UNDERSTOOD, bulk_refusal,
};

fn archive_frames(flow: &Flow) -> usize {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| {
            frame.contains("\"method\":\"sessions.update\"") && frame.contains("\"archived\":true")
        })
        .count()
}

fn edited_beside_session<'a>(
    cx: &'a mut TestAppContext,
) -> Option<(
    Flow<'a>,
    Entity<minicode_editor::Editor>,
    (crate::support::MockServer, tokio::runtime::Runtime),
)> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-2");
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let main = format!("{root}/src/main.rs");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: main.clone(),
        content: "fn main() {}\n".into(),
        expected: None,
    });
    let file = new_file_tab(new_id(), &main, &root, false, None, None);
    let file_id = file.id.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let tab = workspace
            .decks
            .session_tab("session-2")
            .expect("the conversation's tab")
            .id
            .clone();
        let mut tabs = workspace.decks.tabs().to_vec();
        let deck = tabs
            .iter_mut()
            .find(|deck| deck.id == tab)
            .expect("the conversation's tab");
        let pane = new_editor_pane(new_id(), file);
        deck.focused_id = pane.id.clone();
        deck.editor_panes.push(pane);
        workspace.decks = Decks::restored(tabs, Some(tab));
        workspace.show_active(window, cx);
    });
    let editor = flow.until("the file opens beside the conversation", |workspace, cx| {
        let (pane, _) = workspace.editors.get(&file_id)?;
        pane.read(cx).editor().cloned()
    });
    editor.update(flow.cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, "// unsaved\n".into())],
                minicode_editor::Selection::new(end, end),
                minicode_editor::EditKind::Input,
            )
        })
    });
    flow.cx.run_until_parked();
    Some((flow, editor, (server, runtime)))
}

#[gpui::test]
fn archiving_a_session_with_an_unsaved_file_asks_and_no_keeps_it_open(cx: &mut TestAppContext) {
    let Some((mut flow, editor, _served)) = edited_beside_session(cx) else {
        return;
    };
    let archive = |flow: &mut Flow| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.archive_sessions(vec!["session-2".to_owned()], true, window, cx)
        });
        flow.until_asked();
    };
    let open = |flow: &mut Flow| {
        flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace
                .decks
                .tabs()
                .iter()
                .any(|tab| tab.content_id == "session-2")
        })
    };

    archive(&mut flow);
    assert!(
        flow.cx.has_pending_prompt(),
        "archiving over an unsaved file asks first, as React's confirmDiscardUnsaved does"
    );
    flow.cx.simulate_prompt_answer(DISCARD_NO);
    flow.cx.run_until_parked();
    assert_eq!(archive_frames(&flow), 0, "No archives nothing");
    assert!(open(&mut flow), "No keeps the session's tab");
    assert!(
        editor
            .read_with(flow.cx, |editor, _| editor.model().text())
            .contains("// unsaved"),
        "No keeps the edit"
    );

    archive(&mut flow);
    flow.cx.simulate_prompt_answer(DISCARD_YES);
    flow.until_sent_with("\"method\":\"sessions.update\"", &["\"archived\":true"]);
    flow.until("the archived session's tab closes", |workspace, _| {
        (!workspace
            .decks
            .tabs()
            .iter()
            .any(|tab| tab.content_id == "session-2"))
        .then_some(())
    });
}

#[gpui::test]
fn deleting_a_session_with_an_unsaved_file_asks_the_same_and_no_deletes_nothing(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _editor, _served)) = edited_beside_session(cx) else {
        return;
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.delete_sessions(vec!["session-2".to_owned()], window, cx)
    });
    flow.until_asked();
    assert!(
        flow.cx.has_pending_prompt(),
        "delete asks over an unsaved file too"
    );
    flow.cx.simulate_prompt_answer(DISCARD_NO);
    flow.cx.run_until_parked();
    let deletes = flow
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains("\"method\":\"sessions.delete\""))
        .count();
    assert_eq!(deletes, 0, "No deletes nothing");
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.decks.session_tab("session-2").is_some()
    }));
}

#[gpui::test]
fn idle_archive_and_delete_send_without_a_working_confirmation(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let archive_id = flow.first_idle();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.archive_sessions(vec![archive_id.clone()], true, window, cx);
    });
    flow.until_sent_with("\"method\":\"sessions.update\"", &["\"archived\":true"]);
    assert!(!flow.cx.has_pending_prompt());
    flow.until("archived row is removed", |workspace, _| {
        workspace
            .summary_of(&archive_id)
            .filter(|row| row.archived)
            .map(|_| ())
    });
    let delete_id = flow.first_idle();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.delete_sessions(vec![delete_id], window, cx);
    });
    flow.until_sent_with("\"method\":\"sessions.delete\"", &[]);
    assert!(!flow.cx.has_pending_prompt());
}

#[gpui::test]
fn working_archive_cancel_keeps_it_and_confirm_stops_then_archives(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let id = flow.first_idle();
    flow.workspace.update(flow.cx, |workspace, _| {
        let mut row = workspace.summary_of(&id).expect("listed session");
        row.status = SessionStatus::Running;
        row.running_subagents = Some(2);
        workspace
            .sessions
            .apply_event(
                &row.project_id.clone(),
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic working row");
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let archive = |flow: &mut Flow| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.archive_sessions(vec![id.clone()], true, window, cx);
        });
        flow.until_asked();
    };
    archive(&mut flow);
    assert_eq!(
        flow.cx.pending_prompt(),
        Some((
            "Stop and archive this session?".into(),
            "It's still working, and 2 agents are running.".into()
        ))
    );
    flow.cx.simulate_prompt_answer("Cancel");
    flow.cx.run_until_parked();
    assert_eq!(archive_frames(&flow), 0);
    archive(&mut flow);
    flow.cx.simulate_prompt_answer(STOP_AND_ARCHIVE_YES);
    flow.until_sent_with(
        "\"method\":\"sessions.update\"",
        &["\"archived\":true", "\"stopWorking\":true"],
    );
    flow.until("session archived", |workspace, _| {
        workspace
            .summary_of(&id)
            .filter(|row| row.archived)
            .map(|_| ())
    });
}

#[gpui::test]
fn working_delete_cancel_keeps_it_and_confirm_stops_before_delete(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let id = flow.first_idle();
    flow.workspace.update(flow.cx, |workspace, _| {
        let mut row = workspace.summary_of(&id).expect("listed session");
        row.status = SessionStatus::Running;
        workspace
            .sessions
            .apply_event(
                &row.project_id.clone(),
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic working row");
    });
    let delete = |flow: &mut Flow| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.delete_sessions(vec![id.clone()], window, cx);
        });
        flow.until_asked();
    };
    delete(&mut flow);
    assert_eq!(
        flow.cx.pending_prompt(),
        Some((
            "Stop and delete this session?".into(),
            "It's still working.".into()
        ))
    );
    flow.cx.simulate_prompt_answer("Cancel");
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.summary_of(&id).is_some())
    );
    delete(&mut flow);
    flow.cx.simulate_prompt_answer("Stop and delete");
    flow.until_sent_with("\"method\":\"sessions.delete\"", &[]);
    flow.until("session deleted", |workspace, _| {
        workspace.summary_of(&id).is_none().then_some(())
    });
}

#[gpui::test]
fn selected_sessions_with_working_or_waiting_ones_are_refused_without_a_yes(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let id = flow.first_idle();
    let ids =
        flow.workspace.update(flow.cx, |workspace, _| {
            let sample = workspace.summary_of(&id).expect("listed session");
            let mut ids = Vec::new();
            for n in 0..5 {
                let mut row = sample.clone();
                row.id = format!("selected-{n}");
                row.status = if n < 2 {
                    SessionStatus::Running
                } else {
                    SessionStatus::Idle
                };
                row.needs_input = n == 2;
                ids.push(row.id.clone());
                workspace.sessions.apply_event(&row.project_id.clone(),
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(row),
                }).expect("synthetic selected row");
            }
            workspace.picks.selected = ids.iter().cloned().collect();
            ids
        });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.archive_sessions(ids.clone(), true, window, cx);
    });
    flow.until_asked();
    assert_eq!(
        flow.cx.pending_prompt(),
        Some(bulk_refusal(Bulk::Archive, 3, 5))
    );
    assert!(
        bulk_refusal(Bulk::Archive, 3, 5)
            .1
            .starts_with("3 of 5 selected sessions are still working or waiting for your answer.")
    );
    flow.cx.simulate_prompt_answer(UNDERSTOOD);
    flow.cx.run_until_parked();
    assert_eq!(archive_frames(&flow), 0);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.delete_sessions(ids, window, cx);
    });
    flow.until_asked();
    assert_eq!(
        flow.cx.pending_prompt(),
        Some(bulk_refusal(Bulk::Delete, 3, 5))
    );
    flow.cx.simulate_prompt_answer(UNDERSTOOD);
    flow.cx.run_until_parked();
    assert!(
        !flow
            .sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .any(|frame| frame.contains("\"method\":\"sessions.delete\"")),
        "nothing is deleted"
    );
}

fn set_status(workspace: &mut crate::workspace::Workspace, id: &str, status: SessionStatus) {
    let mut row = workspace.summary_of(id).expect("listed session");
    row.status = status;
    workspace
        .sessions
        .apply_event(
            &row.project_id.clone(),
            minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                session: Box::new(row),
            },
        )
        .expect("synthetic row status");
}

#[gpui::test]
fn a_row_that_starts_working_after_the_check_asks_before_archiving_and_stops_on_yes(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let id = flow.first_idle();
    let archive_while_it_starts = |flow: &mut Flow| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            set_status(workspace, &id, SessionStatus::Idle);
            workspace.archive_sessions(vec![id.clone()], true, window, cx);
            set_status(workspace, &id, SessionStatus::Running);
        });
        flow.until_asked();
    };
    archive_while_it_starts(&mut flow);
    assert_eq!(
        flow.cx.pending_prompt(),
        Some((
            "Stop and archive this session?".into(),
            "It's still working.".into()
        )),
        "a row found working after an idle check must not be archived without asking"
    );
    flow.cx.simulate_prompt_answer("Cancel");
    flow.cx.run_until_parked();
    assert_eq!(archive_frames(&flow), 0, "Cancel archives nothing");
    archive_while_it_starts(&mut flow);
    flow.cx.simulate_prompt_answer(STOP_AND_ARCHIVE_YES);
    flow.until_sent_with(
        "\"method\":\"sessions.update\"",
        &["\"archived\":true", "\"stopWorking\":true"],
    );
}

#[gpui::test]
fn a_row_that_starts_working_after_the_check_asks_before_deleting_and_deletes_on_yes(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let id = flow.first_idle();
    let delete_while_it_starts = |flow: &mut Flow| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            set_status(workspace, &id, SessionStatus::Idle);
            workspace.delete_sessions(vec![id.clone()], window, cx);
            set_status(workspace, &id, SessionStatus::Running);
        });
        flow.until_asked();
    };
    let deletes = |flow: &Flow| {
        flow.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter(|frame| frame.contains("\"method\":\"sessions.delete\""))
            .count()
    };
    delete_while_it_starts(&mut flow);
    assert_eq!(
        flow.cx.pending_prompt(),
        Some((STOP_AND_DELETE_TITLE.into(), "It's still working.".into())),
        "a row found working after an idle check must not be deleted without asking"
    );
    flow.cx.simulate_prompt_answer("Cancel");
    flow.cx.run_until_parked();
    assert_eq!(deletes(&flow), 0, "Cancel deletes nothing");
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.summary_of(&id).is_some())
    );
    delete_while_it_starts(&mut flow);
    flow.cx.simulate_prompt_answer(STOP_AND_DELETE_YES);
    flow.until_sent_with("\"method\":\"sessions.delete\"", &[]);
    flow.until("session deleted", |workspace, _| {
        workspace.summary_of(&id).is_none().then_some(())
    });
}
