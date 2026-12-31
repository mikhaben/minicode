use std::fs;
use std::path::Path;

use minicode_connection::link::ConnectInfo;

use super::*;
use crate::session_view::SessionEvent;
use crate::support::serve;
use crate::window::state::{MAIN, restored};
use crate::workspace::snapshot;

fn stored_snapshot(root: &Path) -> String {
    DeviceSettings::load(root)
        .get(snapshot::KEY)
        .unwrap_or_default()
        .to_owned()
}

fn stale_snapshot(root: &Path) {
    DeviceSettings::load(root)
        .set(snapshot::KEY, "{}")
        .expect("another window stored an older snapshot");
}

type Served = (crate::support::MockServer, tokio::runtime::Runtime);

fn opened<'a>(cx: &'a mut TestAppContext) -> Option<(Flow<'a>, Served)> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-2");
    let workspace = flow.workspace.clone();
    flow.cx
        .update(|window, cx| crate::window::watch(&workspace, MAIN, window, cx));
    Some((flow, (server, runtime)))
}

#[gpui::test]
fn quitting_saves_every_window_and_a_failed_save_keeps_the_app_open(cx: &mut TestAppContext) {
    let Some((flow, _served)) = opened(cx) else {
        return;
    };
    let root = flow.data.path().to_owned();
    stale_snapshot(&root);
    assert!(flow.cx.cx.update(crate::window::persist_every_window));
    assert!(
        stored_snapshot(&root).contains("session-2"),
        "quit stores the open tabs"
    );

    stale_snapshot(&root);
    fs::create_dir(root.join("device-settings.json.tmp")).expect("a blocked staging file");
    assert!(!flow.cx.cx.update(crate::window::persist_every_window));
    let problems = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.problems.clone());
    assert!(
        problems
            .iter()
            .any(|problem| problem.starts_with("Quit stopped: Saving device settings")),
        "{problems:?}"
    );
}

#[gpui::test]
fn closing_a_window_saves_its_tabs_and_its_bounds(cx: &mut TestAppContext) {
    let Some((flow, _served)) = opened(cx) else {
        return;
    };
    let root = flow.data.path().to_owned();
    stale_snapshot(&root);
    let bounds = flow.cx.update(|window, _| window.window_bounds());
    assert!(flow.cx.simulate_close());
    assert!(stored_snapshot(&root).contains("session-2"));
    assert_eq!(restored(&DeviceSettings::load(&root), MAIN), Some(bounds));
}

#[gpui::test]
fn a_sender_link_focuses_an_existing_tab_in_another_window(cx: &mut TestAppContext) {
    let Some((mut flow, _served)) = opened(cx) else {
        return;
    };
    let root = tempfile::tempdir().expect("synthetic settings for the second window");
    let source = flow.workspace.clone();
    let second = flow
        .cx
        .update(|_, cx| {
            let machine = source.read(cx).machine.clone();
            cx.open_window(gpui::WindowOptions::default(), |window, cx| {
                let target = crate::app::workspace_for(machine, root.path(), false, cx);
                crate::window::watch(&target, "sender-window", window, cx);
                target
            })
        })
        .expect("second window");
    let target = flow
        .cx
        .update(|_, cx| second.entity(cx))
        .expect("second workspace");
    flow.until("both windows know the sender session", |source, cx| {
        let contains_sender =
            |workspace: &Workspace| workspace.sessions.rows().any(|row| row.id == "session-6");
        (contains_sender(source) && contains_sender(target.read(cx))).then_some(())
    });
    let tabs = flow
        .cx
        .update(|_, cx| {
            second.update(cx, |workspace, window, cx| {
                workspace.decks.open_agent("session-6");
                workspace.decks.open_agent("session-2");
                workspace.show_active(window, cx);
                workspace.decks.tabs().to_vec()
            })
        })
        .expect("second workspace");
    for _ in 0..2 {
        source.update_in(flow.cx, |workspace, window, cx| {
            window.activate_window();
            workspace.session_event(&SessionEvent::OpenSender("session-6".into()), window, cx);
        });
        assert!(source.read_with(flow.cx, |workspace, _| {
            workspace.decks.session_tab("session-6").is_none()
        }));
        target.read_with(flow.cx, |workspace, _| {
            assert_eq!(workspace.decks.active_session(), Some("session-6"));
            assert_eq!(workspace.decks.tabs(), tabs.as_slice());
        });
    }
}

