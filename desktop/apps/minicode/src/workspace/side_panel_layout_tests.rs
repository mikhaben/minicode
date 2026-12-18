use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::TestAppContext;

struct WorkspaceHost(Entity<Workspace>);

impl Render for WorkspaceHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

#[gpui::test]
fn changes_fills_the_real_workspace_side_panel_at_each_width(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let workspace = fixture.workspace().clone();
    let (_, cx) = cx.add_window_view(|_, _| WorkspaceHost(workspace.clone()));
    cx.simulate_resize(gpui::size(px(1400.), px(800.)));
    cx.update(|window, cx| window.bounds_changed(cx));
    until(cx, "a session arrives", |cx| {
        workspace.read(cx).sessions.rows().next().is_some()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        let id = workspace
            .sessions
            .rows()
            .next()
            .expect("session")
            .id
            .clone();
        workspace.open_id(&id, window, cx);
        workspace.layout.panel_open = true;
        workspace.show_sidebar(Sidebar::Changes, window, cx);
    });
    until(cx, "changes index arrives", |cx| {
        workspace
            .read(cx)
            .changes
            .as_ref()
            .is_some_and(|changes| changes.view.read(cx).index().is_some())
    });
    for width in [280., 520., 340.] {
        workspace.update(cx, |workspace, cx| {
            workspace.layout.panel_width = width;
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
        let panel = cx.debug_bounds("side-panel").expect("actual side panel");
        for selector in ["changes-content", "changes-header", "changes-commit-box"] {
            let content = cx.debug_bounds(selector).expect(selector);
            assert_eq!(
                content.right(),
                panel.right(),
                "{selector} at {width}: {content:?} versus {panel:?}"
            );
            assert_eq!(content.left(), panel.left() + px(1.), "panel left border");
        }
    }
}
