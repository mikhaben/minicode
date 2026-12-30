use gpui::{Modifiers, MouseButton};
use minicode_app_client::rules::workspace_tabs::{new_editor_pane, new_file_tab};
use minicode_ui::locator::{located, start_locating};

use super::journeys::{SAVED, demo_flow, restored, until_drawn};
use super::*;
use crate::scope::Scope;
use crate::workspace::decks::{Decks, new_id};

const REMOTE: &str = "mock-remote";
const CLOSE_ITEMS: [&str; 4] = [
    "Close Tab",
    "Close Other Tabs",
    "Close Tabs to the Right",
    "Close Tabs to the Left",
];

fn active_tab(flow: &Flow) -> String {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .active_id()
            .expect("an active tab")
            .to_owned()
    })
}

fn saved_cwd(flow: &Flow) -> String {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == SAVED)
            .expect("the saved conversation")
            .cwd
            .clone()
    })
}

fn tab_menu(flow: &mut Flow, tab_id: &str) -> Vec<String> {
    let index = flow
        .workspace
        .read_with(flow.cx, |workspace, _| {
            workspace
                .strip_tabs()
                .iter()
                .position(|tab| tab.id == tab_id)
        })
        .expect("the tab is in the title strip");
    let tab = until_drawn(flow, &format!("title-tabs-tab-{index}"));
    flow.cx.update(|_, cx| start_locating(cx));
    flow.cx
        .simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::none());
    flow.cx
        .simulate_mouse_up(tab.center(), MouseButton::Right, Modifiers::none());
    flow.until("the tab's menu opens", |workspace, _| {
        (workspace.tab_menu.as_ref()?.0 == tab_id).then_some(())
    });
    until_drawn(flow, "title-tab-menu-item-0");
    let labels = flow.cx.read(|cx| {
        located(cx)
            .iter()
            .filter(|item| {
                item.id
                    .as_ref()
                    .is_some_and(|id| id.starts_with("title-tab-menu-item-"))
            })
            .map(|item| item.label.to_string())
            .collect::<Vec<_>>()
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.tab_menu = None;
        cx.notify();
    });
    flow.cx.run_until_parked();
    labels
}

fn non_destructive(kind: &str, labels: &[String]) {
    for item in CLOSE_ITEMS {
        assert!(
            labels.iter().any(|label| label == item),
            "{kind} lacks {item}: {labels:?}"
        );
    }
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("Archive") || label.contains("Delete")),
        "{kind}: {labels:?}"
    );
}

fn destructive_requests(flow: &Flow) -> Vec<String> {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| {
            frame.contains("\"method\":\"sessions.delete\"")
                || frame.contains("\"method\":\"sessions.archive\"")
                || frame.contains("\"archived\":true")
        })
        .cloned()
        .collect()
}

#[gpui::test]
fn keeps_title_menus_non_destructive_for_session_remote_file_and_blank_tabs(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let session = active_tab(&flow);
    let labels = tab_menu(&mut flow, &session);
    non_destructive("session", &labels);
    assert!(
        labels.iter().any(|label| label == "Fallback model"),
        "{labels:?}"
    );

    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(REMOTE).then_some(())
    });
    flow.open_beside(
        &Scope {
            env: Some(REMOTE.into()),
        }
        .id(SAVED),
    );
    let remote = active_tab(&flow);
    assert_ne!(remote, session);
    non_destructive("remote", &tab_menu(&mut flow, &remote));

    let file = format!("{}/src/main.ts", saved_cwd(&flow));
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: file.clone(),
                pin: true,
            },
            window,
            cx,
        )
    });
    flow.until("the file is its own tab", |workspace, _| {
        (workspace.decks.active_file()?.path == file && workspace.decks.active_session().is_none())
            .then_some(())
    });
    let file_only = active_tab(&flow);
    let labels = tab_menu(&mut flow, &file_only);
    assert!(
        labels.iter().all(|label| label != "Fallback model"),
        "{labels:?}"
    );
    non_destructive("file-only", &labels);
    assert!(
        labels.iter().any(|label| label == "Copy Relative Path"),
        "{labels:?}"
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "App: New Session".into(),
            },
            window,
            cx,
        )
    });
    flow.until("the blank conversation opens", |workspace, _| {
        workspace.new_session_draft().map(|_| ())
    });
    let blank = active_tab(&flow);
    non_destructive("blank", &tab_menu(&mut flow, &blank));
    assert_eq!(destructive_requests(&flow), Vec::<String>::new());
}

#[gpui::test]
fn keeps_title_menus_non_destructive_for_a_conversation_tab_with_a_file_beside_it(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let cwd = saved_cwd(&flow);
    let tab = active_tab(&flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let mut tabs = workspace.decks.tabs().to_vec();
        let deck = tabs
            .iter_mut()
            .find(|deck| deck.id == tab)
            .expect("the conversation's tab");
        deck.editor_panes.push(new_editor_pane(
            new_id(),
            new_file_tab(
                new_id(),
                &format!("{cwd}/src/main.ts"),
                &cwd,
                false,
                None,
                None,
            ),
        ));
        workspace.decks = Decks::restored(tabs, Some(tab.clone()));
        workspace.show_active(window, cx);
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        let deck = workspace.decks.active().expect("the mixed tab");
        assert!(deck.content_id == SAVED && !deck.editor_panes.is_empty());
    });
    non_destructive("mixed", &tab_menu(&mut flow, &tab));
    assert_eq!(destructive_requests(&flow), Vec::<String>::new());
}