#[gpui::test]
fn new_window_opens_a_second_workspace_where_that_window_was_last_left(cx: &mut TestAppContext) {
    let Some((flow, _served)) = opened(cx) else {
        return;
    };
    let root = flow.data.path().to_owned();
    let left = gpui::WindowBounds::Windowed(gpui::Bounds {
        origin: gpui::point(gpui::px(120.), gpui::px(80.)),
        size: gpui::size(gpui::px(900.), gpui::px(640.)),
    });
    DeviceSettings::load(&root)
        .update(crate::window::state::KEY, |text| {
            crate::window::state::stored_with(text, "window-1", left)
        })
        .expect("a saved second window");
    let (opened_root, fresh_root) = (root.clone(), root.clone());
    flow.cx.update(|_, cx| {
        crate::window::install(
            move |label, cx| crate::app::open_window(None, &opened_root, false, label, cx),
            move |cx| crate::app::workspace_for(None, &fresh_root, false, cx),
            cx,
        )
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "App: New Window".into(),
            },
            window,
            cx,
        )
    });
    flow.cx.run_until_parked();
    let (windows, workspaces) = flow
        .cx
        .update(|_, cx| (cx.windows().len(), crate::window::workspaces(cx).len()));
    assert_eq!((windows, workspaces), (2, 2));
    let second = flow
        .cx
        .update(|_, cx| {
            cx.windows()
                .into_iter()
                .find_map(|window| window.downcast::<crate::offline::Shell>())
        })
        .expect("the new window");
    let shown = flow
        .cx
        .update(|_, cx| second.update(cx, |_, window, _| window.window_bounds()))
        .expect("the new window's bounds");
    assert_eq!(shown, left);
}

#[gpui::test]
fn a_worktree_is_still_removed_after_a_second_window_closes(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams, WorktreesRemove, WorktreesRemoveParams,
    };
    let Some((mut flow, _served)) = opened(cx) else {
        return;
    };
    let project_id = flow.call::<ProjectsList>(ProjectsListParams { app: None })[0]
        .id
        .clone();
    let path = flow
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project_id.clone(),
            branch: "mc/closed-window".into(),
            ..Default::default()
        })
        .worktree
        .path;
    let root = tempfile::tempdir().expect("synthetic settings for the second window");
    let machine = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.machine.clone());
    let second = flow
        .cx
        .update(|_, cx| {
            cx.open_window(gpui::WindowOptions::default(), |window, cx| {
                let workspace = crate::app::workspace_for(machine, root.path(), false, cx);
                crate::window::watch(&workspace, "window-1", window, cx);
                workspace
            })
        })
        .expect("second window");
    flow.cx.run_until_parked();
    flow.cx
        .update(|_, cx| second.update(cx, |_, window, _| window.remove_window()))
        .expect("the second window closes");
    flow.cx.run_until_parked();
    let open = flow.cx.update(|_, cx| crate::window::workspaces(cx).len());
    assert_eq!(open, 1, "the second window's workspace is gone");

    let removal = flow.call::<WorktreesRemove>(WorktreesRemoveParams {
        project_id,
        path,
        force: Some(false),
        keep_sessions: Some(true),
        app: None,
    });
    assert!(removal.removed, "{removal:?}");
}

type ShellFlow<'a> = (Flow<'a>, Entity<crate::offline::Shell>, Served);

fn shell_flow(cx: &mut TestAppContext) -> Option<ShellFlow<'_>> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source: Arc<dyn ConnectInfoSource> = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    cx.executor().allow_parking();
    let (options, sent) = observed(crate::app::client_options());
    let data = tempfile::tempdir().expect("a temporary data root");
    let root = data.path().to_owned();
    let handle = runtime.handle().clone();
    let (shell, vcx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| Machines::new(handle, options));
        let machine = Machine::local(machines, source, cx);
        let (fresh_machine, fresh_root) = (machine.clone(), root.clone());
        crate::window::install(
            |_, _| Ok(()),
            move |cx| {
                crate::app::workspace_for(Some(fresh_machine.clone()), &fresh_root, false, cx)
            },
            cx,
        );
        let workspace = crate::app::workspace_for(Some(machine.clone()), &root, false, cx);
        crate::window::watch(&workspace, MAIN, window, cx);
        crate::offline::Shell::new(Some(machine), workspace, cx)
    });
    let workspace = shell.read_with(vcx, |shell, _| shell.workspace.clone());
    let mut flow = Flow {
        workspace,
        cx: vcx,
        sent,
        data,
    };
    flow.open("session-2");
    Some((flow, shell, (server, runtime)))
}

