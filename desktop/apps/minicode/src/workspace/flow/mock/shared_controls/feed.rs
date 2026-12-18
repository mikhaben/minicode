use super::*;
use minicode_connection::minicode_protocol::checkpoints::{CheckpointLocation, CheckpointsStatus};
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};

#[gpui::test]
fn the_changed_files_card_review_opens_its_diff_and_undo_reaches_the_original_checkpoint(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "agents").expect("isolated mock server");
    prepare(&mut flow);
    flow.open_beside("agent-parent");
    let cwd = flow.workspace.read_with(flow.cx, |workspace, cx| {
        live_value(workspace, cx)
            .expect("parent")
            .session
            .cwd
            .clone()
    });
    flow.call::<SessionsCancel>(SessionCancelParams {
        session_id: "agent-parent".into(),
        run_id: None,
        agents: Some(true),
        app: None,
    });
    let running = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .filter(|row| {
                row.cwd == cwd
                    && row.id != "agent-parent"
                    && minicode_app_client::rules::session_list::is_session_busy(row, false)
            })
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    });
    for session_id in running {
        flow.call::<SessionsCancel>(SessionCancelParams {
            session_id,
            run_id: None,
            agents: Some(true),
            app: None,
        });
    }
    flow.until("the project is idle so Undo is safe", |workspace, _| {
        workspace
            .sessions
            .rows()
            .all(|row| {
                row.cwd != cwd
                    || !minicode_app_client::rules::session_list::is_session_busy(row, false)
            })
            .then_some(())
    });
    press(&mut flow, "session-review-review");
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .active_file()
            .is_some_and(minicode_app_client::rules::workspace_tabs::is_session_changes_tab)
    }));
    flow.open("agent-parent");
    press(&mut flow, "session-review-undo");
    let sent = flow.sent.clone();
    flow.until("Undo sends the selected checkpoint", |_, _| {
        requests(&sent, "checkpoints.undo")
            .iter()
            .any(|call| {
                call["params"]["sessionId"] == "agent-parent"
                    && call["params"]["cwd"] == cwd
                    && call["params"]["relative"].is_null()
            })
            .then_some(())
    });
    let status = flow.call::<CheckpointsStatus>(CheckpointLocation {
        session_id: "agent-parent".into(),
        cwd,
        app: None,
    });
    assert!(
        status.files.is_empty(),
        "Undo restores and removes the served checkpoint"
    );
}

#[gpui::test]
fn compact_comfortable_and_other_controls_change_the_captured_question_choice(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open("session-rich");
    let form = flow.until("the fixture question is rendered", |workspace, cx| {
        open_view(workspace)
            .read(cx)
            .question_forms()
            .first()
            .cloned()
    });
    press(&mut flow, "question-option-compact");
    assert_eq!(
        form.read_with(flow.cx, |form, _| form
            .pages()
            .answers
            .get("spacing")
            .cloned()),
        Some(vec!["compact".into()])
    );
    press(&mut flow, "question-option-comfortable");
    assert_eq!(
        form.read_with(flow.cx, |form, _| form
            .pages()
            .answers
            .get("spacing")
            .cloned()),
        Some(vec!["comfortable".into()])
    );
    press(&mut flow, "question-option-__custom__");
    named(&mut flow, "Other answer");
    flow.cx.simulate_input("A synthetic written answer");
    assert_eq!(
        form.read_with(flow.cx, |form, _| form
            .pages()
            .custom
            .get("spacing")
            .cloned())
            .as_deref(),
        Some("A synthetic written answer")
    );
}
