use gpui::{Modifiers, MouseButton};
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};

use super::journeys::{demo_flow, until_drawn};
use super::*;
use crate::workspace::session_menu::{DISCARD_NO, DISCARD_YES};
use minicode_files::tree::TreeEvent;

fn written(flow: &mut Flow, name: &str) -> String {
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let path = format!("{root}/src/{name}");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: format!("// {name}\n"),
        expected: None,
    });
    path
}

fn preview(flow: &mut Flow, path: &str) -> String {
    let event = TreeEvent::Open {
        path: path.to_owned(),
        pin: false,
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(&event, window, cx)
    });
    let path = path.to_owned();
    flow.until("the file opens", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        (file.path.ends_with(&path) && pane.read(cx).editor().is_some()).then(|| file.id.clone())
    })
}

fn edit(flow: &mut Flow, file_id: &str) -> Entity<minicode_editor::Editor> {
    let editor = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let (pane, _) = workspace.editors.get(file_id).expect("the file's editor");
        pane.read(cx).editor().cloned().expect("the loaded editor")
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
    editor
}

fn tab_of(flow: &Flow, file_id: &str) -> Option<(usize, String)> {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .strip_tabs()
            .iter()
            .enumerate()
            .find(|(_, tab)| {
                tab.editor_panes
                    .iter()
                    .any(|pane| pane.files.iter().any(|file| file.id == file_id))
            })
            .map(|(index, tab)| (index, tab.id.clone()))
    })
}

fn click_close(flow: &mut Flow, file_id: &str) {
    let (index, _) = tab_of(flow, file_id).expect("the file's title tab");
    let close = until_drawn(flow, &format!("title-tabs-tab-{index}-close"));
    flow.cx
        .simulate_mouse_move(close.center(), None, Modifiers::none());
    flow.cx
        .simulate_mouse_down(close.center(), MouseButton::Left, Modifiers::none());
    flow.cx
        .simulate_mouse_up(close.center(), MouseButton::Left, Modifiers::none());
    flow.cx.run_until_parked();
}

fn has_edit(flow: &Flow, editor: &Entity<minicode_editor::Editor>) -> bool {
    editor
        .read_with(flow.cx, |editor, _| editor.model().text())
        .contains("// unsaved")
}

#[gpui::test]
fn closing_a_file_tab_with_unsaved_edits_asks_and_no_keeps_the_tab_and_the_edit(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let session = flow.first_idle();
    flow.open(&session);
    let path = written(&mut flow, "close_unsaved.rs");
    let file_id = preview(&mut flow, &path);
    let editor = edit(&mut flow, &file_id);

    click_close(&mut flow, &file_id);
    assert!(
        flow.cx.has_pending_prompt(),
        "closing a dirty file tab asks first, as React's confirmDiscardUnsaved does"
    );
    flow.cx.simulate_prompt_answer(DISCARD_NO);
    flow.cx.run_until_parked();
    assert!(tab_of(&flow, &file_id).is_some(), "No keeps the tab");
    assert!(has_edit(&flow, &editor), "No keeps the edit");

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let others = workspace
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id != session)
            .map(|tab| tab.id.clone())
            .collect();
        workspace.close_tabs(others, window, cx)
    });
    assert!(
        flow.cx.has_pending_prompt(),
        "Close Others over a dirty file asks once"
    );
    flow.cx.simulate_prompt_answer(DISCARD_NO);
    flow.cx.run_until_parked();
    assert!(tab_of(&flow, &file_id).is_some(), "No closes none of them");

    click_close(&mut flow, &file_id);
    flow.cx.simulate_prompt_answer(DISCARD_YES);
    flow.cx.run_until_parked();
    assert!(tab_of(&flow, &file_id).is_none(), "Yes closes the tab");
}