fn reload(flow: &mut Flow) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "View: Reload".into(),
            },
            window,
            cx,
        )
    });
    flow.cx.run_until_parked();
}

fn shown(shell: &Entity<crate::offline::Shell>, flow: &mut Flow) -> Entity<Workspace> {
    shell.read_with(flow.cx, |shell, _| shell.workspace.clone())
}

#[gpui::test]
fn the_command_palette_names_reload_with_its_shortcut_and_runs_the_existing_reload_flow(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, shell, _served)) = shell_flow(cx) else {
        return;
    };
    let first = flow.workspace.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_palette(crate::palette::Mode::Commands, window, cx);
    });
    flow.cx.simulate_input("reload");
    flow.cx.simulate_a11y_activation();
    flow.cx.update(|window, cx| {
        window.refresh();
        window.simulate_next_frame(cx);
    });
    let controls = flow.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("the palette has an accessible tree")
            .controls()
    });
    assert!(
        controls
            .iter()
            .any(|control| control.name == "Reload Minicode ⌘⇧R"),
        "{controls:?}"
    );
    flow.cx.simulate_keystrokes("enter");
    flow.cx.run_until_parked();
    let fresh = shown(&shell, &mut flow);
    assert_ne!(
        fresh.entity_id(),
        first.entity_id(),
        "the palette reloads the window"
    );
    flow.workspace = fresh;
    flow.until("Reload preserves the selected session", |workspace, _| {
        (workspace.decks.active_session() == Some("session-2")).then_some(())
    });
}

#[gpui::test]
fn reload_rebuilds_the_window_from_its_saved_tabs_and_the_machine(cx: &mut TestAppContext) {
    let Some((mut flow, shell, _served)) = shell_flow(cx) else {
        return;
    };
    let first = flow.workspace.clone();
    reload(&mut flow);
    let fresh = shown(&shell, &mut flow);
    assert_ne!(fresh.entity_id(), first.entity_id(), "a new workspace");
    flow.workspace = fresh;
    flow.until("the reloaded window reopens its tab", |workspace, _| {
        (workspace.decks.active_session() == Some("session-2")).then_some(())
    });
}

#[gpui::test]
fn reload_with_an_unsaved_file_asks_cancel_keeps_the_edit_and_reload_discards_it(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, shell, _served)) = shell_flow(cx) else {
        return;
    };
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let main = format!("{root}/src/main.rs");
    flow.call::<minicode_connection::minicode_protocol::workspace::FilesWriteText>(
        minicode_connection::minicode_protocol::workspace::WriteTextParams {
            path: main.clone(),
            content: "fn main() {}\n".into(),
            expected: None,
        },
    );
    let actions = flow
        .view()
        .update(flow.cx, |view, cx| view.reply_actions(cx));
    flow.cx.update(|window, cx| {
        let path = minicode_ui::code_block::CodePath {
            path: "src/main.rs".into(),
            line: None,
        };
        (actions.open_path)(&path, window, cx);
    });
    let editor = flow.until("the file opens", |workspace, cx| {
        let file = workspace
            .decks
            .active_file()
            .filter(|file| file.path == main)?;
        let (pane, _) = workspace.editors.get(&file.id)?;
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
    let first = flow.workspace.clone();
    assert!(first.read_with(flow.cx, |workspace, cx| workspace.has_unsaved_files(cx)));

    reload(&mut flow);
    flow.cx.simulate_prompt_answer(crate::confirm::CANCEL);
    flow.cx.run_until_parked();
    assert_eq!(shown(&shell, &mut flow).entity_id(), first.entity_id());
    assert!(
        editor
            .read_with(flow.cx, |editor, _| editor.model().text())
            .contains("// unsaved")
    );

    reload(&mut flow);
    flow.cx.simulate_prompt_answer(crate::window::RELOAD);
    flow.cx.run_until_parked();
    assert_ne!(shown(&shell, &mut flow).entity_id(), first.entity_id());
}
