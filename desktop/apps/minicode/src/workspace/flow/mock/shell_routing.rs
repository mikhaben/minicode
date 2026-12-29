use minicode_connection::minicode_protocol::presentation::{
    OpenSessionParams, PresentationIntent, SessionPlacement, SessionViewParams,
};

use super::journeys::{SAVED, demo_flow, restored};
use super::*;

fn intent(flow: &mut Flow, intent: PresentationIntent) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.presentation_intent(&intent, window, cx)
    });
    flow.cx.run_until_parked();
}

fn active_session(flow: &Flow) -> Option<String> {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.decks.active_session().map(str::to_owned)
    })
}

fn file_tab_beside(flow: &mut Flow) -> Option<String> {
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the conversation's project")
    });
    let path = format!("{root}/beside.rs");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "// beside\n".into(),
        expected: None,
    });
    let event = minicode_files::tree::TreeEvent::Open {
        path: path.clone(),
        pin: true,
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(&event, window, cx)
    });
    flow.until("the file is its own tab", |workspace, _| {
        (workspace.decks.active_file()?.path.ends_with("beside.rs")
            && workspace.decks.active_session().is_none())
        .then(|| workspace.decks.active_id().map(str::to_owned))
    })
}

fn has_tab(flow: &Flow, session_id: &str) -> bool {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.decks.session_tab(session_id).is_some()
    })
}

#[gpui::test]
fn the_workspace_follows_presentation_intents_from_its_machine(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    flow.until_sent("\"topic\":\"presentation.intents\"", 1);
    restored(&mut flow);
    flow.open("agent-parent");
    flow.open_beside(SAVED);
    assert_eq!(active_session(&flow).as_deref(), Some(SAVED));

    intent(
        &mut flow,
        PresentationIntent::FocusSession(SessionViewParams {
            session_id: "agent-token-fixer".into(),
        }),
    );
    assert_eq!(
        active_session(&flow).as_deref(),
        Some("agent-parent"),
        "a child is brought forward in its parent's view (D237)"
    );

    intent(
        &mut flow,
        PresentationIntent::OpenSession(OpenSessionParams {
            session_id: "session-2".into(),
            placement: Some(SessionPlacement::Background),
            beside_session_id: None,
            project: None,
        }),
    );
    assert!(
        !has_tab(&flow, "session-2"),
        "a background open opens no tab"
    );

    intent(
        &mut flow,
        PresentationIntent::OpenSession(OpenSessionParams {
            session_id: "session-2".into(),
            placement: None,
            beside_session_id: None,
            project: None,
        }),
    );
    flow.until("the requested session opens in front", |workspace, _| {
        (workspace.decks.active_session() == Some("session-2")).then_some(())
    });

    flow.open("agent-parent");
    let beside = file_tab_beside(&mut flow);
    assert!(has_tab(&flow, "agent-parent"));
    intent(
        &mut flow,
        PresentationIntent::CloseSession(SessionViewParams {
            session_id: "agent-parent".into(),
        }),
    );
    assert!(
        !has_tab(&flow, "agent-parent"),
        "close goes through the tab close path"
    );
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_id()
            .map(str::to_owned)),
        beside
    );
}

#[gpui::test]
fn cmd_w_in_the_dock_terminal_closes_that_terminal_and_keeps_the_conversation_tab(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let root = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(root.path(), cx));
    let session = flow.first_idle();
    flow.open(&session);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    let pane = flow.until("the dock terminal opens", |workspace, cx| {
        let terminals = workspace.terminals().read(cx);
        let file = terminals.dock()?.pane.files.first()?.id.clone();
        terminals.pane(&file).cloned()
    });
    flow.cx.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(pane.read(cx), cx);
        window.focus(&focus, cx)
    });
    flow.cx.run_until_parked();
    let tabs = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len());

    flow.cx.simulate_keystrokes("cmd-w");
    flow.cx.run_until_parked();
    if flow.cx.has_pending_prompt() {
        flow.cx.simulate_prompt_answer("Close");
    }
    flow.until("the dock terminal closes", |workspace, cx| {
        workspace
            .terminals()
            .read(cx)
            .dock()
            .is_none_or(|dock| dock.pane.files.is_empty())
            .then_some(())
    });
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len()),
        tabs,
        "Cmd-W in the dock closes the terminal, not the conversation behind it"
    );
    assert!(has_tab(&flow, &session));
}

#[gpui::test]
fn right_clicking_a_background_tab_opens_its_menu_without_switching_and_lists_only_tab_actions(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, MouseButton};
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let beside = file_tab_beside(&mut flow);
    let (index, saved_tab) = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .strip_tabs()
            .iter()
            .enumerate()
            .find(|(_, tab)| tab.content_id == SAVED)
            .map(|(index, tab)| (index, tab.id.clone()))
            .expect("the saved conversation's tab")
    });
    let tab = super::journeys::until_drawn(&mut flow, &format!("title-tabs-tab-{index}"));
    flow.cx
        .simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::none());
    flow.cx
        .simulate_mouse_up(tab.center(), MouseButton::Right, Modifiers::none());
    flow.until("the background tab's menu opens", |workspace, _| {
        (workspace.tab_menu.as_ref()?.0 == saved_tab).then_some(())
    });
    super::journeys::until_drawn(&mut flow, "title-tab-menu-item-0");
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_id()
            .map(str::to_owned)),
        beside,
        "right-click targets the tab without selecting it, as React's onContextMenu does"
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .window_title
            .ends_with("— Minicode")),
        "the window title names the project"
    );
    assert!(
        flow.cx
            .debug_bounds("project-appearance-controls")
            .is_none(),
        "project identity stays in the project menu, not the tab menu"
    );
}

#[gpui::test]
fn a_visual_handed_to_the_browser_is_written_into_the_data_root_and_opened_from_there(
    cx: &mut TestAppContext,
) {
    use crate::artifact_window::VisualOpener;
    use minicode_app_client::rules::workspace_tabs::ArtifactTabSource;
    use minicode_connection::minicode_protocol::artifacts::{
        ArtifactIdParams, ArtifactKind, ArtifactsGet,
    };
    const VISUAL: &str = "refresh-retries-chart";
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = opened.clone();
    flow.cx.update(|_, cx| {
        cx.set_global(VisualOpener(std::rc::Rc::new(move |path, _| {
            heard.borrow_mut().push(path.to_owned())
        })))
    });
    let body = flow
        .call::<ArtifactsGet>(ArtifactIdParams {
            id: VISUAL.into(),
            app: None,
        })
        .body;
    let source = ArtifactTabSource {
        id: VISUAL.into(),
        title: "Refresh retries".into(),
        kind: ArtifactKind::Html,
        env: None,
    };
    flow.workspace.update(flow.cx, |workspace, cx| {
        let machine = workspace.machine_of(None).expect("the local machine");
        workspace.open_visual_in_browser(&source, machine, cx)
    });
    let path = flow.until("the visual reaches the browser", |_, _| {
        opened.borrow().first().cloned()
    });
    assert_eq!(
        path,
        flow.data
            .path()
            .join("visuals")
            .join(format!("{VISUAL}.html")),
        "the page lives in the app's data folder"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("the written page"),
        body
    );
    assert_eq!(opened.borrow().len(), 1);
}
