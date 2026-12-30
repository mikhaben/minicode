use super::*;
use gpui::MouseButton;
use minicode_app_client::rules::workspace_tabs::DockSide;

#[gpui::test]
fn terminal_new_close_move_and_tab_menu_controls_change_the_live_mock_dock(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    crate::workspace::flow::mock::journeys::press_found(
        &mut flow,
        minicode_ui::locator::Find::Id("harness-updates-dismiss".into()),
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    let before = flow.until("the project terminal is attached", |workspace, cx| {
        let count = workspace.terminals().read(cx).dock()?.pane.files.len();
        (count > 0).then_some(count)
    });
    press(&mut flow, "terminal-new");
    flow.until("New adds a second terminal", |workspace, cx| {
        (workspace.terminals().read(cx).dock()?.pane.files.len() == before + 1).then_some(())
    });
    press(&mut flow, &format!("terminal-tabs-tab-{before}-close"));
    flow.until("Close removes only the second terminal", |workspace, cx| {
        (workspace.terminals().read(cx).dock()?.pane.files.len() == before).then_some(())
    });
    press(&mut flow, "terminal-side");
    named(&mut flow, "Dock Right");
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, cx| workspace
            .terminals()
            .read(cx)
            .shown()
            .expect("dock")
            .0),
        DockSide::Right
    );
    minicode_launch::testing::render_frame(flow.cx);
    let tab = flow
        .cx
        .debug_bounds("terminal-tabs-tab-0")
        .expect("remaining terminal tab");
    flow.cx
        .simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::none());
    flow.cx
        .simulate_mouse_up(tab.center(), MouseButton::Right, Modifiers::none());
    flow.cx.run_until_parked();
    named(&mut flow, "Close");
    flow.until("the tab menu closes its terminal", |workspace, cx| {
        workspace
            .terminals()
            .read(cx)
            .dock()
            .is_none_or(|dock| dock.pane.files.len() == before - 1)
            .then_some(())
    });
}
