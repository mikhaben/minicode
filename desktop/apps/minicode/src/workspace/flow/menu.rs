use minicode_connection::link::ConnectInfo;

use super::*;
use crate::app_menu::{MenuCommand, SIDEBAR_APPEARANCE, ToggleAutosave};
use crate::support::serve;

#[gpui::test]
fn the_autosave_item_saves_the_machine_setting_and_its_check_follows(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let machine = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.machine.clone());
    flow.cx
        .update(|_, cx| crate::app_menu::install(machine, cx));
    let checked = |cx: &App| {
        cx.get_menus()
            .expect("the menu bar")
            .iter()
            .flat_map(|menu| menu.items.iter())
            .find_map(|item| match item {
                gpui::OwnedMenuItem::Action {
                    name,
                    checked,
                    disabled,
                    ..
                } if name == "Autosave" && !disabled => Some(*checked),
                _ => None,
            })
    };
    let before = flow.until("the machine's settings arrive", |_, cx| checked(cx));
    flow.cx.dispatch_action(ToggleAutosave);
    flow.until_sent_with("client.document.update", &["editor.autosave"]);
    flow.until("the check follows the saved setting", |_, cx| {
        (checked(cx) == Some(!before)).then_some(())
    });
}

fn shell_window(
    cx: &mut TestAppContext,
) -> (
    Entity<crate::offline::Shell>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    let root = tempfile::tempdir().expect("a temporary data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let data = root.path().to_owned();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let workspace = crate::app::workspace_for(None, &data, false, cx);
        crate::window::watch(&workspace, crate::window::state::MAIN, window, cx);
        crate::offline::Shell::new(None, workspace, cx)
    });
    cx.run_until_parked();
    (shell, cx, root)
}

fn root_focused(shell: &Entity<crate::offline::Shell>, cx: &mut gpui::VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let workspace = shell.read(cx).workspace.clone();
        workspace.read(cx).focus.is_focused(window)
    })
}

#[gpui::test]
fn the_workspace_holds_focus_when_nothing_inside_does_so_menu_items_reach_it(
    cx: &mut TestAppContext,
) {
    let (shell, cx, _root) = shell_window(cx);
    assert!(
        root_focused(&shell, cx),
        "a new window focuses its workspace"
    );
    cx.dispatch_action(MenuCommand {
        command: SIDEBAR_APPEARANCE.into(),
    });
    cx.run_until_parked();
    let workspace = shell.read_with(cx, |shell, _| shell.workspace.clone());
    assert!(workspace.read_with(cx, |workspace, _| workspace.settings_view.is_some()));
    assert!(!root_focused(&shell, cx), "settings took focus");
    workspace.update(cx, |workspace, cx| {
        workspace.settings_view = None;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(root_focused(&shell, cx), "focus returns to the workspace");
    let before = workspace.read_with(cx, |workspace, cx| workspace.column_open(cx));
    cx.dispatch_action(crate::shortcuts::Invoke {
        command: "App: Toggle Session Sidebar".into(),
    });
    cx.run_until_parked();
    assert_ne!(
        workspace.read_with(cx, |workspace, cx| workspace.column_open(cx)),
        before
    );
}

#[gpui::test]
fn leaving_the_window_forgets_a_held_alt(cx: &mut TestAppContext) {
    let (shell, cx, _root) = shell_window(cx);
    let workspace = shell.read_with(cx, |shell, _| shell.workspace.clone());
    workspace.update(cx, |workspace, _| {
        workspace.menu_bar.enabled = true;
        workspace.menu_bar.alt_changed(&gpui::Modifiers::alt());
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.deactivate_window();
    cx.run_until_parked();
    workspace.update(cx, |workspace, _| {
        workspace.menu_bar.alt_changed(&gpui::Modifiers::default())
    });
    assert!(!workspace.read_with(cx, |workspace, _| workspace.menu_bar.open));
}

fn switch_model(flow: &mut Flow<'_>) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "App: Switch Recent Model".into(),
            },
            window,
            cx,
        )
    });
    flow.cx.run_until_parked();
}

#[gpui::test]
fn switch_model_opens_the_open_sessions_model_picker(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-2");
    let picker = flow
        .view()
        .read_with(flow.cx, |view, cx| {
            view.composer().read(cx).model_picker().cloned()
        })
        .expect("the session's model picker");
    switch_model(&mut flow);
    assert!(
        picker.read_with(flow.cx, |picker, _| picker.recent_open()),
        "Switch Recent Model opens the recent models, as React's hotkey does"
    );
    switch_model(&mut flow);
    assert!(
        !picker.read_with(flow.cx, |picker, _| picker.is_open()),
        "a second Switch Recent Model closes them"
    );
}
